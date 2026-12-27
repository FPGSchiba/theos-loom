//! [`CloneView`]: [`RepoView`] on a worker's own clone, with git and files.
//!
//! Only the container uses it, for the Stop hook and `loom kit check`: there the clone is the
//! worker's own business. Loom's side reads `loom::verdict::CapturedView` instead (decision 0058).

use std::collections::BTreeSet;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::view::{DEFAULT_MAX_DOCUMENT_BYTES, PlanTree, RepoView, Rev};
use super::{CheckError, PrView, git, pr_view, safe_path};
use crate::dispatch;
use crate::jsonl::{self, Capped};

/// A pull request lookup: the branch checked out in the given work tree, or `None`.
pub type PrLookup<'a> = &'a (dyn Fn(&Path) -> Result<Option<PrView>, CheckError> + Send + Sync);

/// A [`RepoView`] of the clone at a directory.
pub struct CloneView<'a> {
    dir: PathBuf,
    max_document_bytes: u64,
    pr: Option<PrLookup<'a>>,
}

impl<'a> CloneView<'a> {
    /// The view of the clone whose top level is `dir`. Its pull request comes from `gh`.
    #[must_use]
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            max_document_bytes: DEFAULT_MAX_DOCUMENT_BYTES,
            pr: None,
        }
    }

    /// The same view with another cap on the documents it reads.
    #[must_use]
    pub fn with_max_document_bytes(mut self, cap: u64) -> Self {
        self.max_document_bytes = cap;
        self
    }

    /// The same view with the pull request looked up by `pr` instead of `gh pr view`: the one
    /// seam in the checks (Rust's `Command` finds only `gh.exe` on `PATH`, so a fake `gh` script
    /// cannot stand in on Windows).
    #[must_use]
    pub fn with_pr(mut self, pr: PrLookup<'a>) -> Self {
        self.pr = Some(pr);
        self
    }

    fn too_big(&self, path: &str) -> CheckError {
        CheckError::DocumentTooBig {
            path: path.to_owned(),
            cap: self.max_document_bytes,
        }
    }

    /// The file `path` of the work tree, as a file of the clone and no link out of it.
    fn work_file(&self, path: &str) -> Result<Option<Vec<u8>>, CheckError> {
        let file = safe_path::inside(&self.dir, path)?;
        if !file.is_file() {
            return Ok(None);
        }
        let io = |source| CheckError::Io {
            what: format!("cannot read {path}"),
            source,
        };
        let mut bytes = Vec::new();
        fs::File::open(&file)
            .map_err(io)?
            .take(self.max_document_bytes.saturating_add(1))
            .read_to_end(&mut bytes)
            .map_err(io)?;
        if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > self.max_document_bytes {
            return Err(self.too_big(path));
        }
        Ok(Some(bytes))
    }

    /// The bytes of the blob `object`, as git stores them.
    fn head_bytes(&self, object: &str) -> Result<Vec<u8>, CheckError> {
        git::bytes_ok(&self.dir, &["cat-file", "blob", object])
    }

    /// The file `path` at `HEAD`.
    fn head_file(&self, path: &str) -> Result<Option<Vec<u8>>, CheckError> {
        safe_path::relative(path)?;
        let object = format!("HEAD:{path}");
        let kind = git::run(&self.dir, &["cat-file", "-t", &object])?;
        if !kind.ok || kind.stdout.trim() != "blob" {
            return Ok(None);
        }
        let size = git::run_ok(&self.dir, &["cat-file", "-s", &object])?;
        if size
            .trim()
            .parse::<u64>()
            .is_ok_and(|n| n <= self.max_document_bytes)
        {
            return self.head_bytes(&object).map(Some);
        }
        Err(self.too_big(path))
    }
}

