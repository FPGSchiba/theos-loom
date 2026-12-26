//! What a push Loom makes may carry (spec P05 §10.10 H4).
//!
//! Loom pushes with its own token, so before every push from an inspection repository
//! ([`InspectRepo::push`]) the commit is checked against the run's base:
//!
//! - it descends from the base (`merge-base --is-ancestor`);
//! - the range `base..commit` holds no merge commit (`rev-list --merges`);
//! - every path that differs between the base and the commit (`diff-tree`) is on the role's list
//!   ([`PushPaths`]): the refiner's design and plan, the slicer's epic's `tickets/` folder.
//!
//! Anything else is [`InspectError::Refused`], naming what is wrong: the step blocks the item with
//! it, instead of failing and trying again.

use super::{InspectError, InspectRepo};
use loom_run::git::{GitError, Input};

/// The paths a push may change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PushPaths<'a> {
    /// Exactly these repo-relative files (the refiner's design and plan).
    Files(Vec<&'a str>),
    /// Any file under this repo-relative folder (the slicer's epic's `tickets/`).
    Under(&'a str),
}

impl PushPaths<'_> {
    /// Whether `path` may change.
    #[must_use]
    pub fn allows(&self, path: &str) -> bool {
        match self {
            Self::Files(files) => files.contains(&path),
            Self::Under(folder) => {
                let folder = folder.trim_end_matches('/');
                !folder.is_empty()
                    && path
                        .strip_prefix(folder)
                        .is_some_and(|rest| rest.starts_with('/'))
            }
        }
    }

    /// The list, for a message.
    fn describe(&self) -> String {
        match self {
            Self::Files(files) if files.is_empty() => "no file at all".to_owned(),
            Self::Files(files) => {
                let named: Vec<String> = files.iter().map(|f| format!("`{f}`")).collect();
                named.join(", ")
            }
            Self::Under(folder) => format!("`{}/`", folder.trim_end_matches('/')),
        }
    }
}

/// What a push is checked against: the run's base commit and the role's paths.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushLimits<'a> {
    /// The commit the run started from.
    pub base: &'a str,
    /// The paths the push may change.
    pub paths: PushPaths<'a>,
}

impl InspectRepo {
    /// Checks the commit `rev` of this repository against `limits` (H4) and returns the paths it
    /// changes against the base.
    ///
    /// # Errors
    /// [`InspectError::Refused`] when `rev` does not descend from the base, the range has a merge
    /// commit, or a path outside the role's list changed; [`InspectError::Git`] when git fails.
    pub async fn check_push(
        &self,
        rev: &str,
        limits: &PushLimits<'_>,
    ) -> Result<Vec<String>, InspectError> {
        let base = limits.base;
        match self.git(&["merge-base", "--is-ancestor", base, rev]).await {
            Ok(_) => {}
            Err(GitError::Failed { status, .. }) if status.code() == Some(1) => {
                return Err(InspectError::Refused(format!(
                    "{rev} does not descend from the base {base}"
                )));
            }
            Err(other) => return Err(other.into()),
        }
        let range = format!("{base}..{rev}");
        let merges = self.git(&["rev-list", "--merges", &range, "--"]).await?;
        if !merges.is_empty() {
            let shas: Vec<&str> = merges.lines().collect();
            return Err(InspectError::Refused(format!(
                "the range {range} has merge commits: {}",
                shas.join(", ")
            )));
        }
        let listing = self
            .git_with(
                &[
                    "diff-tree",
                    "-r",
                    "-z",
                    "--name-only",
                    "--no-renames",
                    base,
                    rev,
                ],
                Input::default(),
            )
            .await?;
        let changed: Vec<String> = String::from_utf8_lossy(&listing)
            .split('\0')
            .filter(|p| !p.is_empty())
            .map(str::to_owned)
            .collect();
        let outside: Vec<&str> = changed
            .iter()
            .map(String::as_str)
            .filter(|p| !limits.paths.allows(p))
            .collect();
        if !outside.is_empty() {
            return Err(InspectError::Refused(format!(
                "it changes paths outside {}: {}",
                limits.paths.describe(),
                outside.join(", ")
            )));
        }
        Ok(changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_role_s_list_decides_which_paths_may_change() {
        let files = PushPaths::Files(vec!["docs/design.md", "docs/plan.md"]);
        assert!(files.allows("docs/design.md"));
        assert!(!files.allows("docs/design.md.bak"));
        assert!(!files.allows("README.md"));
        let under = PushPaths::Under("epic/tickets/");
        assert!(under.allows("epic/tickets/story.md"));
        assert!(under.allows("epic/tickets/a/b.md"));
        assert!(!under.allows("epic/tickets"));
        assert!(!under.allows("epic/ticketsx/story.md"));
        assert!(!under.allows("README.md"));
        assert!(!PushPaths::Under("").allows("a.md"));
        assert_eq!(under.describe(), "`epic/tickets/`");
        assert_eq!(files.describe(), "`docs/design.md`, `docs/plan.md`");
        assert_eq!(PushPaths::Files(Vec::new()).describe(), "no file at all");
    }
}
