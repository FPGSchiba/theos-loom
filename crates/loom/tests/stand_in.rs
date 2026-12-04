//! The test stand-in decider: constant answers, approvals in order, slicing and intake verdicts.

mod support;

use std::path::Path;
use std::process::Command;

use loom_core::decider::{
    Decider, DeciderContext, DeciderError, IntakeVerdict, SlicingPr, SlicingVerdict,
};
use loom_core::kit::{
    AskDecider, AskKind, BRIEF_FORMAT, Brief, DECIDER_TOOL, DecidedBy, Outcome, PLAN_ROOT, Role,
};
use loom_core::run::RunId;
use loom_core::state::{ItemKind, ItemRef};
use loom_run::dispatch::Template;
use loom_run::dispatch::answers::{AnswerEntry, record};
use support::stand_in::{ANSWER, StandIn};

fn item() -> ItemRef {
    ItemRef {
        project: "p".into(),
        kind: ItemKind::Story,
        key: "S-1".into(),
        component: "c".into(),
        epic: Some("E-1".into()),
    }
}

fn brief(run: RunId, design: &str, plan: &str) -> Brief {
    Brief {
        format: BRIEF_FORMAT,
        role: Role::Refiner,
        run_id: run,
        story_runs: vec![run],
        plan_root: PLAN_ROOT.into(),
        story: None,
        design_path: Some(design.into()),
        plan_path: Some(plan.into()),
        output_dir: None,
        epic: None,
        decider_tool: DECIDER_TOOL.into(),
    }
}

fn ctx(run: RunId, work: Option<&Path>) -> DeciderContext {
    ctx_with(run, work, brief(run, "docs/design.md", "docs/plan.md"))
}

fn ctx_with(run: RunId, work: Option<&Path>, brief: Brief) -> DeciderContext {
    DeciderContext {
        brief: Some(brief),
        project: "p".into(),
        item: item(),
        run: Some(run),
        work: work.map(Path::to_path_buf),
    }
}

fn ask(kind: AskKind, document: Option<&str>) -> AskDecider {
    AskDecider {
        kind,
        question: "q".into(),
        context: "c".into(),
        options: vec![],
        recommendation: None,
        reason: None,
        document: document.map(str::to_owned),
    }
}

fn clone_with_check(answer: Option<&str>) -> Result<tempfile::TempDir, Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    let status = Command::new("git")
        .current_dir(dir.path())
        .args(["init", "-q"])
        .status()?;
    assert!(status.success());
    if let Some(answer) = answer {
        let entry = AnswerEntry::now(Role::Refiner, Template::BuilderCheck, answer.into())?;
        record(dir.path(), &entry)?;
    }
    Ok(dir)
}

// AC: TU-05.3
#[tokio::test]
async fn answers_every_question_with_the_constant() {
    let reply = StandIn::default()
        .answer(&ask(AskKind::Question, None), &ctx(RunId::new(), None))
        .await
        .expect("reply");
    assert_eq!(
        reply.answer,
        "Decide by the directives and record your assumption in the design."
    );
    assert_eq!(reply.answer, ANSWER);
    assert_eq!(reply.outcome, Outcome::Answered);
    assert_eq!(reply.decided_by, DecidedBy::StandIn);
}

// AC: TU-05.1
#[tokio::test]
async fn approves_a_design_when_nothing_important_is_left() {
    let work = clone_with_check(Some("Fine. Nothing Important Left.")).expect("clone");
    let reply = StandIn::default()
        .approve(
            &ask(AskKind::Approval, Some("docs/design.md")),
            &ctx(RunId::new(), Some(work.path())),
        )
        .await
        .expect("reply");
    assert_eq!(reply.outcome, Outcome::Approved);
    assert_eq!(reply.decided_by, DecidedBy::StandIn);
}

// AC: TU-05.1
#[tokio::test]
async fn returns_a_design_with_the_builders_questions() {
    let work = clone_with_check(Some("Gaps:\nWhat about errors?\nWho owns the cache?\nok"))
        .expect("clone");
    let reply = StandIn::default()
        .approve(
            &ask(AskKind::Approval, Some("docs/design.md")),
            &ctx(RunId::new(), Some(work.path())),
        )
        .await
        .expect("reply");
    assert_eq!(reply.outcome, Outcome::Returned);
    assert_eq!(reply.reasons, ["What about errors?", "Who owns the cache?"]);
}

// AC: TU-05.1
#[tokio::test]
async fn returns_a_design_without_a_builder_check() {
    let work = clone_with_check(None).expect("clone");
    let reply = StandIn::default()
        .approve(
            &ask(AskKind::Approval, Some("docs/design.md")),
            &ctx(RunId::new(), Some(work.path())),
        )
        .await
        .expect("reply");
    assert_eq!(reply.outcome, Outcome::Returned);
    assert_eq!(reply.reasons.len(), 1);
    assert!(reply.reasons[0].contains("builder check"));
}

