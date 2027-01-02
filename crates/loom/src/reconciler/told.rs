//! What Loom tells of an error, in a hold and in the log: never what a URL in it holds before its host.
//! Loom's own tokens are never in an error, but a `component.toml` or the configuration may name a URL with
//! one in it.

use std::sync::LazyLock;

use loom_core::fault::WHAT_CHARS;
use regex::Regex;

/// What a URL may hold before its host: a name and a password or a token, up to the last `@` before the
/// path, as a password may hold one too.
static CREDENTIALS: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"://[^/\s]*@").ok());
/// The same at the end of a text that was cut there.
static CUT_CREDENTIALS: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"://[^/\s]*$").ok());

/// `text` without what its URLs hold before their host.
pub(super) fn without_credentials(text: &str) -> String {
    let hide = |regex: &LazyLock<Option<Regex>>, text: &str, by: &str| match &**regex {
        Some(regex) => regex.replace_all(text, by).into_owned(),
        // The pattern is a constant that a test reads; without it nothing is told.
        None => String::new(),
    };
    let hidden = hide(&CREDENTIALS, text, "://***@");
    if text.chars().count() < WHAT_CHARS {
        return hidden;
    }
    hide(&CUT_CREDENTIALS, &hidden, "://***")
}

#[cfg(test)]
mod tests {
    use loom_core::fault::{Fault, Place};

    use super::*;

    #[test]
    fn what_a_url_holds_before_its_host_is_never_told() {
        for (text, told) in [
            (
                "`git fetch https://x:tok@host/o/r` failed: https://tok@host: no",
                "`git fetch https://***@host/o/r` failed: https://***@host: no",
            ),
            (
                "git@github.com:o/r.git and https://host/o/r stay",
                "git@github.com:o/r.git and https://host/o/r stay",
            ),
            ("at https://host", "at https://host"),
            (
                "https://x:p@ss@w@host/o/r@v1 and a@b: no",
                "https://***@host/o/r@v1 and a@b: no",
            ),
        ] {
            assert_eq!(without_credentials(text), told);
        }
        // Cut in the middle of the token, which may hold an `@`.
        for (url, left) in [
            ("https://x:secret-token@host", "https://x:secret"),
            ("https://x:sec@et-token@host", "https://x:sec@et"),
        ] {
            let text = format!("{}{url}", "a".repeat(WHAT_CHARS - 16));
            let cut = Fault::new(Place::Host, text);
            assert!(cut.what.ends_with(left), "{}", cut.what);
            let told = without_credentials(&cut.what);
            assert!(told.ends_with("https://***"), "{told}");
        }
    }
}
