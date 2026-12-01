//! The errors of the crate.

use loom_run::git::GitError;
use thiserror::Error;

/// Git or the file system failed while reading a repository.
#[derive(Debug, Error)]
pub enum GateError {
    /// A git command failed.
    #[error(transparent)]
    Git(#[from] GitError),
    /// A directory or file of the checkout could not be made.
    #[error("{path}: {source}")]
    Io {
        /// The path.
        path: String,
        /// The operating system's error.
        #[source]
        source: std::io::Error,
    },
    /// Git answered in a form this crate did not expect.
    #[error("unexpected output of `{command}`: {detail}")]
    Output {
        /// The git command.
        command: String,
        /// What was wrong.
        detail: String,
    },
    /// A revision that git could take for an option.
    #[error("`{0}` is not a revision")]
    BadRevision(String),
}

/// A `.loom/` file that is missing or does not meet its format: it names the file, and the key or
/// line when there is one.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ConfigError {
    /// The file is not there.
    #[error("{file}: the file is missing")]
    Missing {
        /// The repo-relative path.
        file: String,
    },
    /// The file is not valid UTF-8.
    #[error("{file}: the file is not UTF-8 text")]
    NotText {
        /// The repo-relative path.
        file: String,
    },
    /// The file does not parse: bad TOML, an unknown key (named in `message`), a wrong type.
    #[error("{file}{}: {message}", line.map(|l| format!(" line {l}")).unwrap_or_default())]
    Parse {
        /// The repo-relative path.
        file: String,
        /// The line, when the parser gave one.
        line: Option<usize>,
        /// What the parser said.
        message: String,
    },
    /// A value that parses but is not valid.
    #[error("{file}: `{key}`: {message}")]
    Invalid {
        /// The repo-relative path.
        file: String,
        /// The key.
        key: String,
        /// What is wrong.
        message: String,
    },
}

impl ConfigError {
    /// A parse error of `file` from the TOML error `error` for `text`.
    pub(crate) fn toml(file: &str, text: &str, error: &toml::de::Error) -> Self {
        let line = error
            .span()
            .map(|span| text[..span.start.min(text.len())].matches('\n').count() + 1);
        Self::Parse {
            file: file.to_owned(),
            line,
            message: error.message().to_owned(),
        }
    }
}
