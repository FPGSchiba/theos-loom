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
//! it was added since the base ([`RepoView::added_paths`]: committed or not; the base is the seed,
//! `git merge-base HEAD origin/HEAD` in the clone, the manifest's base on Loom's side). When the
//! view has no base the check fails: it never passes silently. The slicer commits its stories, so
//! uncommitted changes ([`RepoView::dirty_paths`]) are a failure too, except under `_bmad/`, where
//! `loom kit provision` put the kit's scripts. The brief's `output_dir` is absolute by contract and
//! used as it is by the container's view; a relative one is taken inside `work` like any brief
//! path.
//!
//! Of what `loom plan check` finds only errors that the seed did not have count: the slicer may
//! write nothing outside its epic's stories, so it could never mend an older one.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use loom_core::kit::Brief;
use loom_plan::{Epic, Finding, Initiative, PlanningRepo, Severity, Story};

use super::{CheckError, Failure, RepoView, Report, safe_path};

/// The brief's output directory: absolute as it is, relative inside `work`.
///
/// # Errors
/// [`CheckError::MissingField`] when the brief has none; [`CheckError::OutsideWork`] when a
/// relative one escapes `work`.
pub fn output_dir(brief: &Brief, work: &Path) -> Result<PathBuf, CheckError> {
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

pub(super) fn check(brief: &Brief, view: &dyn RepoView) -> Result<Report, CheckError> {
    let epic_path = brief
        .epic
        .as_deref()
        .ok_or(CheckError::MissingField { field: "epic" })?;

    let tree = match view.plan_tree()? {
        Ok(tree) => tree,
        Err(why) => {
            let mut report = Report::default();
            report.failures.push(Failure::new(why));
            return Ok(report);
        }
    };
    let repo = loom_plan::read(tree.path())?;
    let mut report = Report::default();
    let base = view.base()?;
    for finding in errors_of(&repo, view, base.as_deref())? {
        report.failures.push(Failure::new(format!(
            "{} in {}: {}",
            finding.rule, finding.path, finding.message
        )));
    }

    let dirty: Vec<String> = view
        .dirty_paths()?
        .into_iter()
        .filter(|path| !path.starts_with("_bmad/"))
        .collect();
    if !dirty.is_empty() {
        report.failures.push(Failure::new(format!(
            "uncommitted changes in the output folder: commit them ({})",
            dirty.join(", ")
        )));
    }
    let Some(base) = base else {
        report.failures.push(Failure::new(format!(
            "cannot tell which stories are new: {NO_BASE}"
        )));
        return Ok(report);
    };
    let new_files = view.added_paths(&base)?;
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

/// The errors `loom plan check` finds in `repo` that the seed at `base` did not have; all of them when
/// the view has no base. The seed is read only when there is an error at all.
fn errors_of(
    repo: &PlanningRepo,
    view: &dyn RepoView,
    base: Option<&str>,
) -> Result<Vec<Finding>, CheckError> {
    let mut errors = loom_plan::check(repo);
    errors.retain(|f| f.severity == Severity::Error);
    match base {
        Some(base) if !errors.is_empty() => {
            let seed = loom_plan::read(view.base_tree(base)?.path())?;
            Ok(loom_plan::new_errors(&seed, repo))
        }
        _ => Ok(errors),
    }
}

/// Why a view without a base cannot tell which stories are new.
pub(crate) const NO_BASE: &str = "the planning copy has no origin/HEAD to take the seed from";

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
