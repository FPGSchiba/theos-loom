//! The one way Loom runs `git` on a worker's clone (T5, spec P05 R-i).
//!
//! A worker owns its clone: its `.git/config`, hooks, `info/attributes` and objects are the
//! worker's to write. Git runs programs named by configuration, also in commands that look
//! read-only: `core.fsmonitor` when it refreshes the index, `core.alternateRefsCommand` when
//! `upload-pack` serves a repository with alternates, `filter.<name>.clean` and `.smudge` for a
//! path with a `filter` attribute, `gpg.program` when a commit is signed, `diff.<name>.textconv`,
//! `credential.helper`, hooks. Running those as Loom, with Loom's environment, would hand the
//! worker Loom's user and secrets.
//!
//! So Loom never lets such a clone's configuration decide. [`in_clone`] builds the `git` command
//! for it, and every Loom-side call on a worker's clone goes through it:
//!
//! 1. the environment is cleared down to what git needs to start; the system and global
//!    configuration are off (`GIT_CONFIG_NOSYSTEM`, `GIT_CONFIG_GLOBAL`, no attribute files);
//! 2. every key in the clone's own configuration is read (reading runs nothing) and **every key
//!    that is not on a short list of plain settings is overridden with an empty value** on the
//!    command line, where `-c` beats the repository's file. That list is closed: a key the worker
//!    adds, or a program-valued key git adds in a later version, is switched off without Loom
//!    having to know it. A filter named by `.gitattributes` has no program left to run;
//! 3. hooks, the fsmonitor, alternate refs, signing and external protocols are switched off by name
//!    as well;
//! 4. a clone that includes other configuration files, or that borrows objects from another
//!    repository (`objects/info/alternates`, found through `rev-parse`, so a `.git` file cannot hide
//!    it), is refused: [`GitError::Untrusted`].
//!
//! P03's setup of the clone before the worker runs, and what runs inside the worker's own sandbox,
//! are not covered by this and do not need to be.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::git::GitError;

/// A path that is nothing, for git settings that name a file or a directory.
#[cfg(unix)]
const NULL: &str = "/dev/null";
/// A path that is nothing, for git settings that name a file or a directory.
#[cfg(not(unix))]
const NULL: &str = "NUL";

/// What the clone's own configuration may hold and keep: plain settings that name no program.
fn allowed(key: &str) -> bool {
    let Some((section, rest)) = key.split_once('.') else {
        return false;
    };
    let section = section.to_ascii_lowercase();
    let variable = rest.rsplit('.').next().unwrap_or(rest).to_ascii_lowercase();
    let nested = rest.contains('.');
    match section.as_str() {
        "advice" | "color" | "gc" | "init" | "pull" | "push" | "fetch" | "extensions" => !nested,
        "core" => !nested && CORE.contains(&variable.as_str()),
        "user" => !nested && matches!(variable.as_str(), "name" | "email"),
        // A rewrite of URLs runs nothing, and blanking it would be worse than keeping it: an
        // empty `insteadOf` matches every URL. Loom's commands on a clone use no URL.
        "url" => nested,
        "remote" => nested && matches!(variable.as_str(), "url" | "fetch" | "tagopt"),
        "branch" => {
            nested
                && matches!(
                    variable.as_str(),
                    "remote" | "merge" | "rebase" | "description"
                )
        }
        _ => false,
    }
}

/// The `core.*` settings that are plain values.
const CORE: [&str; 13] = [
    "repositoryformatversion",
    "filemode",
    "bare",
    "logallrefupdates",
    "symlinks",
    "ignorecase",
    "precomposeunicode",
    "autocrlf",
    "eol",
    "safecrlf",
    "longpaths",
    "protectntfs",
    "quotepath",
];

/// What is switched off by name, whatever the clone's configuration says; it comes last, so it
/// wins over the blanked keys above.
fn fixed() -> [(&'static str, &'static str); 8] {
    [
        ("core.fsmonitor", "false"),
        ("core.hooksPath", NULL),
        ("core.alternateRefsCommand", ""),
        ("core.attributesFile", NULL),
        ("protocol.ext.allow", "never"),
        ("commit.gpgsign", "false"),
        ("tag.gpgsign", "false"),
        ("diff.external", ""),
    ]
}

/// The environment git gets: a cleared one, with the few variables it needs to start.
fn isolate(command: &mut Command) {
    command
        .env_clear()
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", NULL)
        .env("GIT_ATTR_NOSYSTEM", "1")
        .env("LANG", "C");
    for name in ["PATH", "SystemRoot", "SYSTEMROOT", "TEMP", "TMP", "TMPDIR"] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
}

