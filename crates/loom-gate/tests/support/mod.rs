//! Builds a git repository out of the passing fixture and overlays on it (spec §5.13).
//!
//! `fixtures/repos/pass` is a tree plus a `github.toml` of fake GitHub facts. An overlay
//! (`fixtures/repos/overlays/<name>/`, or `fixtures/prs/<name>/` when named `prs/<name>`, the
//! pull request fixtures of the contract) changes it: its files replace the fixture's, a `.remove`
//! file lists paths to delete, and its `github.toml` is merged into the facts (tables merge,
//! every other value replaces). The tree becomes a git repository in a temporary directory,
//! committed through `loom_run::git` under a fixed author and author date.

use std::fs;
use std::path::{Path, PathBuf};

use loom_gate::ports::{GithubFacts, PullRequestFacts};
use loom_run::git::{self, GitError};
use tempfile::TempDir;

/// The facts file of a fixture or overlay; it is never committed.
const FACTS: &str = "github.toml";
/// The overlay file that lists the paths to delete; it is never committed.
const REMOVE: &str = ".remove";

/// What building a fixture can run into.
#[derive(Debug, thiserror::Error)]
pub enum FixtureError {
    /// A file or folder could not be read or written.
    #[error("{path}: {source}")]
    Io {
        /// The path.
        path: String,
        /// The error.
        source: std::io::Error,
    },
    /// Git failed.
    #[error(transparent)]
    Git(#[from] GitError),
    /// The facts are not a `GithubFacts`, or an overlay is not there.
    #[error("{0}")]
    Facts(String),
}

fn io(path: &Path) -> impl FnOnce(std::io::Error) -> FixtureError + '_ {
    move |source| FixtureError::Io {
        path: path.display().to_string(),
        source,
    }
}

/// A repository of one commit on `main`, with the facts of its GitHub side.
pub struct Fixture {
    _dir: TempDir,
    /// The repository.
    pub path: PathBuf,
    /// Its head commit.
    pub head: String,
    /// The fake GitHub facts.
    pub facts: GithubFacts,
}

/// A repository with a base commit on `main` and a head branch `head` on top of it.
pub struct PrFixture {
    _dir: TempDir,
    /// The repository.
    pub path: PathBuf,
    /// The base commit (`main`).
    pub base: String,
    /// The head commit (`head`).
    pub head: String,
    /// The fake GitHub facts.
    pub facts: GithubFacts,
    /// The pull request: number 1, the first commit message as title.
    pub pr: PullRequestFacts,
}

fn fixtures_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/repos")
}

impl Fixture {
    /// Builds the fixture `name` (a folder of `fixtures/repos`, `pass`) with `overlays` on it
    /// into one commit, `chore: fixture`.
    ///
    /// # Errors
    /// [`FixtureError`].
    pub async fn build(name: &str, overlays: &[&str]) -> Result<Self, FixtureError> {
        Self::build_with(name, overlays, &[]).await
    }

    /// As [`Fixture::build`], with `extra` files (path, content) written after the overlays,
    /// for content a test must assemble itself and no commit may hold (a fake secret).
    ///
    /// # Errors
    /// [`FixtureError`].
    pub async fn build_with(
        name: &str,
        overlays: &[&str],
        extra: &[(&str, &str)],
    ) -> Result<Self, FixtureError> {
        let dir = tempfile::tempdir().map_err(io(Path::new("tempdir")))?;
        let path = dir.path().join("repo");
        let mut facts = load_base(name, &path)?;
        for overlay in overlays {
            apply_overlay(overlay, &path, &mut facts)?;
        }
        for (file, content) in extra {
            let target = path.join(file);
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent).map_err(io(parent))?;
            }
            fs::write(&target, content).map_err(io(&target))?;
        }
        init(&path).await?;
        let head = commit(&path, "chore: fixture", true).await?;
        Ok(Self {
            _dir: dir,
            path,
            head,
            facts: into_facts(facts)?,
        })
    }

    /// Builds a pull request on the passing fixture: the base commit `chore: base` from
    /// `base_overlays`, then a branch `head` whose first commit (`commits[0]`) holds the
    /// `head_overlays` and which gets one empty commit per further message.
    ///
    /// # Errors
    /// [`FixtureError`].
    pub async fn pr(
        base_overlays: &[&str],
        head_overlays: &[&str],
        commits: &[&str],
    ) -> Result<PrFixture, FixtureError> {
        let dir = tempfile::tempdir().map_err(io(Path::new("tempdir")))?;
        let path = dir.path().join("repo");
        let mut facts = load_base("pass", &path)?;
        for overlay in base_overlays {
            apply_overlay(overlay, &path, &mut facts)?;
        }
        init(&path).await?;
        let base = commit(&path, "chore: base", true).await?;
        git::run_str(Some(&path), &["switch", "-q", "-c", "head"]).await?;
        for overlay in head_overlays {
            apply_overlay(overlay, &path, &mut facts)?;
        }
        let first = commits.first().copied().unwrap_or("feat: head");
        let mut head = commit(&path, first, true).await?;
        for message in commits.iter().skip(1) {
            head = commit(&path, message, false).await?;
        }
        Ok(PrFixture {
            _dir: dir,
            path,
            facts: into_facts(facts)?,
            pr: PullRequestFacts {
                number: 1,
                title: first.to_owned(),
                body: String::new(),
                base_ref: "main".to_owned(),
                base_sha: base.clone(),
                head_sha: head.clone(),
            },
            base,
            head,
        })
    }
}

