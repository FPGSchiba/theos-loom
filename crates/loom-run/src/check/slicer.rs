//! The slicer's check (R-m): the output is a valid planning tree, every story of the brief's epic
//! has a key, and every story file new against the planning copy says `origin: sliced`.
//!
//! The output directory is the planning copy: a git working copy, seeded with the planning repo
//! and its root at the directory. A story file is new when `git status` there lists it as
//! untracked or added. The brief's `output_dir` is absolute by contract and used as it is; a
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
    if let Some(epic) = epics.iter().find(|e| e.path == epic_path) {
        for story in &epic.stories {
            if story.key().is_none() {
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

    let new_files = new_paths(&out_dir)?;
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

/// Paths git lists as untracked or added in `dir`, with `/` separators.
fn new_paths(dir: &Path) -> Result<BTreeSet<String>, CheckError> {
    let status = git::run_ok(
        dir,
        &["status", "--porcelain", "-z", "--untracked-files=all"],
    )?;
    let mut paths = BTreeSet::new();
    let mut fields = status.split('\0').filter(|f| !f.is_empty());
    while let Some(field) = fields.next() {
        let (xy, path) = field.split_at(field.len().min(2));
        let path = path.trim_start();
        if xy == "??" || xy.starts_with('A') {
            paths.insert(path.to_owned());
        }
        // A rename or copy is followed by its source path as a field of its own.
        if xy.starts_with(['R', 'C']) {
            fields.next();
        }
    }
    Ok(paths)
}
