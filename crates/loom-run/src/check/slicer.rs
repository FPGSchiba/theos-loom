//! The slicer's check (R-m): the output is a valid planning tree, and the slicer's stories carry a
//! key and `origin: sliced`.
//!
//! "The slicer's stories" has one definition, [`slicer_stories`]: a story file new against the
//! planning copy, inside the brief's epic, and not dropped. Those are the stories the Stop hook
//! gives keys to and the check requires a key and `origin: sliced` on. A new dropped story of the
//! epic needs neither; a new story outside the epic is a failure of its own (the slicer writes
//! only into its epic). An older keyless draft is `loom plan check`'s business.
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
use loom_plan::{Epic, Initiative, PlanningRepo, Severity, Story};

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

    let dirty = uncommitted(&out_dir)?;
    if !dirty.is_empty() {
        report.failures.push(Failure::new(format!(
            "uncommitted changes in the output folder: commit them ({})",
            dirty.join(", ")
        )));
    }
    let new_files = match new_paths(&out_dir)? {
        Ok(paths) => paths,
        Err(why) => {
            report.failures.push(Failure::new(format!(
                "cannot tell which stories are new: {why}"
            )));
            return Ok(report);
        }
    };
    let Some(found) = slicer_stories(&repo, epic_path, &new_files) else {
        report
            .failures
            .push(Failure::new(format!("epic not found: {epic_path}")));
        return Ok(report);
    };
    for story in &found.to_key {
        if story.key().is_none() {
            report
                .failures
                .push(Failure::new(format!("story has no key: {}", story.path())));
        }
        if story
            .file
            .as_ref()
            .is_some_and(|f| f.front.origin.is_none())
        {
            report.failures.push(Failure::new(format!(
                "new story lacks `origin: sliced`: {}",
                story.path()
            )));
        }
    }
    for path in &found.outside_epic {
        report.failures.push(Failure::new(format!(
            "new story outside the brief's epic: {path} (the slicer writes only into {epic_path})"
        )));
    }
    Ok(report)
}

/// The new story files of a planning copy, sorted by the one rule of the slicer.
pub(crate) struct SlicerStories<'a> {
    /// The slicer's stories: new, inside the brief's epic, not dropped. They owe a key and
    /// `origin: sliced`; the Stop hook gives them both.
    pub(crate) to_key: Vec<&'a Story>,
    /// Repo-relative paths of new story files outside the brief's epic (another epic, an
    /// initiative or the backlog), whatever their status. The slicer must not write them.
    pub(crate) outside_epic: Vec<String>,
}

impl SlicerStories<'_> {
    /// The paths of [`Self::to_key`], with `/` separators, as `loom_plan::keys::assign_only` takes them.
    pub(crate) fn to_key_paths(&self) -> BTreeSet<String> {
        self.to_key
            .iter()
            .filter_map(|s| s.file.as_ref().map(|f| f.path.clone()))
            .collect()
    }
}

/// Sorts the story files in `new` (from [`new_paths`]) once, for the hook and the check alike. A new
/// dropped story of the epic is neither to key nor outside. `None` when the epic at `epic_path` is
/// not in the repo.
pub(crate) fn slicer_stories<'a>(
    repo: &'a PlanningRepo,
    epic_path: &str,
    new: &BTreeSet<String>,
) -> Option<SlicerStories<'a>> {
    let mut epics = Vec::new();
    for component in &repo.components {
        if let Some(initiative) = &component.initiative {
            collect_epics(initiative, &mut epics);
        }
    }
    let epic = epics.into_iter().find(|e| e.path == epic_path)?;
    let in_epic: BTreeSet<&str> = epic
        .stories
        .iter()
        .filter_map(|s| s.file.as_ref().map(|f| f.path.as_str()))
        .collect();
    let mut stories = Vec::new();
    for component in &repo.components {
        stories.extend(&component.backlog);
        if let Some(initiative) = &component.initiative {
            collect_stories(initiative, &mut stories);
        }
    }
    let mut found = SlicerStories {
        to_key: Vec::new(),
        outside_epic: Vec::new(),
    };
    for story in stories {
        let Some(file) = &story.file else { continue };
        if !new.contains(&file.path) {
            continue;
        }
        if !in_epic.contains(file.path.as_str()) {
            found.outside_epic.push(file.path.clone());
        } else if !story.is_dropped() {
            found.to_key.push(story);
        }
    }
    Some(found)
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

/// Story files new since the seed, with `/` separators: added between `merge-base HEAD
/// origin/HEAD` and HEAD, or untracked. The inner `Err` says why the seed cannot be found.
///
/// The one definition of "new"; [`slicer_stories`] sorts these into the slicer's stories and the
/// ones outside its epic, for the check and the Stop hook alike.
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
