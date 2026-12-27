//! Fixture repositories for the `loom audit` and `loom contract` tests: the passing repository
//! of `loom-gate`'s fixtures as a real git repository, and a pull request on it.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use loom::gate_deps::{Deps, MergedStories};
use loom_gate::audit::SecretScan;
use loom_gate::ports::{BoxFuture, GithubFacts, PortError, PullRequestFacts};
use loom_gate::testing::{FakeApprovals, FakeGithub, FakeRuns};

pub type Res<T> = Result<T, Box<dyn std::error::Error>>;

/// The App id the fixture's `github.toml` pins `loom-contract` to.
pub const APP_ID: u64 = 424_242;

fn pass_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../loom-gate/tests/fixtures/repos/pass")
}

/// The planning repo `loom-gate`'s fixtures own.
pub fn planning_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../loom-gate/tests/fixtures/planning")
}

/// Runs git in `path` under a fixed identity; returns its trimmed stdout.
pub fn git(path: &Path, args: &[&str]) -> Res<String> {
    let out = Command::new("git")
        .current_dir(path)
        .args([
            "-c",
            "user.name=Loom Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .output()?;
    if !out.status.success() {
        return Err(format!("git {args:?}: {}", String::from_utf8_lossy(&out.stderr)).into());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

fn copy_tree(from: &Path, to: &Path) -> Res<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else if entry.file_name() != "github.toml" {
            fs::write(&target, fs::read(entry.path())?)?;
        }
    }
    Ok(())
}

/// The passing repository on `main`, in a temporary folder.
pub struct Repo {
    pub dir: tempfile::TempDir,
    pub path: PathBuf,
    pub main: String,
}

impl Repo {
    pub fn pass() -> Res<Self> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("repo");
        copy_tree(&pass_root(), &path)?;
        git(&path, &["init", "-q", "-b", "main"])?;
        git(&path, &["config", "core.autocrlf", "false"])?;
        git(&path, &["add", "-A"])?;
        git(&path, &["commit", "-q", "-m", "chore: fixture"])?;
        let main = git(&path, &["rev-parse", "HEAD"])?;
        Ok(Self { dir, path, main })
    }

    /// Adds a commit that appends a line to `CLAUDE.md` (a protected path), serves it as
    /// `pull/1/head` and returns the pull request, number 1.
    pub fn with_claude_md_pr(&self) -> Res<PullRequestFacts> {
        git(&self.path, &["switch", "-q", "-c", "head"])?;
        let file = self.path.join("CLAUDE.md");
        let text = fs::read_to_string(&file)?;
        fs::write(&file, format!("{text}\nOne more line.\n"))?;
        git(
            &self.path,
            &["commit", "-q", "-am", "feat: edit the instructions"],
        )?;
        let head_sha = git(&self.path, &["rev-parse", "HEAD"])?;
        git(&self.path, &["switch", "-q", "main"])?;
        git(&self.path, &["update-ref", "refs/pull/1/head", &head_sha])?;
        Ok(PullRequestFacts {
            number: 1,
            title: "feat: edit the instructions".to_owned(),
            body: String::new(),
            base_ref: "main".to_owned(),
            base_sha: self.main.clone(),
            head_sha,
        })
    }
}

/// The fake GitHub facts of the passing fixture.
pub fn facts() -> Res<GithubFacts> {
    let text = fs::read_to_string(pass_root().join("github.toml"))?;
    Ok(toml::from_str(&text)?)
}

/// A state store in which no story of any component is merged.
pub struct NoMergedStories;

impl MergedStories for NoMergedStories {
    fn merged<'a>(
        &'a self,
        _project: &'a str,
        _component: &'a str,
    ) -> BoxFuture<'a, Result<BTreeSet<String>, PortError>> {
        Box::pin(async { Ok(BTreeSet::new()) })
    }
}

/// Dependencies with fakes; clones come from `repo` and the data folder is `data`.
pub fn deps(repo: &Repo, github: &Arc<FakeGithub>, data: &Path) -> Deps {
    Deps {
        github: github.clone(),
        poster: github.clone(),
        runs: Arc::new(FakeRuns::none()),
        approvals: Arc::new(FakeApprovals::none()),
        merged: Arc::new(NoMergedStories),
        app_id: APP_ID,
        secret_scan: SecretScan::from_path(),
        git_auth: loom_run::git_auth::GitAuth::ambient(),
        data_dir: data.to_path_buf(),
        clone_url: Some(repo.path.to_string_lossy().into_owned()),
    }
}
