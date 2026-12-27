//! The environment every git of [`crate::git`] starts with (spec P05 §10.10 H7): a cleared one,
//! with only the variables on [`INHERITED`] copied from Loom's own.
//!
//! Nothing that steers git to another repository or configuration is inherited: not `GIT_DIR`,
//! `GIT_WORK_TREE`, `GIT_CONFIG_*` (`GIT_CONFIG_COUNT`, `GIT_CONFIG_PARAMETERS`, `GIT_CONFIG_GLOBAL`),
//! `GIT_ALTERNATE_OBJECT_DIRECTORIES`, `GIT_OBJECT_DIRECTORY`, `GIT_INDEX_FILE`, `GIT_EXEC_PATH` or
//! `GIT_SSH_COMMAND`, nor `SSH_AUTH_SOCK` (git over SSH with an agent doesn't work from Loom;
//! HTTPS with `GitAuth`'s explicit credential does). A caller that needs one hands it over
//! explicitly (a push's credential, a temporary index), where the guard sees it.

use std::process::Command;

/// The variables git inherits from Loom: what it needs to find itself and its helpers (`PATH`,
/// and on Windows `SystemRoot` and friends), the host's own configuration (`HOME`,
/// `XDG_CONFIG_HOME`), temporary files, the locale, and the deployment's TLS roots and proxies
/// for fetches.
pub(crate) const INHERITED: &[&str] = &[
    "PATH",
    "HOME",
    "XDG_CONFIG_HOME",
    "USERPROFILE",
    "HOMEDRIVE",
    "HOMEPATH",
    "APPDATA",
    "LOCALAPPDATA",
    "PROGRAMDATA",
    "SystemRoot",
    "SystemDrive",
    "windir",
    "ComSpec",
    "PATHEXT",
    "TEMP",
    "TMP",
    "TMPDIR",
    "LANG",
    "LANGUAGE",
    "LC_ALL",
    "LC_CTYPE",
    "LC_MESSAGES",
    "TZ",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "CURL_CA_BUNDLE",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "NO_PROXY",
    "ALL_PROXY",
    "http_proxy",
    "https_proxy",
    "no_proxy",
    "all_proxy",
];

/// Clears `command`'s environment down to [`INHERITED`] and turns credential prompts off, so a
/// missing credential fails instead of waiting: git's own on the terminal, and the window of the Git
/// Credential Manager, which Git for Windows sets up and a Linux host may have.
pub(crate) fn isolate(command: &mut Command) {
    command.env_clear();
    for name in INHERITED {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    command.env("GIT_TERMINAL_PROMPT", "0");
    command.env("GCM_INTERACTIVE", "never");
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;
    use std::process::Command;

    use super::{INHERITED, isolate};

    #[test]
    fn nobody_is_asked_for_a_credential() {
        let mut command = Command::new("git");
        isolate(&mut command);
        for (name, value) in [("GIT_TERMINAL_PROMPT", "0"), ("GCM_INTERACTIVE", "never")] {
            let set = command.get_envs().find(|(n, _)| *n == name);
            assert_eq!(set, Some((OsStr::new(name), Some(OsStr::new(value)))));
        }
    }

    #[test]
    fn nothing_that_steers_git_is_inherited() {
        assert!(
            INHERITED
                .iter()
                .all(|name| !name.to_ascii_uppercase().starts_with("GIT_")),
            "{INHERITED:?}"
        );
    }
}
