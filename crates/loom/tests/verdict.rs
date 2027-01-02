//! The verdict of a run: P04's role checks, R4 and R8 of P06, the PR trailers and the approvals of
//! the run's decider calls (spec R-l, R-m, R-v). Temporary git repos, the git CLI.

use std::fs;
use std::path::Path;
use std::process::Command;

use loom::digest::sha256_hex;
use loom::verdict::{
    Approval, Check, Evidence, GhCli, PrFacts, PrView, Report, RulesRepo, verdict, verdict_on,
};
use loom_core::decider::BoxFuture;
use loom_core::kit::{
    AskDecider, AskKind, BRIEF_FORMAT, Brief, BriefCriterion, BriefStory, DECIDER_TOOL, DecidedBy,
    DeciderReply, Outcome, PLAN_ROOT, Role,
};
use loom_core::run::RunId;
use loom_run::check::{CheckError, CloneView};
use loom_run::decider_log::{self, LogEntry};
use loom_run::dispatch::{self, Entry, Template};
use loom_store::runs::DeciderCall;
use time::OffsetDateTime;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn git(dir: &Path, args: &[&str]) -> Result<String, Box<dyn std::error::Error>> {
    let out = Command::new("git").arg("-C").arg(dir).args(args).output()?;
    if !out.status.success() {
        return Err(format!("git {args:?}: {}", String::from_utf8_lossy(&out.stderr)).into());
    }
    Ok(String::from_utf8(out.stdout)?.trim().to_owned())
}

fn write(dir: &Path, rel: &str, text: &str) -> TestResult {
    let path = dir.join(rel);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, text)?;
    Ok(())
}

fn commit(dir: &Path, message: &str) -> Result<String, Box<dyn std::error::Error>> {
    git(dir, &["add", "-A"])?;
    git(dir, &["commit", "-q", "-m", message])?;
    git(dir, &["rev-parse", "HEAD"])
}

fn init(dir: &Path) -> TestResult {
    git(dir, &["init", "-q", "-b", "main"])?;
    git(dir, &["config", "user.email", "t@example.com"])?;
    git(dir, &["config", "user.name", "T"])?;
    git(dir, &["config", "commit.gpgsign", "false"])?;
    git(dir, &["config", "core.autocrlf", "false"])?;
    Ok(())
}

const FIRST: &str = "Given a cart, when an item is added, then the total grows";
const SECOND: &str = "Given an empty cart,\nwhen it is checked out,\nthen it is refused";

fn brief(role: Role, runs: &[RunId]) -> Brief {
    Brief {
        format: BRIEF_FORMAT,
        role,
        run_id: runs.first().copied().unwrap_or_else(RunId::new),
        story_runs: runs.to_vec(),
        plan_root: PLAN_ROOT.into(),
        story: Some(BriefStory {
            key: "ED-12".into(),
            title: "Cart".into(),
            file: "stories/ED-12.md".into(),
            criteria: vec![
                BriefCriterion {
                    id: "ED-12.1".into(),
                    text: FIRST.into(),
                },
                BriefCriterion {
                    id: "ED-12.2".into(),
                    text: SECOND.into(),
                },
            ],
        }),
        design_path: Some("design.md".into()),
        plan_path: Some("plan.md".into()),
        output_dir: None,
        epic: None,
        decider_tool: DECIDER_TOOL.into(),
    }
}

/// The pull request the fake `gh` finds.
struct FakePr(Option<PrFacts>);

impl PrView for FakePr {
    fn pr<'a>(&'a self, _work: &'a Path) -> BoxFuture<'a, Result<Option<PrFacts>, CheckError>> {
        Box::pin(async move { Ok(self.0.clone()) })
    }
}

fn pr_facts(title: &str, body: &str, head: &str) -> PrFacts {
    PrFacts {
        number: 7,
        state: "OPEN".into(),
        title: title.into(),
        body: body.into(),
        head_ref_name: "phase/x".into(),
        head: head.into(),
        base: "main".into(),
    }
}

