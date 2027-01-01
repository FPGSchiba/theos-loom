//! Loom's own faults (spec P05 §11.2): something broke on Loom's side, at a known place. It costs
//! time, never a retry or a blocked item.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::state::ItemKind;

/// The most characters of a fault's text: what is stored and shown stays short.
pub const WHAT_CHARS: usize = 400;

/// Where a fault happened. Known from the typed error at that spot, never read from a message.
///
/// The text ([`fmt::Display`], read back by [`FromStr`]) is the place's stored key: `host`,
/// `claude`, `repository <owner/name>`, `component <id>`, `decider`, `item <kind> <key>`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Place {
    /// The machine Loom runs on: Podman, the worker image, the egress proxy, disk, sockets, git.
    Host,
    /// The account: rate limit, sign-in, API outage.
    Claude,
    /// A repository that can't be reached or is broken.
    Repository {
        /// Its slug, `owner/name`.
        repo: String,
    },
    /// A component whose `component.toml` is unusable.
    Component {
        /// Its id.
        component: String,
    },
    /// The decider is unavailable or failed.
    Decider,
    /// One item, while the places it uses work.
    Item {
        /// Epic or story.
        kind: ItemKind,
        /// The item's key.
        key: String,
    },
}

impl fmt::Display for Place {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Host => f.write_str("host"),
            Self::Claude => f.write_str("claude"),
            Self::Repository { repo } => write!(f, "repository {repo}"),
            Self::Component { component } => write!(f, "component {component}"),
            Self::Decider => f.write_str("decider"),
            Self::Item { kind, key } => write!(f, "item {kind} {key}"),
        }
    }
}

/// The text is no place.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("`{0}` is no place of a fault")]
pub struct PlaceParseError(String);

impl FromStr for Place {
    type Err = PlaceParseError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let bad = || PlaceParseError(text.to_owned());
        let mut parts = text.splitn(3, ' ');
        let place = match (parts.next(), parts.next(), parts.next()) {
            (Some("host"), None, None) => Self::Host,
            (Some("claude"), None, None) => Self::Claude,
            (Some("decider"), None, None) => Self::Decider,
            (Some("repository"), Some(repo), None) if !repo.is_empty() => Self::Repository {
                repo: repo.to_owned(),
            },
            (Some("component"), Some(component), None) if !component.is_empty() => {
                Self::Component {
                    component: component.to_owned(),
                }
            }
            (Some("item"), Some(kind), Some(key))
                if !key.is_empty() && !key.contains(char::is_whitespace) =>
            {
                Self::Item {
                    kind: match kind {
                        "epic" => ItemKind::Epic,
                        "story" => ItemKind::Story,
                        _ => return Err(bad()),
                    },
                    key: key.to_owned(),
                }
            }
            _ => return Err(bad()),
        };
        Ok(place)
    }
}

/// A fault of Loom's: where, and what.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fault {
    /// Where it happened.
    pub place: Place,
    /// What happened, cut at [`WHAT_CHARS`] characters.
    pub what: String,
}

impl Fault {
    /// A fault at `place`; `what` is cut at [`WHAT_CHARS`] characters.
    #[must_use]
    pub fn new(place: Place, what: impl Into<String>) -> Self {
        let what: String = what.into();
        let what = match what.char_indices().nth(WHAT_CHARS) {
            Some((end, _)) => what[..end].to_owned(),
            None => what,
        };
        Self { place, what }
    }
}

impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.place, self.what)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn places() -> Vec<Place> {
        vec![
            Place::Host,
            Place::Claude,
            Place::Repository {
                repo: "FPGSchiba/theos-editor".into(),
            },
            Place::Component {
                component: "editor".into(),
            },
            Place::Decider,
            Place::Item {
                kind: ItemKind::Story,
                key: "ED-12".into(),
            },
            Place::Item {
                kind: ItemKind::Epic,
                key: "ED-1".into(),
            },
        ]
    }

    // AC: TU-05.4
    #[test]
    fn every_place_reads_back_from_its_text() {
        for place in places() {
            let text = place.to_string();
            assert_eq!(text.parse::<Place>(), Ok(place), "{text}");
        }
        assert_eq!(
            Place::Repository { repo: "o/n".into() }.to_string(),
            "repository o/n"
        );
    }

    #[test]
    fn text_that_is_no_place_is_refused() {
        for text in [
            "",
            "hosts",
            "host x",
            "repository",
            "repository ",
            "component",
            "item story",
            "item task ED-1",
            "item story ED-1 x",
            "decider now",
        ] {
            assert!(text.parse::<Place>().is_err(), "{text:?}");
        }
    }

    #[test]
    fn a_fault_is_cut_at_400_characters() {
        let long = "ä".repeat(500);
        let fault = Fault::new(Place::Host, long);
        assert_eq!(fault.what.chars().count(), 400);
        assert_eq!(Fault::new(Place::Host, "short").what, "short");
        let exact = "x".repeat(400);
        assert_eq!(Fault::new(Place::Host, exact.clone()).what, exact);
    }

    #[test]
    fn a_fault_round_trips_through_json_and_tells_where() {
        for place in places() {
            let fault = Fault::new(place, "boom");
            let json = serde_json::to_string(&fault).unwrap();
            assert_eq!(serde_json::from_str::<Fault>(&json).unwrap(), fault);
        }
        let fault = Fault::new(Place::Claude, "API outage");
        assert_eq!(fault.to_string(), "claude: API outage");
    }
}