/// Copies fixture `name` into `into` (not its facts file) and returns its facts.
fn load_base(name: &str, into: &Path) -> Result<toml::Table, FixtureError> {
    let root = fixtures_root().join(name);
    copy_tree(&root, into, true)?;
    let facts_file = root.join(FACTS);
    let facts = fs::read_to_string(&facts_file).map_err(io(&facts_file))?;
    facts
        .parse::<toml::Table>()
        .map_err(|e| FixtureError::Facts(format!("{name}/{FACTS}: {e}")))
}

fn into_facts(table: toml::Table) -> Result<GithubFacts, FixtureError> {
    table
        .try_into()
        .map_err(|e| FixtureError::Facts(format!("the facts: {e}")))
}

/// Copies the tree at `from` to `to`; at the `top` of a fixture or overlay, not its facts file
/// and its `.remove`.
fn copy_tree(from: &Path, to: &Path, top: bool) -> Result<(), FixtureError> {
    fs::create_dir_all(to).map_err(io(to))?;
    for entry in fs::read_dir(from).map_err(io(from))? {
        let entry = entry.map_err(io(from))?;
        let name = entry.file_name();
        let target = to.join(&name);
        if entry.file_type().map_err(io(from))?.is_dir() {
            copy_tree(&entry.path(), &target, false)?;
        } else if !(top && (name == FACTS || name == REMOVE)) {
            // Read and write rather than `fs::copy`, which keeps the source's modification time
            // on some systems: a file of the same size and time as the one it replaces would look
            // unchanged to `git add`.
            let content = fs::read(entry.path()).map_err(io(&entry.path()))?;
            fs::write(&target, content).map_err(io(&target))?;
        }
    }
    Ok(())
}

fn apply_overlay(overlay: &str, into: &Path, facts: &mut toml::Table) -> Result<(), FixtureError> {
    let root = match overlay.strip_prefix("prs/") {
        Some(name) => fixtures_root().join("../prs").join(name),
        None => fixtures_root().join("overlays").join(overlay),
    };
    if !root.is_dir() {
        return Err(FixtureError::Facts(format!("no overlay `{overlay}`")));
    }
    if let Ok(list) = fs::read_to_string(root.join(REMOVE)) {
        for line in list.lines().map(str::trim).filter(|l| !l.is_empty()) {
            let target = into.join(line);
            if target.is_dir() {
                fs::remove_dir_all(&target).map_err(io(&target))?;
            } else {
                fs::remove_file(&target).map_err(io(&target))?;
            }
        }
    }
    copy_tree(&root, into, true)?;
    if let Ok(patch) = fs::read_to_string(root.join(FACTS)) {
        let patch: toml::Table = patch
            .parse()
            .map_err(|e| FixtureError::Facts(format!("{overlay}/{FACTS}: {e}")))?;
        merge(facts, patch);
    }
    Ok(())
}

/// Merges `patch` into `base`: tables merge, every other value replaces.
fn merge(base: &mut toml::Table, patch: toml::Table) {
    for (key, value) in patch {
        match (base.get_mut(&key), value) {
            (Some(toml::Value::Table(into)), toml::Value::Table(from)) => merge(into, from),
            (_, value) => {
                base.insert(key, value);
            }
        }
    }
}

async fn init(path: &Path) -> Result<(), FixtureError> {
    git::run_str(Some(path), &["init", "-q", "-b", "main"]).await?;
    git::run_str(Some(path), &["config", "core.autocrlf", "false"]).await?;
    Ok(())
}

/// Commits (after `git add -A` when `all`) under a fixed author and author date; returns the sha.
async fn commit(path: &Path, message: &str, all: bool) -> Result<String, FixtureError> {
    if all {
        git::run_str(Some(path), &["add", "-A"]).await?;
    }
    git::run_str(
        Some(path),
        &[
            "-c",
            "user.name=Loom Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-q",
            "--allow-empty",
            "--date=2026-01-01T00:00:00Z",
            "-m",
            message,
        ],
    )
    .await?;
    Ok(git::run_str(Some(path), &["rev-parse", "HEAD"]).await?)
}
