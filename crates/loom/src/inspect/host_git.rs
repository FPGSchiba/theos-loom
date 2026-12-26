//! The host's git is new enough to fsck what a bundle brings (spec H2).
//!
//! Git checks the objects of a bundle fetch with `fetch.fsckObjects` completely only from 2.48 on
//! (release notes 2.46–2.48); an older git stores a bundle's bad tree unchecked. So `loom serve`
//! refuses to start on an older git.

use std::time::Duration;

use loom_run::git::{self, Caps};

use super::{BUNDLE_DATA_BYTES, InspectError};

/// The oldest git `loom serve` runs on: (major, minor).
pub const MIN_GIT: (u32, u32) = (2, 48);

/// Checks the host: `git version`, run the way bundle fetches run (under [`Caps`], so through
/// `prlimit` on Linux, which must be installed too), must name git [`MIN_GIT`] or newer.
///
/// # Errors
/// [`InspectError::HostGit`] when git is older or its version can't be read;
/// [`InspectError::Git`] when git (or `prlimit`) can't run.
pub async fn check_host() -> Result<(), InspectError> {
    let caps = Caps {
        time: Duration::from_secs(30),
        data_bytes: BUNDLE_DATA_BYTES,
    };
    let version = git::run_capped(None, &["version".as_ref()], caps).await?;
    check_version(&version)
}

/// Checks the output of `git version` (`git version 2.48.1`, `git version 2.50.1.windows.1`,
/// `git version 2.39.5 (Apple Git-154)`) against [`MIN_GIT`].
///
/// # Errors
/// [`InspectError::HostGit`] when it names an older git, or no version at all.
pub fn check_version(output: &str) -> Result<(), InspectError> {
    let found = output.trim();
    let refused = || InspectError::HostGit {
        found: found.to_owned(),
    };
    let number = found
        .strip_prefix("git version ")
        .and_then(|rest| rest.split_whitespace().next())
        .ok_or_else(refused)?;
    let mut parts = number.split('.').map(str::parse::<u32>);
    match (parts.next(), parts.next()) {
        (Some(Ok(major)), Some(Ok(minor))) if (major, minor) >= MIN_GIT => Ok(()),
        _ => Err(refused()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn git_2_48_and_newer_pass() {
        for line in [
            "git version 2.48.0",
            "git version 2.48.1\n",
            "git version 2.56.1.windows.1",
            "git version 3.0.0",
        ] {
            assert!(check_version(line).is_ok(), "{line}");
        }
    }

    #[test]
    fn an_older_git_or_an_unreadable_version_is_refused() {
        for line in [
            "git version 2.47.2",
            "git version 2.39.5 (Apple Git-154)",
            "git version 1.99.0",
            "git version x.y",
            "not git",
            "",
        ] {
            assert!(
                matches!(check_version(line), Err(InspectError::HostGit { .. })),
                "{line}"
            );
        }
    }
}