impl RepoView for CloneView<'_> {
    fn head(&self) -> Result<String, CheckError> {
        Ok(git::run_ok(&self.dir, &["rev-parse", "HEAD"])?
            .trim()
            .to_owned())
    }

    fn dirty_paths(&self) -> Result<Vec<String>, CheckError> {
        let status = git::run_ok(
            &self.dir,
            &["status", "--porcelain", "-z", "--untracked-files=all"],
        )?;
        let mut paths = Vec::new();
        let mut fields = status.split('\0').filter(|f| !f.is_empty());
        while let Some(field) = fields.next() {
            let (xy, path) = field.split_at(field.len().min(2));
            paths.push(path.trim_start().to_owned());
            // A rename or copy is followed by its source path as a field of its own.
            if xy.starts_with(['R', 'C']) {
                fields.next();
            }
        }
        Ok(paths)
    }

    fn blob_at(&self, rev: Rev, path: &str) -> Result<Option<Vec<u8>>, CheckError> {
        match rev {
            Rev::Head => self.head_file(path),
            Rev::Snapshot => self.work_file(path),
        }
    }

    fn base(&self) -> Result<Option<String>, CheckError> {
        let found = git::run(
            &self.dir,
            &["merge-base", "HEAD", "refs/remotes/origin/HEAD"],
        )?;
        let base = found.stdout.trim().to_owned();
        Ok((found.ok && !base.is_empty()).then_some(base))
    }

    fn added_paths(&self, base: &str) -> Result<BTreeSet<String>, CheckError> {
        let mut paths = BTreeSet::new();
        let added = git::run_ok(
            &self.dir,
            &["diff", "--name-only", "-z", "--diff-filter=A", base, "HEAD"],
        )?;
        let untracked = git::run_ok(
            &self.dir,
            &["ls-files", "-z", "--others", "--exclude-standard"],
        )?;
        for listing in [added, untracked] {
            paths.extend(
                listing
                    .split('\0')
                    .filter(|p| !p.is_empty())
                    .map(str::to_owned),
            );
        }
        Ok(paths)
    }

    fn log_bytes(&self, name: &str) -> Result<Vec<u8>, CheckError> {
        let log = |reason: String| CheckError::Log {
            name: name.to_owned(),
            reason,
        };
        let path = dispatch::git_dir(&self.dir)
            .map_err(|e| log(e.to_string()))?
            .join("loom")
            .join(name);
        match jsonl::read_capped(&path, jsonl::MAX_BYTES).map_err(|e| log(e.to_string()))? {
            None => Ok(Vec::new()),
            Some(Capped::Whole(bytes)) => Ok(bytes),
            Some(Capped::Cut(_)) => Err(log(format!("longer than {} bytes", jsonl::MAX_BYTES))),
        }
    }

    fn pr(&self) -> Result<Option<PrView>, CheckError> {
        match self.pr {
            Some(lookup) => lookup(&self.dir),
            None => pr_view(&self.dir),
        }
    }

    fn remote_tip(&self) -> Result<Option<String>, CheckError> {
        let upstream = git::run(&self.dir, &["rev-parse", "@{u}"])?;
        Ok(upstream.ok.then(|| upstream.stdout.trim().to_owned()))
    }

    fn plan_tree(&self) -> Result<Result<PlanTree, String>, CheckError> {
        Ok(match not_clone_root(&self.dir)? {
            Some(why) => Err(why),
            None => Ok(PlanTree::at(&self.dir)),
        })
    }

    /// A second clone that borrows this one's objects, checked out at `base`: git writes the files
    /// and nothing of the worker's clone changes.
    fn base_tree(&self, base: &str) -> Result<PlanTree, CheckError> {
        let dir = tempfile::tempdir().map_err(|source| CheckError::Io {
            what: "cannot make a folder for the planning tree".to_owned(),
            source,
        })?;
        let (from, to) = (path_text(&self.dir)?, path_text(dir.path())?);
        let clone = [
            "clone",
            "--quiet",
            "--shared",
            "--no-checkout",
            "--",
            from,
            to,
        ];
        git::run_ok(&self.dir, &clone)?;
        let checkout = [
            "-c",
            "core.autocrlf=false",
            "checkout",
            "--quiet",
            "--detach",
            base,
        ];
        git::run_ok(dir.path(), &checkout)?;
        Ok(PlanTree::owning(dir.path().to_owned(), Arc::new(dir)))
    }
}

/// `path` as an argument of git.
fn path_text(path: &Path) -> Result<&str, CheckError> {
    path.to_str()
        .ok_or_else(|| CheckError::Git(format!("{} is not UTF-8", path.display())))
}

/// Why `dir` is not the root of its clone, or `None` when it is.
///
/// Git names paths from the top of the clone, the plan reader from `dir`; they only agree when
/// `dir` is that top (`--show-prefix` is empty there). The slicer check and the Stop hook both ask
/// this before they read or edit anything.
pub(crate) fn not_clone_root(dir: &Path) -> Result<Option<String>, CheckError> {
    let prefix = git::run_ok(dir, &["rev-parse", "--show-prefix"])?;
    let prefix = prefix.trim();
    if prefix.is_empty() {
        return Ok(None);
    }
    Ok(Some(format!(
        "the output folder is not the root of its clone: {} is inside it at {}",
        dir.display(),
        prefix.trim_end_matches('/')
    )))
}
