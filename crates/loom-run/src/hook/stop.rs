//! `Stop`: runs the role's end-of-run check and blocks the end while it fails (R-j).
//!
//! The Stop hook keeps the agent working, so it must not loop forever: blocks are counted in
//! `<git dir>/loom/stop-blocks` of the work tree, and after [`MAX_BLOCKS`] the end is allowed. The
//! counter lives in the clone, so it survives between hook calls but not between runs. When the
//! counter cannot be used, the hook falls back to the CLI's own `stop_hook_active` flag: it blocks
//! once, and allows the end when the CLI says it already blocked.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use loom_core::kit::Role;

use super::input::{HookInput, read_brief};
use super::output::block;
use super::{EndCheck, HookEnv, HookOutput};
use crate::check::{self, RepoView};
use crate::dispatch::git_dir;

/// After this many blocks the hook lets the run end.
const MAX_BLOCKS: u32 = 3;

pub(super) fn run(
    role: Role,
    env: &HookEnv,
    input: &Result<HookInput, String>,
    work: &Path,
    end_check: EndCheck<'_>,
) -> HookOutput {
    let active = input.as_ref().is_ok_and(HookInput::stop_hook_active);
    let counter = git_dir(work).map(|dir| dir.join("loom").join("stop-blocks"));
    let blocks = match &counter {
        Ok(path) => read_count(path),
        Err(_) => 0,
    };
    if blocks >= MAX_BLOCKS {
        return HookOutput::empty();
    }
    let Some(reason) = failures(role, env, input, work, end_check) else {
        return HookOutput::empty();
    };
    let saved = counter
        .map_err(|e| e.to_string())
        .and_then(|path| write_count(&path, blocks + 1).map_err(|e| e.to_string()));
    if let Err(e) = saved {
        tracing::warn!("stop hook cannot count its blocks: {e}");
        return if active {
            HookOutput::empty()
        } else {
            block(&format!(
                "{reason}\n(the stop hook cannot count its blocks: {e})"
            ))
        };
    }
    block(&reason)
}

/// What is wrong with the work, one item per line; `None` when the check passes.
fn failures(
    role: Role,
    env: &HookEnv,
    input: &Result<HookInput, String>,
    work: &Path,
    end_check: EndCheck<'_>,
) -> Option<String> {
    if let Err(e) = input {
        return Some(e.clone());
    }
    let brief = match read_brief(env) {
        Ok(brief) => brief,
        Err(e) => return Some(e),
    };
    if role == Role::Slicer {
        // Exactly the slicer's stories get keys, by the one rule the slicer check uses
        // (`check::slicer_stories`): new, in the brief's epic, not dropped. A keyless draft the
        // seed already held, a dropped story and a story outside the epic stay as they are.
        let assigned = check::output_dir(&brief, work)
            .map_err(|e| e.to_string())
            .and_then(|dir| {
                // Never edit a copy the check is about to reject.
                if let Some(why) = check::not_clone_root(&dir).map_err(|e| e.to_string())? {
                    return Err(why);
                }
                let epic = brief
                    .epic
                    .as_deref()
                    .ok_or_else(|| "the slicer brief has no epic".to_owned())?;
                let view = check::CloneView::new(&dir);
                let base = view.base().map_err(|e| e.to_string())?.ok_or_else(|| {
                    format!("cannot tell which stories are new: {}", check::NO_BASE)
                })?;
                let new = view.added_paths(&base).map_err(|e| e.to_string())?;
                let repo = loom_plan::read(&dir).map_err(|e| e.to_string())?;
                // An epic that is not in the repo has no stories; `assign_only` names it.
                let to_key = check::slicer_stories(&repo, epic, &new)
                    .map(|found| found.to_key_paths())
                    .unwrap_or_default();
                loom_plan::keys::assign_only(&dir, Some(epic), &to_key).map_err(|e| e.to_string())
            });
        if let Err(e) = assigned {
            return Some(format!("cannot give the new stories their keys: {e}"));
        }
    }
    match end_check(role, &brief, work) {
        Ok(failures) if failures.is_empty() => None,
        Ok(failures) => Some(failures.join(
            "
",
        )),
        Err(e) => Some(e),
    }
}

/// The blocks so far; a missing or unreadable counter is zero.
fn read_count(path: &PathBuf) -> u32 {
    fs::read_to_string(path)
        .ok()
        .and_then(|text| text.trim().parse().ok())
        .unwrap_or(0)
}

fn write_count(path: &Path, count: u32) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, count.to_string())
}
