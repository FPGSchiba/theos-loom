//! `Stop`: runs the role's end-of-run check and blocks the end while it fails (R-j).
//!
//! The Stop hook keeps the agent working, so it must not loop forever: blocks are counted in
//! `<git dir>/loom/stop-blocks` of the work tree, and after [`MAX_BLOCKS`] the end is allowed. The
//! counter lives in the clone, so it survives between hook calls but not between runs.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use loom_core::kit::Role;

use super::input::{HookInput, read_brief};
use super::output::block;
use super::{HookEnv, HookOutput};
use crate::check;
use crate::dispatch::git_dir;

/// After this many blocks the hook lets the run end.
const MAX_BLOCKS: u32 = 3;

pub(super) fn run(
    role: Role,
    env: &HookEnv,
    input: &Result<HookInput, String>,
    work: &Path,
) -> HookOutput {
    let counter = match git_dir(work) {
        Ok(dir) => dir.join("loom").join("stop-blocks"),
        Err(e) => {
            tracing::warn!("stop hook cannot count its blocks, letting the run end: {e}");
            return HookOutput::empty();
        }
    };
    let blocks = read_count(&counter);
    if blocks >= MAX_BLOCKS {
        return HookOutput::empty();
    }
    let Some(reason) = failures(role, env, input, work) else {
        return HookOutput::empty();
    };
    if let Err(e) = write_count(&counter, blocks + 1) {
        tracing::warn!("stop hook cannot count its blocks, letting the run end: {e}");
        return HookOutput::empty();
    }
    block(&reason)
}

/// What is wrong with the work, one item per line; `None` when the check passes.
fn failures(
    role: Role,
    env: &HookEnv,
    input: &Result<HookInput, String>,
    work: &Path,
) -> Option<String> {
    let reason = |text: String| Some(text);
    if let Err(e) = input {
        return reason(e.clone());
    }
    let brief = match read_brief(env) {
        Ok(brief) => brief,
        Err(e) => return reason(e),
    };
    if role == Role::Slicer {
        let assigned = check::output_dir(&brief, work)
            .map_err(|e| e.to_string())
            .and_then(|dir| loom_plan::keys::assign(&dir).map_err(|e| e.to_string()));
        if let Err(e) = assigned {
            return reason(format!("cannot give the new stories their keys: {e}"));
        }
    }
    match check::run(role, &brief, work) {
        Ok(report) if report.failures.is_empty() => None,
        Ok(report) => reason(
            report
                .failures
                .into_iter()
                .map(|f| f.what)
                .collect::<Vec<_>>()
                .join("\n"),
        ),
        Err(e) => reason(e.to_string()),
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
