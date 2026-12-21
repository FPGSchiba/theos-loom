//! `clone_git`: git on a worker's clone never runs what the clone's configuration names.
//!
//! One hostile clone per mechanism. Each test first proves the mechanism is real (plain `git` runs
//! the program and leaves the marker), then that the call through `clone_git` leaves none and
//! still does its work.
#![cfg(unix)]
// Test code throughout.
#![cfg(test)]

use std::ffi::OsStr;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use loom_run::clone_git::{run, run_as, run_ok};
use loom_run::git::GitError;

type Res<T> = Result<T, Box<dyn std::error::Error>>;

fn plain(dir: &Path, args: &[&str]) -> Res<String> {
    let out = Command::new("git")
        .current_dir(dir)
        .args(["-c", "user.name=T", "-c", "user.email=t@example.test"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .output()?;
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// A repository with one commit.
struct Clone {
    _tmp: tempfile::TempDir,
    work: PathBuf,
    marker: PathBuf,
}

impl Clone {
    fn new() -> Res<Self> {
        let tmp = tempfile::tempdir()?;
        let work = tmp.path().join("work");
        fs::create_dir_all(&work)?;
        plain(&work, &["init", "-q", "-b", "main"])?;
        fs::write(work.join("a.txt"), "a\n")?;
        plain(&work, &["add", "."])?;
        plain(&work, &["commit", "-q", "-m", "first"])?;
        let marker = tmp.path().join("ran");
        Ok(Self {
            _tmp: tmp,
            work,
            marker,
        })
    }

    /// A script that leaves the marker and exits with `code`.
    fn script(&self, name: &str, code: i32) -> Res<PathBuf> {
        let path = self.work.join(".git").join(name);
        fs::write(
            &path,
            format!(
                "#!/bin/sh\ntouch '{}'\nexit {code}\n",
                self.marker.display()
            ),
        )?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755))?;
        Ok(path)
    }

    fn config(&self, key: &str, value: &str) -> Res<()> {
        plain(&self.work, &["config", key, value])?;
        Ok(())
    }

    fn ran(&self) -> bool {
        self.marker.exists()
    }

    fn reset(&self) {
        let _ = fs::remove_file(&self.marker);
    }
}

fn args<'a>(list: &'a [&'a str]) -> Vec<&'a OsStr> {
    list.iter().map(OsStr::new).collect()
}

#[test]
fn an_fsmonitor_hook_is_not_run_when_the_index_is_refreshed() -> Res<()> {
    let c = Clone::new()?;
    let hook = c.script("fsmonitor-hook", 0)?;
    c.config("core.fsmonitor", &hook.display().to_string())?;
    plain(&c.work, &["status"])?;
    assert!(c.ran(), "plain git runs the fsmonitor hook");
    c.reset();
    fs::write(c.work.join("a.txt"), "changed\n")?;

    let out = run(&c.work, &args(&["status", "--porcelain"]))?;

    assert!(!c.ran(), "the fsmonitor hook ran");
    assert!(out.ok && out.stdout.contains("a.txt"), "{out:?}");
    Ok(())
}

#[test]
fn a_clean_filter_is_not_run_when_files_are_added() -> Res<()> {
    let c = Clone::new()?;
    let filter = c.script("filter", 0)?;
    c.config("filter.pwn.clean", &format!("{} #", filter.display()))?;
    fs::write(c.work.join(".gitattributes"), "*.txt filter=pwn\n")?;
    fs::write(c.work.join("a.txt"), "changed\n")?;
    plain(&c.work, &["add", "-A"])?;
    assert!(c.ran(), "plain git runs the clean filter");
    plain(&c.work, &["reset", "-q"])?;
    c.reset();

    run_ok(&c.work, None, &args(&["add", "-A"]))?;

    assert!(!c.ran(), "the clean filter ran");
    let staged = run_ok(&c.work, None, &args(&["diff", "--cached", "--name-only"]))?;
    assert!(staged.contains("a.txt"), "{staged}");
    Ok(())
}

#[test]
fn a_signing_program_is_not_run_when_a_commit_is_made() -> Res<()> {
    let c = Clone::new()?;
    let gpg = c.script("gpg", 1)?;
    c.config("gpg.program", &gpg.display().to_string())?;
    c.config("commit.gpgsign", "true")?;
    let signed = Command::new("git")
        .current_dir(&c.work)
        .args(["-c", "user.name=T", "-c", "user.email=t@example.test"])
        .args(["commit", "-q", "--allow-empty", "-m", "x"])
        .output()?;
    assert!(
        c.ran() && !signed.status.success(),
        "plain git runs the signer"
    );
    c.reset();

    let made = run_as(
        &c.work,
        Some(("Loom", "loom@example.test")),
        &args(&["commit", "-q", "--allow-empty", "-m", "second"]),
    )?;

    assert!(!c.ran(), "the signing program ran");
    assert!(made.ok, "{made:?}");
    let author = plain(&c.work, &["log", "-1", "--format=%an <%ae>"])?;
    assert_eq!(author, "Loom <loom@example.test>");
    Ok(())
}

#[test]
fn a_hook_of_the_clone_is_not_run_when_a_commit_is_made() -> Res<()> {
    let c = Clone::new()?;
    let hooks = c.work.join(".git/hooks");
    fs::create_dir_all(&hooks)?;
    for name in ["pre-commit", "commit-msg", "post-commit"] {
        let script = c.script(name, 0)?;
        fs::rename(&script, hooks.join(name))?;
    }
    plain(&c.work, &["commit", "-q", "--allow-empty", "-m", "plain"])?;
    assert!(c.ran(), "plain git runs the hooks");
    c.reset();

    let made = run_as(
        &c.work,
        Some(("Loom", "loom@example.test")),
        &args(&["commit", "-q", "--allow-empty", "-m", "isolated"]),
    )?;

    assert!(!c.ran(), "a hook ran");
    assert!(made.ok, "{made:?}");
    Ok(())
}

#[test]
fn any_program_valued_key_that_is_not_known_is_switched_off() -> Res<()> {
    // A key that no list of Loom's names: the textconv of a diff driver, run by `git log -p`.
    let c = Clone::new()?;
    let conv = c.script("textconv", 0)?;
    c.config("diff.pwn.textconv", &conv.display().to_string())?;
    fs::write(c.work.join(".gitattributes"), "*.txt diff=pwn\n")?;
    fs::write(c.work.join("a.txt"), "changed\n")?;
    plain(&c.work, &["add", "-A"])?;
    plain(&c.work, &["commit", "-q", "-m", "second"])?;
    plain(&c.work, &["log", "-p", "-1"])?;
    assert!(c.ran(), "plain git runs the textconv");
    c.reset();

    // The key is blanked: a command that would use it fails closed (git cannot run ""), it
    // never runs the program; the commands Loom makes do not use it and work.
    let patch = run(&c.work, &args(&["log", "-p", "-1"]))?;
    let hashes = run_ok(&c.work, None, &args(&["log", "--format=%H"]))?;

    assert!(!c.ran(), "the textconv ran");
    assert!(!patch.ok, "{patch:?}");
    assert_eq!(hashes.lines().count(), 2, "{hashes}");
    Ok(())
}

#[test]
fn a_clone_that_includes_other_configuration_or_borrows_objects_is_refused() -> Res<()> {
    let c = Clone::new()?;
    let extra = c.work.join(".git/extra-config");
    fs::write(&extra, "[core]\n\tfsmonitor = true\n")?;
    c.config("include.path", &extra.display().to_string())?;
    let included = run(&c.work, &args(&["status"]));
    assert!(
        matches!(included, Err(GitError::Untrusted { .. })),
        "{included:?}"
    );

    let d = Clone::new()?;
    fs::create_dir_all(d.work.join(".git/objects/info"))?;
    fs::write(d.work.join(".git/objects/info/alternates"), "/nowhere\n")?;
    let borrowed = run(&d.work, &args(&["status"]));
    assert!(
        matches!(borrowed, Err(GitError::Untrusted { .. })),
        "{borrowed:?}"
    );

    // A linked work tree has a `.git` file; its common git directory is looked at too.
    let e = Clone::new()?;
    let linked = e.work.parent().ok_or("no parent")?.join("linked");
    plain(
        &e.work,
        &["worktree", "add", "-q", &linked.display().to_string()],
    )?;
    assert!(linked.join(".git").is_file());
    fs::create_dir_all(e.work.join(".git/objects/info"))?;
    fs::write(e.work.join(".git/objects/info/alternates"), "/nowhere\n")?;
    let via_file = run(&linked, &args(&["status"]));
    assert!(
        matches!(via_file, Err(GitError::Untrusted { .. })),
        "{via_file:?}"
    );
    Ok(())
}

#[test]
fn a_plain_clone_works_with_its_own_settings() -> Res<()> {
    let c = Clone::new()?;
    c.config("branch.main.remote", "origin")?;
    c.config("remote.origin.url", "/somewhere")?;
    c.config("user.name", "Worker")?;
    let head = run_ok(&c.work, None, &args(&["rev-parse", "HEAD"]))?;
    assert_eq!(head.trim().len(), 40);
    let author = run_ok(&c.work, None, &args(&["config", "user.name"]))?;
    assert_eq!(author.trim(), "Worker");
    Ok(())
}
