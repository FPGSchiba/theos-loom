//! The errors of the crate.

use loom_run::git::GitError;
use loom_run::git_auth::AuthError;

use thiserror::Error;

use crate::ports::{GithubError, PortError};

/// Git or the file system failed while reading a repository.
#[derive(Debug, Error)]
pub enum GateError {
    /// A git command failed.
    #[error(transparent)]
    Git(#[from] GitError),
    /// The token of the repository is not set, or git failed when it was used.
    #[error(transparent)]
    Auth(#[from] AuthError),
    /// GitHub could not answer.
    #[error(transparent)]
    Github(#[from] GithubError),
    /// Loom's records (the run behind a pull request, Jann's approvals) could not be read.
    #[error(transparent)]
    Records(#[from] PortError),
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
    /// A refspec that git could take for an option, or an empty one.
    #[error("`{0}` is not a refspec")]
    BadRefspec(String),
    /// Two tracked paths are one file on this file system (`config.env` and `Config.env` where
    /// case does not count): writing both would keep one of them only.
    #[error("two tracked paths map to one file: `{path}` is already written")]
    PathClash {
        /// The second of the two paths.
        path: String,
    },
    /// A tracked path cannot be a file here: a part of it is no plain name, or a name or the whole
    /// path is longer than this file system takes.
    #[error("the path `{path}` can't be written as a file")]
    BadPath {
        /// The path, repo-relative.
        path: String,
    },
    /// A component name that is not one folder name.
    #[error("`{0}` is not a component name usable as a folder")]
    BadComponent(String),
    /// A file is bigger than [`crate::repo::MAX_READ_BYTES`], the most a single read takes; it was
    /// not read.
    #[error("`{path}` holds {size} bytes, more than the {cap} bytes a read takes")]
    FileTooLarge {
        /// The file, repo-relative.
        path: String,
        /// Its size.
        size: u64,
        /// The cap.
        cap: u64,
    },
    /// A tree to export holds more bytes or files than its caps allow, or a listing of commits or
    /// paths is over its bound or its time.
    #[error("the tree is too large to export: {0}")]
    TooLarge(String),
    /// An export did not end within its time: a tree that takes too long, or a host that is slow.
    #[error("the tree was not exported in time: {0}")]
    OutOfTime(String),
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
            .and_then(|span| text.get(..span.start))
            .map(|before| before.matches('\n').count() + 1);
        Self::Parse {
            file: file.to_owned(),
            line,
            message: error.message().to_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_span_off_a_char_boundary_gives_no_line_instead_of_a_panic() {
        // The error is for another text than the one passed, so its span is past the end of it.
        let error = toml::from_str::<toml::Table>("a = \n").expect_err("bad toml");
        let parsed = ConfigError::toml("f.toml", "é", &error);
        assert!(
            matches!(parsed, ConfigError::Parse { line: None, .. }),
            "{parsed:?}"
        );
        let inside = ConfigError::toml("f.toml", "a = \n", &error);
        assert!(
            matches!(inside, ConfigError::Parse { line: Some(_), .. }),
            "{inside:?}"
        );
    }
}