// AC: TU-05.1
#[tokio::test]
async fn design_approval_without_a_clone_fails() {
    let err = StandIn::default()
        .approve(
            &ask(AskKind::Approval, Some("docs/design.md")),
            &ctx(RunId::new(), None),
        )
        .await
        .expect_err("no work");
    assert!(matches!(err, DeciderError::Failed(_)));
}

// AC: TU-05.1
#[tokio::test]
async fn approves_a_plan_only_after_the_runs_design() {
    let work = clone_with_check(Some("nothing important left")).expect("clone");
    let decider = StandIn::default();
    let run = RunId::new();
    let plan = ask(AskKind::Approval, Some("docs/plan.md"));
    let design = ask(AskKind::Approval, Some("docs/design.md"));
    let context = ctx(run, Some(work.path()));

    let early = decider.approve(&plan, &context).await.expect("reply");
    assert_eq!(early.outcome, Outcome::Returned);
    assert_eq!(early.reasons.len(), 1);

    // another run's design approval does not count
    let other = ctx(RunId::new(), Some(work.path()));
    decider.approve(&design, &other).await.expect("reply");
    let still = decider.approve(&plan, &context).await.expect("reply");
    assert_eq!(still.outcome, Outcome::Returned);

    decider.approve(&design, &context).await.expect("reply");
    let after = decider.approve(&plan, &context).await.expect("reply");
    assert_eq!(after.outcome, Outcome::Approved);
}

// AC: TU-05.1
#[tokio::test]
async fn a_design_named_like_a_planner_is_still_the_design() {
    let work = clone_with_check(Some("nothing important left")).expect("clone");
    let run = RunId::new();
    let context = ctx_with(
        run,
        Some(work.path()),
        brief(
            run,
            "docs/specs/stories/APP-4-meal-planner.md",
            "docs/plans/APP-4-meal-planner.md",
        ),
    );
    let design = ask(
        AskKind::Approval,
        Some("docs/specs/stories/APP-4-meal-planner.md"),
    );
    let plan = ask(AskKind::Approval, Some("docs/plans/APP-4-meal-planner.md"));
    let decider = StandIn::default();
    let reply = decider.approve(&design, &context).await.expect("reply");
    assert_eq!(reply.outcome, Outcome::Approved);
    let reply = decider.approve(&plan, &context).await.expect("reply");
    assert_eq!(reply.outcome, Outcome::Approved);
}

// AC: TU-05.1
#[tokio::test]
async fn an_unknown_document_is_returned() {
    let work = clone_with_check(Some("nothing important left")).expect("clone");
    let reply = StandIn::default()
        .approve(
            &ask(AskKind::Approval, Some("docs/other.md")),
            &ctx(RunId::new(), Some(work.path())),
        )
        .await
        .expect("reply");
    assert_eq!(reply.outcome, Outcome::Returned);
    assert!(reply.reasons[0].contains("docs/other.md"));
}

// AC: TU-05.1
#[tokio::test]
async fn slicing_follows_the_plan_check() {
    let decider = StandIn::default();
    let mut pr = SlicingPr {
        repo: "o/r".into(),
        number: 3,
        epic: item(),
        plan_check_clean: true,
    };
    let context = ctx(RunId::new(), None);
    assert_eq!(
        decider.review_slicing(&pr, &context).await.expect("v"),
        SlicingVerdict::Approved
    );
    pr.plan_check_clean = false;
    assert!(matches!(
        decider.review_slicing(&pr, &context).await.expect("v"),
        SlicingVerdict::Returned { reasons } if !reasons.is_empty()
    ));
}

// AC: TU-05.1
#[tokio::test]
async fn both_intakes_accept() {
    let decider = StandIn::default();
    let context = ctx(RunId::new(), None);
    assert_eq!(
        decider.intake_epic(&item(), &context).await.expect("v"),
        IntakeVerdict::Accepted
    );
    assert_eq!(
        decider.intake_story(&item(), &context).await.expect("v"),
        IntakeVerdict::Accepted
    );
}

/// Decision 0043: no stand-in in production. The library of `loom` has no item named like one.
#[test]
fn the_loom_library_has_no_stand_in() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut stack = vec![root];
    let mut files = 0;
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).expect("read_dir") {
            let path = entry.expect("entry").path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                files += 1;
                let text = std::fs::read_to_string(&path).expect("read");
                assert!(
                    !text.contains("StandIn") && !text.contains("stand_in"),
                    "{} names a stand-in",
                    path.display()
                );
            }
        }
    }
    assert!(files > 0);
}
