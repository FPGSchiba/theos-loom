//! The guard at the one entry for git and untrusted files (spec P05 §10.7 point 2, H7, decision
//! 0058): once a `Runner` is made, no git of `loom_run::git` and no read of `loom_run::jsonl` touches
//! anything under `<data_dir>/runs/`; only `UnstartedClone::git` gets there, before the start.
// Test code throughout, helpers included, as in `support/mod.rs`.
#![cfg(test)]

mod support;

use std::ffi::OsStr;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::time::Duration;

use loom_core::run::{RawStreamStore, RunId, StreamKind};
use loom_run::config::KitRef;
use loom_run::git::{self, Bound, Caps, GitError, Input};
use loom_run::git_auth::GitAuth;
use loom_run::launcher::LocalLauncher;
use loom_run::runner::Runner;
use loom_run::workspace::Workspace;
use support::{config, git as test_git, make_repo, plugin_json, spec};

/// A raw stream store that keeps nothing: these runners never start a run.
struct NoStore;

impl RawStreamStore for NoStore {
    type Error = std::io::Error;

    fn append(
        &self,
        _run: RunId,
        _stream: StreamKind,
        _chunk: &[u8],
    ) -> impl Future<Output = Result<(), Self::Error>> + Send {
        std::future::ready(Ok(()))
    }

    fn read(
        &self,
        _run: RunId,
        _stream: StreamKind,
    ) -> impl Future<Output = Result<Vec<u8>, Self::Error>> + Send {
        std::future::ready(Ok(Vec::new()))
    }
}

/// Makes a runner for `data` (which registers `<data>/runs`) and returns it.
fn runner(data: &Path) -> Runner<LocalLauncher, NoStore> {
    Runner::new(config(data), LocalLauncher::new("claude"), NoStore, None)
}

/// A data dir with a runner made for it and a repository at `<data>/runs/r1/work`.
fn world() -> (tempfile::TempDir, PathBuf, Runner<LocalLauncher, NoStore>) {
    let tmp = tempfile::tempdir().expect("tempdir");
    let data = tmp.path().join("data");
    let work = data.join("runs").join("r1").join("work");
    make_repo(&work, &[("a.txt", "a\n")]);
    let runner = runner(&data);
    (tmp, work, runner)
}

const CAPS: Caps = Caps {
    time: Duration::from_secs(30),
    data_bytes: 1 << 30,
};

const BOUND: Bound = Bound {
    records: 100,
    bytes: 1 << 20,
    separator: b'\n',
};

fn refused<T: std::fmt::Debug>(result: &Result<T, GitError>, what: &str) {
    assert!(
        matches!(result, Err(GitError::WorkerClone { .. })),
        "{what}: {result:?}"
    );
}

// AC: TU-05.1
#[tokio::test]
async fn every_entry_of_git_refuses_a_clone_under_the_runs_root() {
    let (_tmp, work, _runner) = world();
    let at = Some(work.as_path());
    let status: [&OsStr; 2] = ["rev-parse".as_ref(), "HEAD".as_ref()];
    refused(&git::run(at, &status).await, "run");
    refused(&git::run_str(at, &["rev-parse", "HEAD"]).await, "run_str");
    refused(&git::run_bytes(at, &status).await, "run_bytes");
    refused(
        &git::run_network(at, &status, Duration::from_secs(30)).await,
        "run_network",
    );
    refused(
        &git::run_network_env(at, &status, Duration::from_secs(30), &[]).await,
        "run_network_env",
    );
    refused(&git::run_capped(at, &status, CAPS).await, "run_capped");
    refused(
        &git::run_capped_with(at, &status, Input::default(), CAPS).await,
        "run_capped_with",
    );
    refused(
        &git::run_capped_bounded(at, &status, CAPS, BOUND).await,
        "run_capped_bounded",
    );
    refused(
        &git::run_capped_blocking(at, &status, CAPS),
        "run_capped_blocking",
    );
    refused(
        &git::run_capped_bounded_blocking(at, &status, CAPS, BOUND),
        "run_capped_bounded_blocking",
    );
    refused(&git::run_blocking(at, &status), "run_blocking");
    refused(&git::command(at, &status), "command");
    refused(&git::capped_command(at, &status, CAPS), "capped_command");
}

// AC: TU-05.1
#[tokio::test]
async fn a_clone_named_by_any_argument_is_refused_and_git_elsewhere_runs() {
    let (tmp, work, _runner) = world();
    let elsewhere = tmp.path().join("elsewhere");
    make_repo(&elsewhere, &[("b.txt", "b\n")]);
    let w = work.display().to_string();
    let git_dir = work.join(".git").display().to_string();
    let url = format!(
        "file://{}{}",
        if cfg!(windows) { "/" } else { "" },
        w.replace('\\', "/")
    );
    let forms: Vec<Vec<String>> = vec![
        vec!["-C".into(), w.clone(), "status".into()],
        vec!["--git-dir".into(), git_dir.clone(), "log".into()],
        vec![format!("--git-dir={git_dir}"), "log".into()],
        vec![format!("--work-tree={w}"), "status".into()],
        vec![
            "-c".into(),
            format!("include.path={git_dir}/config"),
            "log".into(),
        ],
        vec!["fetch".into(), "--".into(), w.clone()],
        vec!["fetch".into(), "--".into(), url],
        vec!["clone".into(), "--".into(), w.clone(), "copy".into()],
    ];
    for form in forms {
        let args: Vec<&OsStr> = form.iter().map(OsStr::new).collect();
        refused(&git::run(Some(&elsewhere), &args).await, &form.join(" "));
    }
    let head = git::run_str(Some(&elsewhere), &["rev-parse", "HEAD"])
        .await
        .expect("git runs outside the runs root");
    assert_eq!(head.len(), 40);
    // A variable the caller hands git is checked too.
    let index = work.join(".git").join("index");
    let env = [("GIT_INDEX_FILE", index.as_os_str())];
    let input = Input {
        env: &env,
        stdin: None,
    };
    refused(
        &git::run_capped_with(Some(&elsewhere), &["write-tree".as_ref()], input, CAPS).await,
        "GIT_INDEX_FILE",
    );
}

