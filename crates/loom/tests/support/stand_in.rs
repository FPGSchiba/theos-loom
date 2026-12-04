//! A stand-in for the decider, for tests only. It decides by simple rules and keeps the approvals
//! it has given per run, so a plan is approved only after the run's design.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use loom_core::decider::{
    BoxFuture, Decider, DeciderContext, DeciderError, IntakeVerdict, SlicingPr, SlicingVerdict,
};
use loom_core::kit::{AskDecider, DecidedBy, DeciderReply, Outcome};
use loom_core::run::RunId;
use loom_core::state::ItemRef;
use loom_run::dispatch::answers::latest_builder_check;

/// The answer to every question.
pub const ANSWER: &str = "Decide by the directives and record your assumption in the design.";

/// What was approved, as the stand-in tells documents apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Document {
    Design,
    Plan,
}

/// The test decider.
#[derive(Debug, Default)]
pub struct StandIn {
    approved: Mutex<HashMap<RunId, HashSet<Document>>>,
}

fn reply(outcome: Outcome, answer: &str, reasons: Vec<String>) -> DeciderReply {
    DeciderReply {
        outcome,
        answer: answer.to_owned(),
        reasons,
        decided_by: DecidedBy::StandIn,
    }
}

fn kind_of(ask: &AskDecider) -> Document {
    let is_plan = ask
        .document
        .as_deref()
        .and_then(|d| d.rsplit(['/', '\\']).next())
        .is_some_and(|name| name.to_lowercase().contains("plan"));
    if is_plan {
        Document::Plan
    } else {
        Document::Design
    }
}

impl StandIn {
    fn remember(&self, run: RunId, document: Document) {
        if let Ok(mut approved) = self.approved.lock() {
            approved.entry(run).or_default().insert(document);
        }
    }

    fn has(&self, run: RunId, document: Document) -> bool {
        self.approved.lock().is_ok_and(|approved| {
            approved
                .get(&run)
                .is_some_and(|set| set.contains(&document))
        })
    }

    fn approve_design(&self, ctx: &DeciderContext) -> Result<DeciderReply, DeciderError> {
        let work = ctx
            .work
            .as_deref()
            .ok_or_else(|| DeciderError::Failed("the call has no clone to read".into()))?;
        let check = latest_builder_check(work).map_err(|e| DeciderError::Failed(e.to_string()))?;
        let Some(check) = check else {
            return Ok(reply(
                Outcome::Returned,
                "The design is returned.",
                vec!["no builder check is recorded for this design".into()],
            ));
        };
        if check.to_lowercase().contains("nothing important left") {
            if let Some(run) = ctx.run {
                self.remember(run, Document::Design);
            }
            return Ok(reply(Outcome::Approved, "Approved.", vec![]));
        }
        let mut reasons: Vec<String> = check
            .lines()
            .map(str::trim)
            .filter(|l| l.ends_with('?'))
            .map(str::to_owned)
            .collect();
        if reasons.is_empty() {
            reasons.push(check.trim().to_owned());
        }
        Ok(reply(Outcome::Returned, "The design is returned.", reasons))
    }

    fn approve_plan(&self, ctx: &DeciderContext) -> DeciderReply {
        match ctx.run {
            Some(run) if self.has(run, Document::Design) => {
                self.remember(run, Document::Plan);
                reply(Outcome::Approved, "Approved.", vec![])
            }
            _ => reply(
                Outcome::Returned,
                "The plan is returned.",
                vec!["the design of this run is not approved yet".into()],
            ),
        }
    }
}

impl Decider for StandIn {
    fn answer<'a>(
        &'a self,
        _ask: &'a AskDecider,
        _ctx: &'a DeciderContext,
    ) -> BoxFuture<'a, Result<DeciderReply, DeciderError>> {
        Box::pin(async { Ok(reply(Outcome::Answered, ANSWER, vec![])) })
    }

    fn approve<'a>(
        &'a self,
        ask: &'a AskDecider,
        ctx: &'a DeciderContext,
    ) -> BoxFuture<'a, Result<DeciderReply, DeciderError>> {
        Box::pin(async move {
            match kind_of(ask) {
                Document::Design => self.approve_design(ctx),
                Document::Plan => Ok(self.approve_plan(ctx)),
            }
        })
    }

    fn review_slicing<'a>(
        &'a self,
        pr: &'a SlicingPr,
        _ctx: &'a DeciderContext,
    ) -> BoxFuture<'a, Result<SlicingVerdict, DeciderError>> {
        Box::pin(async move {
            if pr.plan_check_clean {
                Ok(SlicingVerdict::Approved)
            } else {
                Ok(SlicingVerdict::Returned {
                    reasons: vec!["the plan check found problems".into()],
                })
            }
        })
    }

    fn intake_epic<'a>(
        &'a self,
        _epic: &'a ItemRef,
        _ctx: &'a DeciderContext,
    ) -> BoxFuture<'a, Result<IntakeVerdict, DeciderError>> {
        Box::pin(async { Ok(IntakeVerdict::Accepted) })
    }

    fn intake_story<'a>(
        &'a self,
        _story: &'a ItemRef,
        _ctx: &'a DeciderContext,
    ) -> BoxFuture<'a, Result<IntakeVerdict, DeciderError>> {
        Box::pin(async { Ok(IntakeVerdict::Accepted) })
    }
}
