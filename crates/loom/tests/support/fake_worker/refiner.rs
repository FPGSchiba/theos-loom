//! The refiner: asks a question, writes the design with its two sections, has the design
//! checked and approved, writes the plan with every criterion verbatim and has it approved,
//! committing each document before it asks for its approval.

use std::path::Path;

use loom_core::kit::{AskDecider, AskKind, DECISIONS_HEADING, Role, WHAT_EXISTS_HEADING};
use loom_run::dispatch::Template;
use loom_run::dispatch::answers::{AnswerEntry, record};
use serde_json::json;

use crate::mcp::Decider;
use crate::{Ctx, git, stream};

/// What the builder check says by default: the stand-in approves a design on these words.
const NOTHING_LEFT: &str = "Nothing important left.";

fn ask(kind: AskKind, question: &str, document: Option<&str>) -> AskDecider {
    AskDecider {
        kind,
        question: question.to_owned(),
        context: "The fake refiner asks.".to_owned(),
        options: Vec::new(),
        recommendation: None,
        reason: None,
        document: document.map(str::to_owned),
    }
}

/// Writes `text` to `rel` in the clone, making its folders.
fn write(work: &Path, rel: &str, text: &str) -> Result<(), String> {
    let path = work.join(rel);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))
}

/// Runs `future` to its end.
fn block_on(future: impl Future<Output = Result<(), String>>) -> Result<(), String> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?
        .block_on(future)
}

/// The refiner's run.
pub fn run(ctx: &mut Ctx) -> Result<(), String> {
    block_on(refine(ctx))
}

/// Asks the decider `question`, as a worker of any role may.
pub fn one_question(ctx: &Ctx, question: &str) -> Result<(), String> {
    block_on(async {
        let decider = Decider::connect(&ctx.args).await?;
        decider.ask(&ask(AskKind::Question, question, None)).await?;
        decider.close().await
    })
}

async fn refine(ctx: &mut Ctx) -> Result<(), String> {
    let work = std::env::current_dir().map_err(|e| e.to_string())?;
    let story = ctx.brief.story.clone().ok_or("the brief has no story")?;
    let design = ctx.brief.design_path.clone().ok_or("no design_path")?;
    let plan = ctx.brief.plan_path.clone().ok_or("no plan_path")?;
    let decider = Decider::connect(&ctx.args).await?;

    let mut decisions = String::new();
    if ctx.script.does("question") {
        let q = "Which of the two ways does the story take?";
        let reply = decider.ask(&ask(AskKind::Question, q, None)).await?;
        stream::tool(
            "mcp__loom__ask_decider",
            &json!({"question": q}),
            &reply.answer,
        )?;
        decisions = format!("- {q} {} The design follows it.\n", reply.answer);
        ctx.report.step("question");
    }
    if decisions.is_empty() {
        "- No question came up.\n".clone_into(&mut decisions);
    }
    write(
        &work,
        &design,
        &format!(
            "# Design of {}\n\n{WHAT_EXISTS_HEADING}\n\nThe sandbox crate and what its directives name.\n\n\
             {DECISIONS_HEADING}\n\n{decisions}",
            story.key
        ),
    )?;
    stream::say("the design is written")?;
    if ctx.script.does("builder_check") {
        let answer = ctx.script.builder_check.as_deref().unwrap_or(NOTHING_LEFT);
        let entry = AnswerEntry::now(Role::Refiner, Template::BuilderCheck, answer.to_owned())
            .map_err(|e| e.to_string())?;
        record(&work, &entry).map_err(|e| e.to_string())?;
        ctx.report.step("builder_check");
    }
    if ctx.script.does("commit") {
        git::commit(&work, &[&design], "docs: the design")?;
        ctx.report.step("commit_design");
    }
    if ctx.script.does("design_approval") {
        let reply = decider
            .ask(&ask(
                AskKind::Approval,
                "Approve the design.",
                Some(&design),
            ))
            .await?;
        stream::tool(
            "mcp__loom__ask_decider",
            &json!({"document": design}),
            &reply.answer,
        )?;
        ctx.report.set("design_outcome", json!(reply.outcome));
        ctx.report.step("design_approval");
    }

    let criteria: Vec<String> = story
        .criteria
        .iter()
        .map(|c| {
            format!(
                "- {} {}
",
                c.id, c.text
            )
        })
        .collect();
    let text = format!(
        "# Plan of {}

{}",
        story.key,
        criteria.join("")
    );
    write(&work, &plan, &text)?;
    stream::say("the plan is written")?;
    if ctx.script.does("commit") {
        git::commit(&work, &[&plan], "docs: the plan")?;
        ctx.report.step("commit_plan");
    }
    if ctx.script.does("plan_approval") {
        let reply = decider
            .ask(&ask(AskKind::Approval, "Approve the plan.", Some(&plan)))
            .await?;
        stream::tool(
            "mcp__loom__ask_decider",
            &json!({"document": plan}),
            &reply.answer,
        )?;
        ctx.report.set("plan_outcome", json!(reply.outcome));
        ctx.report.step("plan_approval");
    }
    decider.close().await
}