// AC: TU-05.1
#[cfg(unix)]
#[tokio::test]
async fn a_symlinked_path_into_the_runs_root_is_refused() {
    let (tmp, work, _runner) = world();
    let link = tmp.path().join("innocent");
    std::os::unix::fs::symlink(&work, &link).expect("symlink");
    refused(
        &git::run_str(Some(&link), &["status"]).await,
        "symlinked cwd",
    );
    let args: [&OsStr; 3] = ["-C".as_ref(), link.as_os_str(), "status".as_ref()];
    refused(&git::run(None, &args).await, "symlinked -C");
}

// AC: TU-05.1
#[tokio::test]
async fn only_an_unstarted_clone_runs_git_in_the_runs_root() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let repo = tmp.path().join("repo");
    make_repo(&repo, &[("a.txt", "a\n")]);
    let data = tmp.path().join("data");
    let _runner = runner(&data);
    let kit_repo = tmp.path().join("kit");
    let manifest = plugin_json("1.0.0");
    make_repo(
        &kit_repo,
        &[(".claude-plugin/plugin.json", manifest.as_str())],
    );
    let kit = KitRef {
        repository: kit_repo.display().to_string(),
        version: "v1".to_owned(),
    };
    let spec = spec(&repo, "story/ED-12", kit);

    let clone = Workspace::prepare(&config(&data), RunId::new(), &spec, &GitAuth::ambient())
        .await
        .expect("the runs' own clone is made past the guard");

    let head = clone.git(&["rev-parse", "HEAD"]).await.expect("setup git");
    assert_eq!(head, test_git(&repo, &["rev-parse", "HEAD"]));
    refused(
        &git::run_str(Some(clone.path()), &["rev-parse", "HEAD"]).await,
        "plain git in an unstarted clone",
    );
    // Even the setup may name only its own run directory under the runs root.
    let other = data.join("runs").join("other").join("work");
    make_repo(&other, &[("b.txt", "b\n")]);
    let other = other.display().to_string();
    refused(
        &clone.git(&["fetch", "--", &other]).await,
        "an unstarted clone reaching another run",
    );
    let _worker = clone.start();
}

// AC: TU-05.1
#[test]
fn a_log_under_the_runs_root_is_not_read() {
    let (_tmp, work, _runner) = world();
    let log = work.join(".git").join("loom").join("dispatches.jsonl");
    std::fs::create_dir_all(log.parent().expect("parent")).expect("mkdir");
    std::fs::write(&log, "1\n").expect("write");
    let read = loom_run::jsonl::read::<u32>(&log);
    assert!(
        read.as_ref()
            .is_err_and(|e| e.kind() == std::io::ErrorKind::PermissionDenied),
        "{read:?}"
    );
    let capped = loom_run::jsonl::read_capped(&log, 10);
    assert!(capped.is_err(), "{capped:?}");
}

/// Set in the child this test starts, with the variables git must not inherit.
const CHILD: &str = "LOOM_HOST_GUARD_CHILD";
/// The repository the child runs git in.
const REPO: &str = "LOOM_HOST_GUARD_REPO";

// AC: TU-05.1
#[tokio::test]
async fn variables_that_steer_git_are_not_inherited() {
    if let (Some(expected), Some(repo)) = (std::env::var_os(CHILD), std::env::var_os(REPO)) {
        // The child: its environment points git at another repository and adds config.
        let repo = PathBuf::from(repo);
        let dir = git::run_str(Some(&repo), &["rev-parse", "--absolute-git-dir"])
            .await
            .expect("git runs");
        assert_ne!(Some(dir.as_str()), expected.to_str(), "GIT_DIR reached git");
        let leaked = git::run_str(Some(&repo), &["config", "--get", "loom.leaked"]).await;
        assert!(
            matches!(leaked, Err(GitError::Failed { .. })),
            "GIT_CONFIG_COUNT reached git: {leaked:?}"
        );
        return;
    }
    let tmp = tempfile::tempdir().expect("tempdir");
    let repo = tmp.path().join("repo");
    make_repo(&repo, &[("a.txt", "a\n")]);
    let other = tmp.path().join("other");
    make_repo(&other, &[("b.txt", "b\n")]);
    let other_dir = test_git(&other, &["rev-parse", "--absolute-git-dir"]);
    let exe = std::env::current_exe().expect("test binary");
    let out = std::process::Command::new(exe)
        .args([
            "--exact",
            "variables_that_steer_git_are_not_inherited",
            "--nocapture",
        ])
        .env(CHILD, &other_dir)
        .env(REPO, &repo)
        .env("GIT_DIR", &other_dir)
        .env("GIT_CONFIG_COUNT", "1")
        .env("GIT_CONFIG_KEY_0", "loom.leaked")
        .env("GIT_CONFIG_VALUE_0", "yes")
        .output()
        .expect("the child runs");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success() && text.contains("1 passed"),
        "{text}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
}
