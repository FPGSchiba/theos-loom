//! A stand-in for the decider, for tests only. It decides by simple rules and keeps the approvals
//! it has given per run, so a plan is approved only after the run's design.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use loom_core::decider::{
    ApprovalCall, BoxFuture, Decider, DeciderContext, DeciderError, IntakeVerdict, SlicingPr,
    SlicingVerdict,
};
use loom_core::kit::{AskDecider, DecidedBy, DeciderReply, Outcome};
use loom_core::run::RunId;
use loom_core::state::ItemRef;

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

fn slashed(path: &str) -> String {
    path.replace('\\', "/")
}

/// Tells a design from a plan by the run's brief; `None` when the brief names neither.
fn kind_of(ask: &AskDecider, ctx: &DeciderContext) -> Option<Document> {
    let document = slashed(ask.document.as_deref()?);
    let brief = ctx.brief.as_ref()?;
    let is = |path: &Option<String>| path.as_deref().map(slashed).as_deref() == Some(&document);
    if is(&brief.design_path) {
        Some(Document::Design)
    } else if is(&brief.plan_path) {
        Some(Document::Plan)
    } else {
        None
    }
}

impl StandIn {
    fn remember(&self, run: RunId, document: Document) -> Result<(), DeciderError> {
        self.approved
            .lock()
            .map_err(|_| DeciderError::Failed("the stand-in's approvals are poisoned".into()))?
            .entry(run)
            .or_default()
            .insert(document);
        Ok(())
    }

    fn has(&self, run: RunId, document: Document) -> Result<bool, DeciderError> {
        let approved = self
            .approved
            .lock()
            .map_err(|_| DeciderError::Failed("the stand-in's approvals are poisoned".into()))?;
        Ok(approved
            .get(&run)
            .is_some_and(|set| set.contains(&document)))
    }

    fn approve_design(
        &self,
        ctx: &DeciderContext,
        call: &ApprovalCall<'_>,
    ) -> Result<DeciderReply, DeciderError> {
        // The builder-check answer is the call's: the stand-in never reads a clone.
        let Some(check) = call.builder_check else {
            return Ok(reply(
                Outcome::Returned,
                "The design is returned.",
                vec!["no builder check is recorded for this design".into()],
            ));
        };
        if check.to_lowercase().contains("nothing important left") {
            if let Some(run) = ctx.run {
                self.remember(run, Document::Design)?;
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

    fn approve_plan(&self, ctx: &DeciderContext) -> Result<DeciderReply, DeciderError> {
        match ctx.run {
            Some(run) if self.has(run, Document::Design)? => {
                self.remember(run, Document::Plan)?;
                Ok(reply(Outcome::Approved, "Approved.", vec![]))
            }
            _ => Ok(reply(
                Outcome::Returned,
                "The plan is returned.",
                vec!["the design of this run is not approved yet".into()],
            )),
        }
    }
}

impl Decider for StandIn {
    fn available(&self) -> BoxFuture<'_, Result<(), DeciderError>> {
        Box::pin(async { Ok(()) })
    }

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
        call: &'a ApprovalCall<'a>,
    ) -> BoxFuture<'a, Result<DeciderReply, DeciderError>> {
        Box::pin(async move {
            match kind_of(ask, ctx) {
                Some(Document::Design) => self.approve_design(ctx, call),
                Some(Document::Plan) => self.approve_plan(ctx),
                None => Ok(reply(
                    Outcome::Returned,
                    "The document is returned.",
                    vec![format!(
                        "the document {} is neither the design nor the plan of the run's brief",
                        ask.document.as_deref().unwrap_or("(none)")
                    )],
                )),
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