fn no_evidence() -> Evidence {
    Evidence {
        answered: 0,
        approvals: Vec::new(),
    }
}

fn failing(report: &Report) -> String {
    report
        .failures
        .iter()
        .map(|f| f.what.as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

// --- refiner ---

const DESIGN: &str = "# Design\n\n## What exists\n\nThe crate x.\n\n\
                      ## Decisions during refinement\n\n- chose a\n";

fn plan_text() -> String {
    format!(
        "# Plan\n- ED-12.1 {FIRST}\n- ED-12.2 {}\n",
        SECOND.replace('\n', "\n    ")
    )
}

/// A repo with a committed design and plan; the sha of the commit.
fn refined() -> Result<(tempfile::TempDir, String), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    init(dir.path())?;
    write(dir.path(), "design.md", DESIGN)?;
    write(dir.path(), "plan.md", &plan_text())?;
    let head = commit(dir.path(), "docs: design and plan")?;
    Ok((dir, head))
}

fn approval(document: &str, sha256: &str) -> Approval {
    Approval {
        document: document.into(),
        sha256: sha256.into(),
    }
}

/// The approval of `document` as it is in the work tree now: what a decider that was handed
/// these bytes approved.
fn approved(dir: &Path, document: &str) -> Result<Approval, Box<dyn std::error::Error>> {
    Ok(approval(
        document,
        &sha256_hex(&fs::read(dir.join(document))?),
    ))
}

async fn refine(dir: &Path, evidence: &Evidence) -> Result<Report, CheckError> {
    let brief = brief(Role::Refiner, &[]);
    verdict(Role::Refiner, &brief, dir, evidence, &FakePr(None)).await
}

// AC: TU-05.3
#[tokio::test]
async fn a_refiner_passes_with_the_design_and_the_plan_approved() -> TestResult {
    let (dir, _) = refined()?;
    let evidence = Evidence {
        answered: 1,
        approvals: vec![
            approved(dir.path(), "design.md")?,
            approved(dir.path(), "plan.md")?,
        ],
    };
    let report = refine(dir.path(), &evidence).await?;
    assert!(report.passed(), "{}", failing(&report));
    Ok(())
}

#[tokio::test]
async fn a_refiner_without_an_approval_fails_naming_the_document() -> TestResult {
    let (dir, _) = refined()?;
    let evidence = Evidence {
        answered: 0,
        approvals: vec![approved(dir.path(), "design.md")?],
    };
    let report = refine(dir.path(), &evidence).await?;
    assert!(!report.passed());
    let text = failing(&report);
    assert!(
        text.contains("plan.md") && text.contains("not approved"),
        "{text}"
    );
    assert!(!text.contains("design.md"), "{text}");
    assert!(report.failures.iter().all(|f| f.check == Check::Approvals));
    Ok(())
}

// AC: TU-05.3
#[tokio::test]
async fn an_approval_before_a_later_change_of_the_document_does_not_hold() -> TestResult {
    let (dir, _) = refined()?;
    let evidence = Evidence {
        answered: 0,
        approvals: vec![
            approved(dir.path(), "design.md")?,
            approved(dir.path(), "plan.md")?,
        ],
    };
    write(dir.path(), "plan.md", &format!("{}\nMore.\n", plan_text()))?;
    commit(dir.path(), "docs: change the plan after the approval")?;
    let report = refine(dir.path(), &evidence).await?;
    let text = failing(&report);
    assert!(
        text.contains("plan.md") && text.contains("changed after"),
        "{text}"
    );
    assert!(!text.contains("design.md"), "{text}");
    Ok(())
}

#[tokio::test]
async fn an_approved_document_that_is_not_committed_does_not_hold() -> TestResult {
    let (dir, _) = refined()?;
    let evidence = Evidence {
        answered: 0,
        approvals: vec![
            approved(dir.path(), "design.md")?,
            approved(dir.path(), "plan.md")?,
        ],
    };
    git(dir.path(), &["rm", "-q", "plan.md"])?;
    commit(dir.path(), "docs: drop the plan")?;
    let text = failing(&refine(dir.path(), &evidence).await?);
    assert!(
        text.contains("plan.md") && text.contains("not committed"),
        "{text}"
    );
    Ok(())
}

#[tokio::test]
async fn a_change_to_another_file_leaves_the_approval_valid() -> TestResult {
    let (dir, _) = refined()?;
    let evidence = Evidence {
        answered: 0,
        approvals: vec![
            approved(dir.path(), "design.md")?,
            approved(dir.path(), "plan.md")?,
        ],
    };
    write(dir.path(), "other.md", "x")?;
    commit(dir.path(), "docs: something else")?;
    assert!(refine(dir.path(), &evidence).await?.passed());
    Ok(())
}

#[tokio::test]
async fn an_approval_of_other_content_does_not_hold() -> TestResult {
    let (dir, _) = refined()?;
    let evidence = Evidence {
        answered: 0,
        approvals: vec![
            approval("design.md", ""),
            approval("plan.md", &sha256_hex(b"something else")),
        ],
    };
    let text = failing(&refine(dir.path(), &evidence).await?);
    assert!(
        text.contains("design.md") && text.contains("plan.md"),
        "{text}"
    );
    Ok(())
}

// AC: TU-05.3
#[tokio::test]
async fn a_short_decisions_section_fails_the_refiner() -> TestResult {
    let (dir, _) = refined()?;
    let evidence = Evidence {
        answered: 3,
        approvals: vec![
            approved(dir.path(), "design.md")?,
            approved(dir.path(), "plan.md")?,
        ],
    };
    let report = refine(dir.path(), &evidence).await?;
    let text = failing(&report);
    assert!(text.contains("1 entries but 3 questions"), "{text}");
    assert!(report.failures.iter().all(|f| f.check == Check::Role));
    Ok(())
}

// --- evidence ---

fn ask(kind: AskKind, document: Option<&str>) -> AskDecider {
    AskDecider {
        kind,
        question: "q".into(),
        context: "c".into(),
        options: Vec::new(),
        recommendation: None,
        reason: None,
        document: document.map(Into::into),
    }
}

fn reply(outcome: Outcome) -> DeciderReply {
    DeciderReply {
        outcome,
        answer: "a".into(),
        reasons: Vec::new(),
        decided_by: DecidedBy::StandIn,
    }
}

fn call(
    ask: AskDecider,
    reply: Option<DeciderReply>,
    error: Option<&str>,
    sha256: Option<&str>,
) -> DeciderCall {
    DeciderCall {
        seq: 1,
        ask,
        reply,
        error: error.map(Into::into),
        story: "ED-12".into(),
        document_sha256: sha256.map(Into::into),
        document: None,
        builder_check: Some("Nothing important left.".into()),
        at: OffsetDateTime::UNIX_EPOCH,
        unanswered: false,
    }
}

#[test]
fn evidence_counts_answered_questions_and_approved_documents() {
    let question = || ask(AskKind::Question, None);
    let approval_of = |doc: &str| ask(AskKind::Approval, Some(doc));
    let calls = [
        call(question(), Some(reply(Outcome::Answered)), None, None),
        call(question(), None, Some("down"), None),
        call(question(), Some(reply(Outcome::Escalated)), None, None),
        call(
            approval_of("design.md"),
            Some(reply(Outcome::Approved)),
            None,
            Some("h2"),
        ),
        call(
            approval_of("plan.md"),
            Some(reply(Outcome::Returned)),
            None,
            Some("h2"),
        ),
        call(approval_of("x.md"), None, Some("down"), Some("h2")),
        // approved, but Loom has no hash of it: it proves nothing
        call(
            approval_of("y.md"),
            Some(reply(Outcome::Approved)),
            None,
            None,
        ),
    ];
    let evidence = Evidence::from_calls("ED-12", &calls);
    assert_eq!(evidence.answered, 2, "an escalated reply is still a reply");
    assert_eq!(evidence.approvals, [approval("design.md", "h2")]);
}

// AC: TU-05.3
#[tokio::test]
async fn an_approval_of_another_story_does_not_count_and_the_builder_check_proves_nothing()
-> TestResult {
    let (dir, _) = refined()?;
    let sha = |doc: &str| -> Result<String, Box<dyn std::error::Error>> {
        Ok(sha256_hex(&fs::read(dir.path().join(doc))?))
    };
    let approvals = [
        ("design.md", sha("design.md")?),
        ("plan.md", sha("plan.md")?),
    ]
    .into_iter()
    .map(|(doc, sha)| {
        call(
            ask(AskKind::Approval, Some(doc)),
            Some(reply(Outcome::Approved)),
            None,
            Some(&sha),
        )
    })
    .collect::<Vec<_>>();

    // The calls are of story ED-12: for ED-13 they are no evidence, however good the hashes.
    let other = Evidence::from_calls("ED-13", &approvals);
    assert_eq!(other.approvals, Vec::<Approval>::new());
    let text = failing(&refine(dir.path(), &other).await?);
    assert!(
        text.contains("design.md") && text.contains("plan.md"),
        "{text}"
    );
    // For ED-12 they hold, the builder-check answer stored with them aside.
    let own = Evidence::from_calls("ED-12", &approvals);
    assert!(refine(dir.path(), &own).await?.passed());
    Ok(())
}

#[test]
fn evidence_from_the_log_takes_the_documents_hash_of_each_call() -> TestResult {
    let (dir, _) = refined()?;
    let hash = sha256_hex(DESIGN.as_bytes());
    let entries = [
        LogEntry::replied(ask(AskKind::Question, None), reply(Outcome::Answered)),
        LogEntry::failed(ask(AskKind::Question, None), "down".into()),
        LogEntry::replied(
            ask(AskKind::Approval, Some("design.md")),
            reply(Outcome::Approved),
        )
        .with_document_sha256(hash.clone()),
    ];
    for entry in &entries {
        decider_log::append(dir.path(), entry)?;
    }
    let evidence = Evidence::from_log(dir.path())?;
    assert_eq!(evidence.answered, 1);
    assert_eq!(evidence.approvals, [approval("design.md", &hash)]);
    Ok(())
}

#[test]
fn evidence_from_a_missing_log_is_empty() -> TestResult {
    let (dir, _) = refined()?;
    assert_eq!(Evidence::from_log(dir.path())?, no_evidence());
    Ok(())
}

// --- implementer ---

const GOOD_TITLE: &str = "feat(cart): add items to the cart";

/// A clone on `phase/x` with one commit on top of a pushed `main`, the branch pushed too.
struct Branch {
    dir: tempfile::TempDir,
    _remote: tempfile::TempDir,
    run: RunId,
}

fn trailers(run: RunId) -> String {
    format!("Loom-Story: ED-12\nLoom-Run: {run}")
}

/// A tag line, assembled so that this file's own text holds no tag.
fn tag(ids: &str) -> String {
    format!("// A{}: {ids}\n", "C")
}

fn branch(
    tests: &str,
    message: &dyn Fn(RunId) -> String,
) -> Result<Branch, Box<dyn std::error::Error>> {
    let run = RunId::new();
    let remote = tempfile::tempdir()?;
    git(remote.path(), &["init", "-q", "--bare"])?;
    let dir = tempfile::tempdir()?;
    let work = dir.path();
    init(work)?;
    let url = remote.path().display().to_string();
    git(work, &["remote", "add", "origin", &url])?;
    write(work, "README.md", "x")?;
    commit(work, "chore: start")?;
    git(work, &["push", "-q", "-u", "origin", "main"])?;
    git(work, &["checkout", "-q", "-b", "phase/x"])?;
    write(work, "tests/cart.rs", tests)?;
    commit(work, &message(run))?;
    git(work, &["push", "-q", "-u", "origin", "phase/x"])?;
    for template in [Template::TaskImplementer, Template::TaskReviewer] {
        dispatch::append(
            work,
            &Entry {
                role: Role::Implementer,
                template,
                allowed: true,
                at: "2026-01-01T00:00:00Z".into(),
            },
        )?;
    }
    Ok(Branch {
        dir,
        _remote: remote,
        run,
    })
}

fn good_message(run: RunId) -> String {
    format!("{GOOD_TITLE}\n\n{}", trailers(run))
}

fn both_tags() -> String {
    format!("{}fn a() {{}}\n", tag("ED-12.1, ED-12.2"))
}

fn body(run: RunId) -> String {
    format!("Adds items.\n\n{}\n", trailers(run))
}

async fn implement(b: &Branch, title: &str, body: &str) -> Result<Report, CheckError> {
    let head = git(b.dir.path(), &["rev-parse", "HEAD"]).unwrap_or_default();
    let brief = brief(Role::Implementer, &[b.run]);
    let pr = FakePr(Some(pr_facts(title, body, &head)));
    verdict(Role::Implementer, &brief, b.dir.path(), &no_evidence(), &pr).await
}

// AC: TU-05.2
#[tokio::test]
async fn an_implementer_with_conventional_commits_trailers_and_tags_passes() -> TestResult {
    let b = branch(&both_tags(), &good_message)?;
    let report = implement(&b, GOOD_TITLE, &body(b.run)).await?;
    assert!(report.passed(), "{}", failing(&report));
    Ok(())
}

// R4 and R8 read the repository and the refs they are given, not the clone: the inspection
// repository holds the run's head and the base branch as `refs/runs/<id>/head` and
// `refs/runs/<id>/base`, and a clone that changed afterwards does not matter to them.
// AC: TU-05.2
#[tokio::test]
async fn r4_and_r8_read_the_inspection_repository_not_the_clone() -> TestResult {
    let b = branch(&both_tags(), &good_message)?;
    let work = b.dir.path();
    let head = git(work, &["rev-parse", "HEAD"])?;
    let inspection = tempfile::tempdir()?;
    git(inspection.path(), &["init", "-q", "--bare"])?;
    git(
        work,
        &[
            "push",
            "-q",
            &inspection.path().display().to_string(),
            &format!("HEAD:{}", loom::inspect::head_ref(b.run)),
            &format!("main:{}", loom::inspect::base_ref(b.run)),
        ],
    )?;
    // The clone moves on to a commit that fails R8 and drops the tags.
    write(
        work,
        "tests/cart.rs",
        "fn a() {}
",
    )?;
    commit(work, "added stuff")?;

    let brief = brief(Role::Implementer, &[b.run]);
    let facts = pr_facts(GOOD_TITLE, &body(b.run), &head);
    let lookup = |_: &Path| Ok(Some(facts.clone()));
    let view = CloneView::new(work).with_pr(&lookup);
    let rules = |repo: RulesRepo| {
        let (brief, view) = (&brief, &view);
        async move { verdict_on(Role::Implementer, brief, view, &repo, &no_evidence()).await }
    };
    let on_clone = rules(RulesRepo::clone_at(work)).await?;
    let on_inspection = rules(RulesRepo::inspection(inspection.path(), b.run, "main")).await?;

    let contract = |r: &Report| {
        r.failures
            .iter()
            .filter(|f| matches!(f.check, Check::R4 | Check::R8))
            .count()
    };
    assert!(contract(&on_clone) > 0, "{}", failing(&on_clone));
    assert_eq!(contract(&on_inspection), 0, "{}", failing(&on_inspection));
    Ok(())
}

// AC: TU-05.2
#[tokio::test]
async fn a_commit_that_is_no_conventional_commit_fails_r8() -> TestResult {
    let b = branch(&both_tags(), &|run| {
        format!("added stuff\n\n{}", trailers(run))
    })?;
    let report = implement(&b, GOOD_TITLE, &body(b.run)).await?;
    assert!(!report.passed());
    let text = failing(&report);
    assert!(
        text.contains("added stuff") && text.contains("Conventional"),
        "{text}"
    );
    assert!(
        report.failures.iter().all(|f| f.check == Check::R8),
        "{text}"
    );
    Ok(())
}

// AC: TU-05.2
#[tokio::test]
async fn a_title_that_is_no_conventional_commit_fails_r8() -> TestResult {
    let b = branch(&both_tags(), &good_message)?;
    let report = implement(&b, "Add items", &body(b.run)).await?;
    let text = failing(&report);
    assert!(
        text.contains("title") && text.contains("Add items"),
        "{text}"
    );
    Ok(())
}

// AC: TU-05.2
#[tokio::test]
async fn a_body_without_the_trailers_fails_and_names_them() -> TestResult {
    let b = branch(&both_tags(), &good_message)?;
    let report = implement(&b, GOOD_TITLE, "Adds items.").await?;
    let text = failing(&report);
    assert!(
        text.contains("pull request body lacks the trailer `Loom-Story: ED-12`"),
        "{text}"
    );
    assert!(
        text.contains("pull request body lacks the trailer `Loom-Run"),
        "{text}"
    );
    Ok(())
}

// AC: TU-05.2
#[tokio::test]
async fn a_run_trailer_of_another_run_fails() -> TestResult {
    let b = branch(&both_tags(), &good_message)?;
    let stranger = RunId::new();
    let report = implement(&b, GOOD_TITLE, &body(stranger)).await?;
    let text = failing(&report);
    assert!(
        text.contains(&stranger.to_string()) && text.contains("not one of the runs"),
        "{text}"
    );
    Ok(())
}

// AC: TU-05.2
#[tokio::test]
async fn a_criterion_without_a_tag_fails_r4_and_is_named() -> TestResult {
    let b = branch(&format!("{}fn a() {{}}\n", tag("ED-12.1")), &good_message)?;
    let report = implement(&b, GOOD_TITLE, &body(b.run)).await?;
    let text = failing(&report);
    assert!(
        text.contains("ED-12.2") && !text.contains("`ED-12.1`"),
        "{text}"
    );
    assert!(
        report.failures.iter().all(|f| f.check == Check::R4),
        "{text}"
    );
    Ok(())
}

// AC: TU-05.2
#[tokio::test]
async fn a_merge_of_the_base_into_the_branch_is_not_judged() -> TestResult {
    let b = branch(&both_tags(), &good_message)?;
    let work = b.dir.path();
    git(work, &["checkout", "-q", "main"])?;
    write(work, "news.md", "x")?;
    commit(work, "docs: news on main")?;
    git(work, &["push", "-q", "origin", "main"])?;
    git(work, &["checkout", "-q", "phase/x"])?;
    let merge = [
        "merge",
        "-q",
        "--no-ff",
        "-m",
        "Merge main into phase/x",
        "main",
    ];
    git(work, &merge)?;
    git(work, &["push", "-q", "origin", "phase/x"])?;
    let report = implement(&b, GOOD_TITLE, &body(b.run)).await?;
    assert!(report.passed(), "{}", failing(&report));
    Ok(())
}

#[tokio::test]
async fn an_implementer_without_a_pull_request_fails_with_p04s_finding() -> TestResult {
    let b = branch(&both_tags(), &good_message)?;
    let brief = brief(Role::Implementer, &[b.run]);
    let report = verdict(
        Role::Implementer,
        &brief,
        b.dir.path(),
        &no_evidence(),
        &FakePr(None),
    )
    .await?;
    assert_eq!(
        report
            .failures
            .iter()
            .map(|f| f.what.as_str())
            .collect::<Vec<_>>(),
        ["no pull request for this branch"]
    );
    assert_eq!(report.failures[0].check, Check::Role);
    Ok(())
}

#[tokio::test]
async fn the_report_round_trips_through_json() -> TestResult {
    let b = branch(&both_tags(), &good_message)?;
    let report = implement(&b, "Add items", "no trailers").await?;
    assert!(!report.passed());
    let json = serde_json::to_value(&report)?;
    let back: Report = serde_json::from_value(json)?;
    assert_eq!(back, report);
    Ok(())
}

#[tokio::test]
async fn a_brief_of_another_role_is_an_error() -> TestResult {
    let (dir, _) = refined()?;
    let brief = brief(Role::Refiner, &[]);
    let got = verdict(
        Role::Implementer,
        &brief,
        dir.path(),
        &no_evidence(),
        &FakePr(None),
    )
    .await;
    assert!(matches!(got, Err(CheckError::RoleMismatch { .. })));
    Ok(())
}

#[tokio::test]
async fn a_base_branch_the_clone_does_not_have_is_an_error_not_a_finding() -> TestResult {
    let b = branch(&both_tags(), &good_message)?;
    let brief = brief(Role::Implementer, &[b.run]);
    let mut facts = pr_facts(GOOD_TITLE, &body(b.run), "");
    facts.base = "gone".into();
    let got = verdict(
        Role::Implementer,
        &brief,
        b.dir.path(),
        &no_evidence(),
        &FakePr(Some(facts)),
    )
    .await;
    assert!(matches!(got, Err(CheckError::Git(_))), "{got:?}");
    Ok(())
}

// What the worker leaves unreadable is a finding about its work, not a check that Loom could not
// make: a run whose verdict is an error is judged as Loom's fault and starts again.
// AC: TU-05.4
#[tokio::test]
async fn what_the_worker_left_unreadable_is_a_finding() -> TestResult {
    let (dir, _) = refined()?;
    fs::write(dir.path().join("design.md"), [0xff, 0xfe, 0x00])?;
    commit(dir.path(), "docs: not text")?;
    let report = refine(dir.path(), &no_evidence()).await?;
    let text = failing(&report);
    assert!(
        text.contains("design.md") && text.contains("UTF-8"),
        "{text}"
    );

    let b = branch(&both_tags(), &good_message)?;
    fs::write(
        b.dir.path().join(".git/loom/dispatches.jsonl"),
        "{\"role\": 7}\n",
    )?;
    let report = implement(&b, GOOD_TITLE, &body(b.run)).await?;
    let text = failing(&report);
    assert!(text.contains("dispatches.jsonl"), "{text}");
    Ok(())
}

// A slicer that breaks the planning repo itself is judged too.
#[tokio::test]
async fn a_planning_tree_that_does_not_read_is_a_finding() -> TestResult {
    let dir = tempfile::tempdir()?;
    init(dir.path())?;
    write(dir.path(), "README.md", "no loom.toml here\n")?;
    commit(dir.path(), "docs: the start")?;
    let mut brief = brief(Role::Slicer, &[]);
    brief.output_dir = Some(".".into());
    brief.epic = Some("components/web/tickets/epic-x".into());
    let report = verdict(
        Role::Slicer,
        &brief,
        dir.path(),
        &no_evidence(),
        &FakePr(None),
    )
    .await?;
    assert!(failing(&report).contains("loom.toml"), "{report:?}");
    Ok(())
}

#[tokio::test]
async fn the_gh_cli_finds_no_pull_request_in_a_directory_that_is_no_repo() -> TestResult {
    let dir = tempfile::tempdir()?;
    // `gh` may be missing or may refuse a directory that is no repository: either is an error,
    // never a pull request.
    let got = GhCli.pr(dir.path()).await;
    assert!(!matches!(got, Ok(Some(_))), "{got:?}");
    Ok(())
}

/// Writes `input` to `git --git-dir <repo> <args>`; its trimmed stdout.
fn git_dir_in(
    repo: &Path,
    args: &[&str],
    input: &[u8],
) -> Result<String, Box<dyn std::error::Error>> {
    use std::io::Write as _;
    let mut child = Command::new("git")
        .arg("--git-dir")
        .arg(repo)
        .args(args)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()?;
    child.stdin.take().ok_or("no stdin")?.write_all(input)?;
    let out = child.wait_with_output()?;
    if !out.status.success() {
        return Err(format!("git {args:?} failed").into());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// A commit in the repository `repo` on `parent`, whose tree is `parent`'s plus `bomb/`: one
/// subtree nested 20 times on each of 10 levels, a few KiB that list as 20^10 paths.
fn bomb_commit(repo: &Path, parent: &str) -> Result<String, Box<dyn std::error::Error>> {
    let mut entry = (
        "100644",
        "blob",
        git_dir_in(repo, &["hash-object", "-w", "--stdin"], b"x")?,
    );
    for _ in 0..10 {
        let mut listing = String::new();
        for i in 0..20 {
            listing.push_str(
                &[
                    entry.0,
                    " ",
                    entry.1,
                    " ",
                    &entry.2,
                    "\tn",
                    &i.to_string(),
                    "\n",
                ]
                .concat(),
            );
        }
        entry = (
            "040000",
            "tree",
            git_dir_in(repo, &["mktree"], listing.as_bytes())?,
        );
    }
    let top = git_dir_in(repo, &["ls-tree", parent], b"")?;
    let listing = [&top, "\n040000 tree ", &entry.2, "\tbomb\n"].concat();
    let tree = git_dir_in(repo, &["mktree"], listing.as_bytes())?;
    git_dir_in(
        repo,
        &[
            "-c",
            "user.name=T",
            "-c",
            "user.email=t@example.com",
            "commit-tree",
            "-p",
            parent,
            "-m",
            "bomb",
            &tree,
        ],
        b"",
    )
}

// H5, the rule in every listing of run data: R4 lists the head's files bounded, so a head that is
// a tree bomb fails the run's check with a clear finding instead of an error or a hang.
// AC: TU-05.2
#[tokio::test]
async fn a_head_that_is_a_tree_bomb_fails_the_check_as_too_large() -> TestResult {
    let b = branch(&both_tags(), &good_message)?;
    let work = b.dir.path();
    let head = git(work, &["rev-parse", "HEAD"])?;
    let inspection = tempfile::tempdir()?;
    git(inspection.path(), &["init", "-q", "--bare"])?;
    git(
        work,
        &[
            "push",
            "-q",
            &inspection.path().display().to_string(),
            "HEAD:refs/heads/work",
            &format!("main:{}", loom::inspect::base_ref(b.run)),
        ],
    )?;
    let bomb = bomb_commit(inspection.path(), &head)?;
    git(
        inspection.path(),
        &["update-ref", &loom::inspect::head_ref(b.run), &bomb],
    )?;
    let brief = brief(Role::Implementer, &[b.run]);
    let facts = pr_facts(GOOD_TITLE, &body(b.run), &head);
    let lookup = |_: &Path| Ok(Some(facts.clone()));
    let view = CloneView::new(work).with_pr(&lookup);

    let report = verdict_on(
        Role::Implementer,
        &brief,
        &view,
        &RulesRepo::inspection(inspection.path(), b.run, "main"),
        &no_evidence(),
    )
    .await?;

    assert!(
        report
            .failures
            .iter()
            .any(|f| f.what.contains("too large to check")),
        "{}",
        failing(&report)
    );
    Ok(())
}
