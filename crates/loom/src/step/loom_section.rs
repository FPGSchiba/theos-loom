//! The "Loom" section of a pull request body (R-n): facts from Loom's own records for the
//! reviewer and for Jann: the story and its runs, the kit, the subagent dispatches the
//! implementer made (P04 R-u) and the decisions made on the way.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use loom_core::kit::{Outcome, Role};
use loom_core::state::ItemRef;
use loom_store::runs::RunRow;

use super::pr_body::one_line;
use super::{StepDeps, StepError};
use crate::driver::RunPlan;

/// The most decisions the section lists, and the most characters of each question and answer: the
/// section must fit GitHub's limit on a body with the worker's own text; the run records have all.
const MAX_DECISIONS: usize = 40;
const MAX_TEXT: usize = 300;

/// The section for the implementer run `row` of `item`.
pub(super) async fn build(
    deps: &StepDeps,
    item: &ItemRef,
    row: &RunRow,
    plan: &RunPlan,
) -> Result<String, StepError> {
    let runs = deps.stores.runs.runs_of(&item.project, &item.key).await?;
    let mut out = format!("## Loom\n\n- Story: `{}`\n", item.key);
    out.push_str("- Runs:\n");
    for run in &runs {
        let end = run.stop_cause.as_ref().map_or_else(
            || "not ended".to_owned(),
            |cause| format!("{cause:?}").to_lowercase(),
        );
        let _ = writeln!(
            out,
            "  - `{}` ({}, attempt {}): {end}",
            run.id, run.role, run.attempt
        );
    }
    let _ = writeln!(out, "- Kit: `{}` ({})", row.kit_ref, row.kit_version);
    let _ = writeln!(
        out,
        "- Subagent dispatches (reported by the worker, not checked by Loom): {}",
        dispatches(deps, row, plan).await?
    );
    out.push_str("- Decisions made during the story:\n");
    let mut decisions = 0;
    for run in &runs {
        for call in deps.stores.runs.calls(run.id).await? {
            let Some(reply) = call.reply.filter(|r| r.outcome == Outcome::Answered) else {
                continue;
            };
            decisions += 1;
            if decisions > MAX_DECISIONS {
                continue;
            }
            let _ = writeln!(
                out,
                "  - {} -> {}",
                one_line(&call.ask.question, MAX_TEXT),
                one_line(&reply.answer, MAX_TEXT)
            );
        }
    }
    if decisions == 0 {
        out.push_str("  - none\n");
    } else if decisions > MAX_DECISIONS {
        let _ = writeln!(out, "  - and {} more", decisions - MAX_DECISIONS);
    }
    Ok(out)
}

/// What the implementer dispatched, counted by template, from the capture's copy of the dispatch
/// log (the worker's claim: the hook's log, copied out of its clone); a capture that is gone, or a
/// log that is not usable, has none.
async fn dispatches(deps: &StepDeps, row: &RunRow, plan: &RunPlan) -> Result<String, StepError> {
    let captured = deps.driver.captured(row, plan).await?;
    let Some(Ok(entries)) = captured.map(|c| c.dispatches()) else {
        return Ok("not available".to_owned());
    };
    let mut counts: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    for entry in entries.iter().filter(|e| e.role == Role::Implementer) {
        let name = serde_json::to_value(entry.template)
            .ok()
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_else(|| format!("{:?}", entry.template));
        let slot = counts.entry(name).or_default();
        if entry.allowed {
            slot.0 += 1;
        } else {
            slot.1 += 1;
        }
    }
    if counts.is_empty() {
        return Ok("none".to_owned());
    }
    Ok(counts
        .into_iter()
        .map(|(name, (allowed, denied))| format!("{name} {allowed} allowed, {denied} denied"))
        .collect::<Vec<_>>()
        .join("; "))
}