/// `git` with the isolated environment, in `dir`.
fn bare_git(dir: &Path) -> Command {
    let mut command = Command::new("git");
    isolate(&mut command);
    command
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

/// The output of a git command that must succeed.
fn stdout_of(command: &mut Command, what: &str) -> Result<String, GitError> {
    let out = command.output().map_err(|source| GitError::Spawn {
        command: what.to_owned(),
        source,
    })?;
    if !out.status.success() {
        return Err(GitError::Failed {
            command: what.to_owned(),
            status: out.status,
            stderr: String::from_utf8_lossy(&out.stderr).trim().to_owned(),
        });
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The `-c key=value` arguments that make `work`'s configuration harmless, after refusing a clone
/// that cannot be made harmless (see the module's list).
///
/// # Errors
/// [`GitError::Untrusted`] for such a clone, or when git cannot read it at all.
pub fn overrides(work: &Path) -> Result<Vec<String>, GitError> {
    let untrusted = |reason: String| GitError::Untrusted {
        work: work.display().to_string(),
        reason,
    };
    let mut list = bare_git(work);
    list.args(["config", "--list", "-z"]);
    let listing = stdout_of(&mut list, "git config --list")?;
    let mut keys: Vec<&str> = Vec::new();
    for entry in listing.split('\0').filter(|e| !e.is_empty()) {
        let key = entry.split('\n').next().unwrap_or(entry);
        let lower = key.to_ascii_lowercase();
        if lower.starts_with("include.") || lower.starts_with("includeif.") {
            return Err(untrusted(
                "its configuration includes other files".to_owned(),
            ));
        }
        if key.contains('=') {
            return Err(untrusted(format!(
                "the configuration key {key:?} cannot be overridden"
            )));
        }
        keys.push(key);
    }
    let mut out = Vec::new();
    for key in keys {
        let arg = format!("{key}=");
        if !allowed(key) && !out.contains(&arg) {
            out.push(arg);
        }
    }
    out.extend(fixed().map(|(k, v)| format!("{k}={v}")));
    refuse_alternates(work)?;
    Ok(out)
}

/// Refuses a clone that borrows objects from somewhere else: `upload-pack` and friends would
/// read the alternate repository's configuration and run its refs command.
fn refuse_alternates(work: &Path) -> Result<(), GitError> {
    let mut dirs = bare_git(work);
    dirs.args(["rev-parse", "--git-dir", "--git-common-dir"]);
    let printed = stdout_of(&mut dirs, "git rev-parse --git-dir")?;
    for dir in printed.lines() {
        let alternates: PathBuf = work.join(dir).join("objects/info/alternates");
        if alternates.exists() {
            return Err(GitError::Untrusted {
                work: work.display().to_string(),
                reason: "it borrows objects from another repository (objects/info/alternates)"
                    .to_owned(),
            });
        }
    }
    Ok(())
}

/// `git -C work`, for the worker's clone `work`, with nothing of the clone's configuration that
/// could run a program. Add the git arguments and run it.
///
/// A commit also needs [`with_identity`]; nothing else of Loom's environment reaches git.
///
/// # Errors
/// [`GitError::Untrusted`] for a clone that cannot be made harmless.
pub fn in_clone(work: &Path) -> Result<Command, GitError> {
    let overrides = overrides(work)?;
    let mut command = bare_git(work);
    for setting in &overrides {
        command.arg("-c").arg(setting);
    }
    Ok(command)
}

/// Gives a command made by [`in_clone`] the identity a commit needs.
pub fn with_identity<'a>(command: &'a mut Command, name: &str, email: &str) -> &'a mut Command {
    command
        .env("GIT_AUTHOR_NAME", name)
        .env("GIT_AUTHOR_EMAIL", email)
        .env("GIT_COMMITTER_NAME", name)
        .env("GIT_COMMITTER_EMAIL", email)
}

/// What a git command printed, and whether it succeeded.
#[derive(Debug, Clone)]
pub struct Out {
    /// True when git exited with status 0.
    pub ok: bool,
    /// Stdout as text.
    pub stdout: String,
    /// Stderr as text, trimmed.
    pub stderr: String,
}

/// Runs `git <args>` in the clone `work`; an `Err` only when the clone is refused or git cannot be
/// started.
///
/// # Errors
/// [`GitError`].
pub fn run(work: &Path, args: &[&OsStr]) -> Result<Out, GitError> {
    run_as(work, None, args)
}

/// Like [`run`], with an identity for a commit.
///
/// # Errors
/// [`GitError`].
pub fn run_as(
    work: &Path,
    identity: Option<(&str, &str)>,
    args: &[&OsStr],
) -> Result<Out, GitError> {
    let mut command = in_clone(work)?;
    if let Some((name, email)) = identity {
        with_identity(&mut command, name, email);
    }
    let out = command
        .args(args)
        .output()
        .map_err(|source| GitError::Spawn {
            command: display(args),
            source,
        })?;
    Ok(Out {
        ok: out.status.success(),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).trim().to_owned(),
    })
}

