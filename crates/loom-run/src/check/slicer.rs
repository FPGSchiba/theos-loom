//! The slicer's check (R-m): the output is a valid planning tree, every new story of the brief's
//! epic that is not dropped has a key, and every story file new against the planning copy says `origin: sliced`.
//!
//! The output directory is the planning copy: a git working copy, seeded with the planning repo
//! and its root at the directory, a clone whose `origin/HEAD` is the seed. A story file is new when
//! it was added since the seed (`git diff --diff-filter=A` from `git merge-base HEAD origin/HEAD`)
//! or is untracked. When that base cannot be found the check fails: it never passes silently. The
//! slicer commits its stories, so uncommitted changes are a failure too, except under `_bmad/`,
//! where `loom kit provision` put the kit's scripts. The brief's `output_dir` is absolute by contract and used as it is; a
//! relative one is taken inside `work` like any brief path.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use loom_core::kit::Brief;
use loom_plan::{Epic, Initiative, Severity, Story};

use super::{CheckError, Failure, Report, git, safe_path};

/// The brief's output directory: absolute as it is, relative inside `work`.
pub(crate) fn output_dir(brief: &Brief, work: &Path) -> Result<PathBuf, CheckError> {
    let out = brief
        .output_dir
        .as_deref()
        .ok_or(CheckError::MissingField {
            field: "output_dir",
        })?;
    if Path::new(out).is_absolute() {
        Ok(PathBuf::from(out))
    } else {
        safe_path::inside(work, out)
    }
}

pub(super) fn check(brief: &Brief, work: &Path) -> Result<Report, CheckError> {
    let out_dir = output_dir(brief, work)?;
    let epic_path = brief
        .epic
        .as_deref()
        .ok_or(CheckError::MissingField { field: "epic" })?;

    if let Some(why) = not_clone_root(&out_dir)? {
        let mut report = Report::default();
        report.failures.push(Failure::new(why));
        return Ok(report);
    }

    let repo = loom_plan::read(&out_dir)?;
    let mut report = Report::default();
    for finding in loom_plan::check(&repo)
        .into_iter()
        .filter(|f| f.severity == Severity::Error)
    {
        report.failures.push(Failure::new(format!(
            "{} in {}: {}",
            finding.rule, finding.path, finding.message
        )));
    }

    let mut epics = Vec::new();
    for component in &repo.components {
        if let Some(initiative) = &component.initiative {
            collect_epics(initiative, &mut epics);
        }
    }
    let new_files = new_paths(&out_dir)?;
    if let Some(epic) = epics.iter().find(|e| e.path == epic_path) {
        // Only the slicer's own new stories need a key; an older keyless draft is `loom plan
        // check`'s business, and the Stop hook never keys it.
        if let Ok(new) = &new_files {
            for story in epic.stories.iter().filter(|s| needs_key(s, new)) {
                report
                    .failures
                    .push(Failure::new(format!("story has no key: {}", story.path())));
            }
        }
    } else {
        report
            .failures
            .push(Failure::new(format!("epic not found: {epic_path}")));
    }

    let dirty = uncommitted(&out_dir)?;
    if !dirty.is_empty() {
        report.failures.push(Failure::new(format!(
            "uncommitted changes in the output folder: commit them ({})",
            dirty.join(", ")
        )));
    }
    let new_files = match new_files {
        Ok(paths) => paths,
        Err(why) => {
            report.failures.push(Failure::new(format!(
                "cannot tell which stories are new: {why}"
            )));
            return Ok(report);
        }
    };
    let mut stories = Vec::new();
    for component in &repo.components {
        stories.extend(&component.backlog);
        if let Some(initiative) = &component.initiative {
            collect_stories(initiative, &mut stories);
        }
    }
    for story in stories {
        let Some(file) = &story.file else { continue };
        if new_files.contains(&file.path) && file.front.origin.is_none() {
            report.failures.push(Failure::new(format!(
                "new story lacks `origin: sliced`: {}",
                file.path
            )));
        }
    }
    Ok(report)
}

fn collect_epics<'a>(initiative: &'a Initiative, out: &mut Vec<&'a Epic>) {
    out.extend(&initiative.epics);
    for child in &initiative.children {
        collect_epics(child, out);
    }
}

fn collect_stories<'a>(initiative: &'a Initiative, out: &mut Vec<&'a Story>) {
    out.extend(&initiative.stories);
    for epic in &initiative.epics {
        out.extend(&epic.stories);
    }
    for child in &initiative.children {
        collect_stories(child, out);
    }
}

/// Why the output folder is not the root of its clone, or `None` when it is.
///
/// Git names paths from the top of the clone, the plan reader from `dir`; they only agree when
/// the output folder is that top (`--show-prefix` is empty there). The check and the Stop hook
/// both ask this before they read or edit anything.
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

/// True when the slicer owes `story` a key: it has none, is not dropped, and is new (its file is
/// in `new`, from [`new_paths`]). This is the same set the Stop hook's key assignment covers
/// (`loom_plan::keys::assign_only` skips dropped and keyed stories and takes only `new`).
fn needs_key(story: &Story, new: &BTreeSet<String>) -> bool {
    story.key().is_none()
        && !story.is_dropped()
        && story.file.as_ref().is_some_and(|f| new.contains(&f.path))
}

/// Story files new since the seed, with `/` separators: added between `merge-base HEAD
/// origin/HEAD` and HEAD, or untracked. The inner `Err` says why the seed cannot be found.
///
/// The one definition of "new": the check requires `origin: sliced` on these, and the Stop hook
/// gives keys and origin to these and no other story.
pub(crate) fn new_paths(dir: &Path) -> Result<Result<BTreeSet<String>, String>, CheckError> {
    let found = git::run(dir, &["merge-base", "HEAD", "origin/HEAD"])?;
    let base = found.stdout.trim().to_owned();
    if !found.ok || base.is_empty() {
        return Ok(Err(
            "the planning copy has no origin/HEAD to take the seed from".to_owned(),
        ));
    }
    let mut paths = BTreeSet::new();
    let added = git::run_ok(
        dir,
        &[
            "diff",
            "--name-only",
            "-z",
            "--diff-filter=A",
            &base,
            "HEAD",
        ],
    )?;
    paths.extend(
        added
            .split('\0')
            .filter(|p| !p.is_empty())
            .map(str::to_owned),
    );
    let untracked = git::run_ok(dir, &["ls-files", "-z", "--others", "--exclude-standard"])?;
    paths.extend(
        untracked
            .split('\0')
            .filter(|p| !p.is_empty())
            .map(str::to_owned),
    );
    Ok(Ok(paths))
}

/// Paths with uncommitted changes (staged, unstaged or untracked) outside `_bmad/`.
fn uncommitted(dir: &Path) -> Result<Vec<String>, CheckError> {
    let status = git::run_ok(
        dir,
        &["status", "--porcelain", "-z", "--untracked-files=all"],
    )?;
    let mut paths = Vec::new();
    let mut fields = status.split('\0').filter(|f| !f.is_empty());
    while let Some(field) = fields.next() {
        let (xy, path) = field.split_at(field.len().min(2));
        let path = path.trim_start();
        if !path.starts_with("_bmad/") {
            paths.push(path.to_owned());
        }
        // A rename or copy is followed by its source path as a field of its own.
        if xy.starts_with(['R', 'C']) {
            fields.next();
        }
    }
    Ok(paths)
}