/// Like [`run`], but a non-zero exit is an error too; returns stdout.
///
/// # Errors
/// [`GitError`].
pub fn run_ok(
    work: &Path,
    identity: Option<(&str, &str)>,
    args: &[&OsStr],
) -> Result<String, GitError> {
    let mut command = in_clone(work)?;
    if let Some((name, email)) = identity {
        with_identity(&mut command, name, email);
    }
    let out = command
        .args(args)
        .output()
        .map_err(|source| GitError::Spawn {
            command: display(args),
            source,
        })?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(GitError::Failed {
            command: display(args),
            status: out.status,
            stderr: String::from_utf8_lossy(&out.stderr).trim().to_owned(),
        })
    }
}

/// Like [`run_ok`], but stdout as the bytes git wrote, for a blob that is not text.
///
/// # Errors
/// [`GitError`].
pub fn run_bytes(work: &Path, args: &[&OsStr]) -> Result<Vec<u8>, GitError> {
    let out = in_clone(work)?
        .args(args)
        .output()
        .map_err(|source| GitError::Spawn {
            command: display(args),
            source,
        })?;
    if out.status.success() {
        Ok(out.stdout)
    } else {
        Err(GitError::Failed {
            command: display(args),
            status: out.status,
            stderr: String::from_utf8_lossy(&out.stderr).trim().to_owned(),
        })
    }
}

/// [`run_ok`] for an async caller, with `&str` arguments; trimmed stdout.
///
/// # Errors
/// [`GitError`].
pub async fn run_str(
    work: &Path,
    identity: Option<(&str, &str)>,
    args: &[&str],
) -> Result<String, GitError> {
    let work = work.to_path_buf();
    let identity = identity.map(|(n, e)| (n.to_owned(), e.to_owned()));
    let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
    tokio::task::spawn_blocking(move || {
        let os: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
        let who = identity.as_ref().map(|(n, e)| (n.as_str(), e.as_str()));
        run_ok(&work, who, &os).map(|s| s.trim().to_owned())
    })
    .await
    .map_err(|e| GitError::Spawn {
        command: "git".to_owned(),
        source: std::io::Error::other(e),
    })?
}

/// Fetches `sha` from the worker's clone `work` into the repository `into` (Loom's own), the way
/// Loom takes a worker's commits: no credential in git's environment, and `work`'s configuration
/// made harmless for the `upload-pack` that git starts inside it.
///
/// # Errors
/// [`GitError`].
pub fn fetch_from(into: &Path, work: &Path, sha: &str) -> Result<(), GitError> {
    let overrides = overrides(work)?;
    let mut command = bare_git(into);
    for setting in &overrides {
        command.arg("-c").arg(setting);
    }
    let from = work.display().to_string();
    let args = [
        "fetch",
        "-q",
        "--no-tags",
        "--no-recurse-submodules",
        &from,
        sha,
    ];
    let out = command
        .args(args)
        .output()
        .map_err(|source| GitError::Spawn {
            command: "git fetch".to_owned(),
            source,
        })?;
    if out.status.success() {
        Ok(())
    } else {
        Err(GitError::Failed {
            command: "git fetch".to_owned(),
            status: out.status,
            stderr: String::from_utf8_lossy(&out.stderr).trim().to_owned(),
        })
    }
}

fn display(args: &[&OsStr]) -> String {
    let rendered: Vec<_> = args.iter().map(|a| a.to_string_lossy()).collect();
    format!("git {}", rendered.join(" "))
}

#[cfg(test)]
mod tests {
    use super::allowed;

    #[test]
    fn only_plain_settings_are_kept() {
        for key in [
            "core.filemode",
            "core.bare",
            "remote.origin.url",
            "remote.origin.fetch",
            "branch.main.merge",
            "user.email",
            "extensions.worktreeConfig",
            "url.x.insteadOf",
        ] {
            assert!(allowed(key), "{key}");
        }
        for key in [
            "core.fsmonitor",
            "core.sshCommand",
            "core.hooksPath",
            "core.editor",
            "filter.lfs.clean",
            "diff.x.textconv",
            "merge.x.driver",
            "gpg.program",
            "credential.helper",
            "remote.origin.uploadpack",
            "remote.origin.pushurl",
            "alias.x",
            "nodots",
        ] {
            assert!(!allowed(key), "{key}");
        }
    }
}
