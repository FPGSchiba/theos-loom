//! The end-of-run check cases per role (spec §4.2 R-k, R-l, R-m, R-u), written once and run by two
//! harnesses (`crate::harness`): `loom-run`'s `kit_checks` runs them on the clone (`CloneView`);
//! `loom`'s `role_views` runs each on the clone and on the same run captured into Loom's
//! inspection repository (`CapturedView`) and requires one answer (decision 0058, spec §10.6).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use loom_core::kit::{
    BRIEF_FORMAT, Brief, BriefCriterion, BriefStory, DECIDER_TOOL, PLAN_ROOT, Role,
};
use loom_core::run::RunId;
use loom_run::check::{CheckError, PrView, Report};

use crate::harness::{run, run_with};
use loom_run::dispatch::{self, Entry, Template};

pub type TestResult = Result<(), Box<dyn std::error::Error>>;

pub fn git(dir: &Path, args: &[&str]) -> TestResult {
    let out = Command::new("git").arg("-C").arg(dir).args(args).output()?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!("git {args:?}: {}", String::from_utf8_lossy(&out.stderr)).into())
    }
}

pub fn init_repo(dir: &Path) -> TestResult {
    git(dir, &["init", "-q"])?;
    git(dir, &["config", "user.email", "t@example.com"])?;
    git(dir, &["config", "user.name", "T"])?;
    git(dir, &["config", "commit.gpgsign", "false"])?;
    git(dir, &["config", "core.autocrlf", "false"])?;
    Ok(())
}

pub fn commit_all(dir: &Path) -> TestResult {
    git(dir, &["add", "-A"])?;
    git(dir, &["commit", "-q", "-m", "x"])
}

pub fn write(dir: &Path, rel: &str, text: &str) -> TestResult {
    let path = dir.join(rel);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, text)?;
    Ok(())
}

const CRITERIA: [(&str, &str); 2] = [
    (
        "ED-12.1",
        "Given a cart, when an item is added, then the total grows",
    ),
    (
        "ED-12.2",
        "Given an empty cart,\nwhen it is checked out,\nthen it is refused",
    ),
];

pub fn refiner_brief(design: &str, plan: &str) -> Brief {
    Brief {
        format: BRIEF_FORMAT,
        role: Role::Refiner,
        run_id: RunId::new(),
        story_runs: Vec::new(),
        plan_root: PLAN_ROOT.into(),
        story: Some(BriefStory {
            key: "ED-12".into(),
            title: "Cart".into(),
            file: "stories/ED-12.md".into(),
            criteria: CRITERIA
                .iter()
                .map(|(id, text)| BriefCriterion {
                    id: (*id).into(),
                    text: (*text).into(),
                })
                .collect(),
        }),
        design_path: Some(design.into()),
        plan_path: Some(plan.into()),
        output_dir: None,
        epic: None,
        decider_tool: DECIDER_TOOL.into(),
    }
}

/// A plan quoting every criterion, the multi-line one indented as a list item would be.
pub fn plan_text(eol: &str) -> String {
    let mut lines = vec!["# Plan".to_owned()];
    for (id, text) in CRITERIA {
        lines.push(format!("- {id} {}", text.replace('\n', "\n    ")));
    }
    lines.join("\n").replace('\n', eol)
}

/// A design with a what-exists section and an empty decisions section.
const DESIGN: &str =
    "# Design\n\n## What exists\n\nThe crate x.\n\n## Decisions during refinement\n\nNone.\n";

/// A repo with a committed design and plan at the given paths.
pub fn refined(design: &str, plan: &str) -> Result<tempfile::TempDir, Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    init_repo(dir.path())?;
    write(dir.path(), design, DESIGN)?;
    write(dir.path(), plan, &plan_text("\n"))?;
    commit_all(dir.path())?;
    Ok(dir)
}

pub fn failures(brief: &Brief, dir: &Path) -> Result<Vec<String>, Box<dyn std::error::Error>> {
    let report = run(brief.role, brief, dir, None)?;
    Ok(report.failures.into_iter().map(|f| f.what).collect())
}

// AC: TU-04.6
#[test]
fn refiner_passes_at_default_and_custom_paths() -> TestResult {
    for (design, plan) in [
        (
            "docs/specs/stories/ED-12-cart.md",
            "docs/plans/ED-12-cart.md",
        ),
        ("d/design.md", "p/plan.md"),
    ] {
        let dir = refined(design, plan)?;
        let got = failures(&refiner_brief(design, plan), dir.path())?;
        assert_eq!(got, Vec::<String>::new());
    }
    Ok(())
}

// AC: TU-04.6
#[test]
fn refiner_fails_for_a_missing_design() -> TestResult {
    let dir = refined("d.md", "p.md")?;
    let got = failures(&refiner_brief("nope.md", "p.md"), dir.path())?;
    assert_eq!(got, ["design missing: nope.md"]);
    Ok(())
}

// AC: TU-04.6
#[test]
fn refiner_fails_for_an_uncommitted_plan() -> TestResult {
    let dir = refined("d.md", "p.md")?;
    write(dir.path(), "p.md", &format!("{}\nmore\n", plan_text("\n")))?;
    let got = failures(&refiner_brief("d.md", "p.md"), dir.path())?;
    assert_eq!(got, ["plan not committed: p.md"]);
    // An untracked one as well.
    write(dir.path(), "q.md", &plan_text("\n"))?;
    let got = failures(&refiner_brief("d.md", "q.md"), dir.path())?;
    assert_eq!(got, ["plan not committed: q.md"]);
    Ok(())
}

// AC: TU-04.6
#[test]
fn refiner_fails_for_a_missing_or_paraphrased_criterion() -> TestResult {
    let dir = refined("d.md", "p.md")?;
    let paraphrased = plan_text("\n").replace("grows", "increases");
    write(dir.path(), "p.md", &paraphrased)?;
    commit_all(dir.path())?;
    let got = failures(&refiner_brief("d.md", "p.md"), dir.path())?;
    assert_eq!(got, ["plan lacks ED-12.1 verbatim"]);
    write(dir.path(), "p.md", "# Plan\n")?;
    commit_all(dir.path())?;
    let got = failures(&refiner_brief("d.md", "p.md"), dir.path())?;
    assert_eq!(
        got,
        ["plan lacks ED-12.1 verbatim", "plan lacks ED-12.2 verbatim"]
    );
    Ok(())
}

// AC: TU-04.6
#[test]
fn refiner_fails_for_a_criterion_with_extra_text_around_it() -> TestResult {
    let dir = refined("d.md", "p.md")?;
    let trailing = plan_text(
        "
",
    )
    .replace("grows", "grows and shrinks");
    let leading = plan_text(
        "
",
    )
    .replace("- ED-12.1", "- XED-12.1");
    for plan in [trailing, leading] {
        write(dir.path(), "p.md", &plan)?;
        commit_all(dir.path())?;
        let got = failures(&refiner_brief("d.md", "p.md"), dir.path())?;
        assert_eq!(got, ["plan lacks ED-12.1 verbatim"], "{plan}");
    }
    Ok(())
}

// AC: TU-04.6
#[test]
fn refiner_passes_for_a_crlf_plan() -> TestResult {
    let dir = refined("d.md", "p.md")?;
    write(dir.path(), "p.md", &plan_text("\r\n"))?;
    commit_all(dir.path())?;
    let got = failures(&refiner_brief("d.md", "p.md"), dir.path())?;
    assert_eq!(got, Vec::<String>::new());
    Ok(())
}

// AC: TU-04.6
#[test]
fn refiner_refuses_paths_outside_the_work_tree() -> TestResult {
    let dir = refined("d.md", "p.md")?;
    for bad in ["../x.md", "a/../../x.md", "/etc/passwd", "C:/x.md"] {
        let err = run(Role::Refiner, &refiner_brief(bad, "p.md"), dir.path(), None)
            .err()
            .ok_or("must fail")?;
        assert!(
            matches!(err, CheckError::OutsideWork { .. }),
            "{bad}: {err}"
        );
    }
    Ok(())
}

// AC: TU-04.6
#[test]
fn a_brief_of_another_role_is_a_mismatch() -> TestResult {
    let dir = refined("d.md", "p.md")?;
    let mut brief = refiner_brief("d.md", "p.md");
    brief.role = Role::Slicer;
    let err = run(Role::Refiner, &brief, dir.path(), None)
        .err()
        .ok_or("must fail")?;
    assert!(matches!(err, CheckError::RoleMismatch { .. }), "{err}");
    Ok(())
}

// --- decisions during refinement (R-l) ---

const DECISIONS_FAIL: &str = "design lacks the section `## Decisions during refinement`";

fn design_failures(
    design: &str,
    answered: Option<usize>,
) -> Result<Vec<String>, Box<dyn std::error::Error>> {
    let dir = refined("d.md", "p.md")?;
    write(dir.path(), "d.md", design)?;
    commit_all(dir.path())?;
    let brief = refiner_brief("d.md", "p.md");
    let report = run(Role::Refiner, &brief, dir.path(), answered)?;
    Ok(report.failures.into_iter().map(|f| f.what).collect())
}

// AC: TU-05.3
#[test]
fn refiner_fails_a_design_without_the_decisions_heading() -> TestResult {
    for design in [
        "# Design\n\n## What exists\n\nThe crate x.\n\n",
        "# Design\n\n## What exists\n\nThe crate x.\n\n## Decisions\n- a\n",
        "# Design\n\n## What exists\n\nThe crate x.\n\n### Decisions during refinement\n- a\n",
        "# Design\n\n## What exists\n\nThe crate x.\n\n```\n## Decisions during refinement\n```\n",
    ] {
        assert_eq!(
            design_failures(design, Some(0))?,
            [DECISIONS_FAIL],
            "{design}"
        );
    }
    Ok(())
}

// AC: TU-05.3
#[test]
fn refiner_reports_both_findings_for_a_design_without_either_section() -> TestResult {
    assert_eq!(
        design_failures("# Design\n", Some(0))?,
        [DECISIONS_FAIL, WHAT_FAIL]
    );
    Ok(())
}

// AC: TU-05.3
#[test]
fn refiner_fails_a_section_with_fewer_entries_than_answered() -> TestResult {
    let design = "# D\n\n## What exists\n\nThe crate x.\n\n## Decisions during refinement\n\n- one\n  - nested\n- two\n\n## Next\n- x\n- y\n- z\n";
    assert_eq!(
        design_failures(design, Some(3))?,
        ["the decisions section lists 2 entries but 3 questions were answered"]
    );
    Ok(())
}

// AC: TU-05.3
#[test]
fn refiner_passes_when_the_section_lists_every_answered_question() -> TestResult {
    let design = "# D\n\n## What exists\n\nThe crate x.\n\n## Decisions during refinement\n\n1. one\n2. two\n\n## Next\n";
    let none: [String; 0] = [];
    assert_eq!(design_failures(design, Some(2))?, none);
    assert_eq!(design_failures(design, Some(0))?, none);
    // More entries than answers is fine; so is a list at the end of the file.
    assert_eq!(
        design_failures(
            "## What exists\n\nThe crate x.\n\n## Decisions during refinement\n* a\n* b\n",
            Some(1)
        )?,
        none
    );
    Ok(())
}

const WHAT_FAIL: &str = "design lacks the section `## What exists`";
const WHAT_EMPTY: &str = "the section `## What exists` is empty";
const DECISIONS_OK: &str = "## Decisions during refinement\n\nNone.\n";

#[test]
fn refiner_fails_a_design_without_a_what_exists_section() -> TestResult {
    for design in [
        format!("# Design\n\n{DECISIONS_OK}"),
        format!("# Design\n\n## What exist\nx\n\n{DECISIONS_OK}"),
        format!("# Design\n\n### What exists\nx\n\n{DECISIONS_OK}"),
        format!("# Design\n\n```\n## What exists\nx\n```\n\n{DECISIONS_OK}"),
    ] {
        assert_eq!(design_failures(&design, Some(0))?, [WHAT_FAIL], "{design}");
    }
    Ok(())
}

#[test]
fn refiner_fails_an_empty_what_exists_section() -> TestResult {
    for design in [
        format!("# Design\n\n## What exists\n\n   \n\n{DECISIONS_OK}"),
        format!("# Design\n\n{DECISIONS_OK}\n## What exists\n"),
    ] {
        assert_eq!(design_failures(&design, Some(0))?, [WHAT_EMPTY], "{design}");
    }
    Ok(())
}

#[test]
fn refiner_passes_a_filled_what_exists_section() -> TestResult {
    let design = format!("# Design\n\n{DECISIONS_OK}\n## What exists\n- `loom_core::kit`\n");
    let none: [String; 0] = [];
    assert_eq!(design_failures(&design, Some(0))?, none);
    Ok(())
}

// AC: TU-05.3
#[test]
fn refiner_counts_the_ask_decider_log_unless_told_the_number() -> TestResult {
    use loom_core::kit::{AskDecider, AskKind, DecidedBy, DeciderReply, Outcome};
    use loom_run::decider_log::{self, LogEntry};

    let dir = refined("d.md", "p.md")?;
    let ask = |kind| AskDecider {
        kind,
        question: "q".into(),
        context: "c".into(),
        options: Vec::new(),
        recommendation: None,
        reason: None,
        document: None,
    };
    let reply = |outcome| DeciderReply {
        outcome,
        answer: "a".into(),
        reasons: Vec::new(),
        decided_by: DecidedBy::StandIn,
    };
    let entries = [
        LogEntry::replied(ask(AskKind::Question), reply(Outcome::Answered)),
        LogEntry::replied(ask(AskKind::Approval), reply(Outcome::Approved)),
        LogEntry::failed(ask(AskKind::Question), "down".into()),
    ];
    for entry in &entries {
        decider_log::append(dir.path(), entry)?;
    }
    assert_eq!(decider_log::answered(dir.path())?, 1);
    let brief = refiner_brief("d.md", "p.md");
    // The design lists none, one answer in the log is one too many.
    let report = run(Role::Refiner, &brief, dir.path(), None)?;
    assert_eq!(report.failures.len(), 1, "{:?}", report.failures);
    // The argument wins over the log.
    let report = run(Role::Refiner, &brief, dir.path(), Some(0))?;
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    Ok(())
}

// --- implementer ---

fn implementer_brief() -> Brief {
    Brief {
        story: None,
        design_path: None,
        plan_path: None,
        role: Role::Implementer,
        ..refiner_brief("d.md", "p.md")
    }
}

type Remote = tempfile::TempDir;

/// A clean repo whose branch is pushed to a bare remote.
fn pushed() -> Result<(tempfile::TempDir, Remote), Box<dyn std::error::Error>> {
    let remote = tempfile::tempdir()?;
    git(remote.path(), &["init", "-q", "--bare"])?;
    let dir = refined("d.md", "p.md")?;
    let url = remote.path().display().to_string();
    git(dir.path(), &["remote", "add", "origin", &url])?;
    git(dir.path(), &["push", "-q", "-u", "origin", "HEAD"])?;
    Ok((dir, remote))
}

fn log(dir: &Path, template: Template, allowed: bool) -> TestResult {
    dispatch::append(
        dir,
        &Entry {
            role: Role::Implementer,
            template,
            allowed,
            at: "2026-01-01T00:00:00Z".into(),
        },
    )?;
    Ok(())
}

/// The dispatches of a plan built the way the implementer must (decision 0038): one task
/// implementer and one task review.
fn built_by_subagents(dir: &Path) -> TestResult {
    log(dir, Template::TaskImplementer, true)?;
    log(dir, Template::TaskReviewer, true)
}

fn pr(state: &str) -> impl Fn(&Path) -> Result<Option<PrView>, CheckError> + Send + Sync {
    let state = state.to_owned();
    move |_| {
        Ok(Some(PrView {
            state: state.clone(),
            head_ref_name: "phase/x".into(),
            ..PrView::default()
        }))
    }
}

fn implement(
    dir: &Path,
    pr: impl Fn(&Path) -> Result<Option<PrView>, CheckError> + Send + Sync,
) -> Result<Report, CheckError> {
    run_with(Role::Implementer, &implementer_brief(), dir, None, &pr)
}

// AC: TU-04.6
#[test]
fn implementer_passes_and_notes_the_dispatches() -> TestResult {
    let (dir, _remote) = pushed()?;
    log(dir.path(), Template::TaskReviewer, true)?;
    log(dir.path(), Template::TaskReviewer, true)?;
    log(dir.path(), Template::TaskImplementer, true)?;
    log(dir.path(), Template::FinalReviewer, false)?;
    log(dir.path(), Template::Other, true)?;
    let report = implement(dir.path(), pr("OPEN"))?;
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    assert_eq!(
        report.notes,
        ["per-task reviews: 2, final review: none, 1 blocked, other: 1"]
    );
    Ok(())
}

// AC: TU-04.6
#[test]
fn implementer_fails_without_an_upstream() -> TestResult {
    let dir = refined("d.md", "p.md")?;
    built_by_subagents(dir.path())?;
    let report = implement(dir.path(), pr("OPEN"))?;
    assert_eq!(report.failures.len(), 1);
    assert!(
        report.failures[0].what.contains("not pushed"),
        "{:?}",
        report.failures
    );
    Ok(())
}

// AC: TU-04.6
#[test]
fn implementer_fails_for_a_dirty_tree_and_an_unpushed_commit() -> TestResult {
    let (dir, _remote) = pushed()?;
    built_by_subagents(dir.path())?;
    write(dir.path(), "new.txt", "x")?;
    let report = implement(dir.path(), pr("OPEN"))?;
    assert_eq!(report.failures.len(), 1);
    assert!(
        report.failures[0].what.contains("uncommitted"),
        "{:?}",
        report.failures
    );
    commit_all(dir.path())?;
    let report = implement(dir.path(), pr("OPEN"))?;
    assert_eq!(report.failures.len(), 1);
    assert!(
        report.failures[0].what.contains("not pushed"),
        "{:?}",
        report.failures
    );
    Ok(())
}

// AC: TU-04.6
#[test]
fn implementer_fails_for_a_closed_or_missing_pr() -> TestResult {
    let (dir, _remote) = pushed()?;
    built_by_subagents(dir.path())?;
    let report = implement(dir.path(), pr("CLOSED"))?;
    assert_eq!(report.failures.len(), 1);
    assert!(
        report.failures[0].what.contains("CLOSED"),
        "{:?}",
        report.failures
    );
    let report = implement(dir.path(), |_: &Path| Ok(None))?;
    assert!(
        report.failures[0].what.contains("no pull request"),
        "{:?}",
        report.failures
    );
    Ok(())
}

// AC: TU-04.6
#[test]
fn implementer_fails_with_an_allowed_final_reviewer() -> TestResult {
    let (dir, _remote) = pushed()?;
    built_by_subagents(dir.path())?;
    log(dir.path(), Template::FinalReviewer, true)?;
    let report = implement(dir.path(), pr("OPEN"))?;
    assert_eq!(report.failures.len(), 1);
    assert!(
        report.failures[0].what.contains("final review"),
        "{:?}",
        report.failures
    );
    assert!(
        report.notes[0].contains("final review: 1"),
        "{:?}",
        report.notes
    );
    Ok(())
}

// AC: TU-04.6
#[test]
fn implementer_fails_without_subagents_and_names_both_gaps() -> TestResult {
    let (dir, _remote) = pushed()?;
    let report = implement(dir.path(), pr("OPEN"))?;
    let what: Vec<&str> = report.failures.iter().map(|f| f.what.as_str()).collect();
    assert_eq!(what.len(), 2, "{what:?}");
    assert!(what[0].contains("no subagent built a task"), "{what:?}");
    assert!(what[1].contains("no per-task review"), "{what:?}");
    assert!(what.iter().all(|w| !w.contains("  ")), "{what:?}");
    Ok(())
}

// AC: TU-04.6
#[test]
fn implementer_fails_with_a_task_implementer_but_no_review() -> TestResult {
    let (dir, _remote) = pushed()?;
    log(dir.path(), Template::TaskImplementer, true)?;
    log(dir.path(), Template::TaskReviewer, false)?;
    let report = implement(dir.path(), pr("OPEN"))?;
    assert_eq!(report.failures.len(), 1, "{:?}", report.failures);
    assert!(
        report.failures[0].what.contains("no per-task review"),
        "{:?}",
        report.failures
    );
    Ok(())
}

// AC: TU-04.6
#[test]
fn implementer_fails_with_reviews_but_no_task_implementer() -> TestResult {
    let (dir, _remote) = pushed()?;
    log(dir.path(), Template::TaskReviewer, true)?;
    log(dir.path(), Template::TaskImplementer, false)?;
    let report = implement(dir.path(), pr("OPEN"))?;
    assert_eq!(report.failures.len(), 1, "{:?}", report.failures);
    assert!(
        report.failures[0].what.contains("no subagent built a task"),
        "{:?}",
        report.failures
    );
    Ok(())
}

// AC: TU-04.6
#[test]
fn implementer_passes_with_a_re_review_as_its_review() -> TestResult {
    let (dir, _remote) = pushed()?;
    log(dir.path(), Template::TaskImplementer, true)?;
    log(dir.path(), Template::ReReview, true)?;
    let report = implement(dir.path(), pr("OPEN"))?;
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    Ok(())
}

// --- slicer ---

pub const FIXTURE: &str = "../loom-plan/tests/fixtures/keys/new-stories";
pub const EPIC: &str = "components/app/initiative-shop/tickets/epic-cart";
pub const NEW_A: &str = "components/app/initiative-shop/tickets/epic-cart/tickets/story-new-a.md";
pub const NEW_Z: &str = "components/app/initiative-shop/tickets/epic-cart/tickets/story-new-z.md";

pub fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

/// Makes the committed state the seed: an `origin` remote whose `origin/HEAD` points at it, as in
/// a clone of the planning repo.
pub fn seed_origin(dir: &Path) -> TestResult {
    git(dir, &["remote", "add", "origin", "."])?;
    git(dir, &["update-ref", "refs/remotes/origin/seed", "HEAD"])?;
    git(
        dir,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/seed",
        ],
    )
}

/// The planning copy, committed without the two new stories, which are then added as files.
pub fn planning_copy() -> Result<tempfile::TempDir, Box<dyn std::error::Error>> {
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(FIXTURE);
    let dir = tempfile::tempdir()?;
    copy_tree(&fixture, dir.path())?;
    let new_a = fs::read_to_string(dir.path().join(NEW_A))?;
    let new_z = fs::read_to_string(dir.path().join(NEW_Z))?;
    fs::remove_file(dir.path().join(NEW_A))?;
    fs::remove_file(dir.path().join(NEW_Z))?;
    init_repo(dir.path())?;
    commit_all(dir.path())?;
    seed_origin(dir.path())?;
    write(dir.path(), NEW_A, &new_a)?;
    write(dir.path(), NEW_Z, &new_z)?;
    Ok(dir)
}

pub fn slicer_brief(dir: &Path) -> Brief {
    Brief {
        story: None,
        design_path: None,
        plan_path: None,
        role: Role::Slicer,
        output_dir: Some(dir.display().to_string()),
        epic: Some(EPIC.into()),
        ..refiner_brief("d.md", "p.md")
    }
}

// AC: TU-04.2
#[test]
fn slicer_passes_on_a_sliced_output() -> TestResult {
    let dir = planning_copy()?;
    loom_plan::keys::assign(dir.path(), Some(EPIC))?;
    commit_all(dir.path())?;
    let got = failures(&slicer_brief(dir.path()), Path::new("."))?;
    assert_eq!(got, Vec::<String>::new());
    Ok(())
}

// AC: TU-04.2
#[test]
fn slicer_fails_for_stories_without_key_and_origin() -> TestResult {
    let dir = planning_copy()?;
    let got = failures(&slicer_brief(dir.path()), Path::new("."))?;
    assert!(
        got.iter()
            .any(|f| f.contains("story-new-a.md") && f.contains("no key")),
        "{got:?}"
    );
    assert!(
        got.iter()
            .any(|f| f.contains("story-new-z.md") && f.contains("origin: sliced")),
        "{got:?}"
    );
    // A key without the origin line is still a failure for the new file.
    let a = fs::read_to_string(dir.path().join(NEW_A))?.replace("covers:", "key: ED-20\ncovers:");
    write(dir.path(), NEW_A, &a)?;
    let got = failures(&slicer_brief(dir.path()), Path::new("."))?;
    assert!(
        got.iter()
            .any(|f| f.contains("story-new-a.md") && f.contains("origin: sliced")),
        "{got:?}"
    );
    assert!(
        !got.iter()
            .any(|f| f.contains("story-new-a.md") && f.contains("no key")),
        "{got:?}"
    );
    Ok(())
}

// AC: TU-04.2
#[test]
fn slicer_fails_for_a_story_without_criteria() -> TestResult {
    let dir = planning_copy()?;
    loom_plan::keys::assign(dir.path(), Some(EPIC))?;
    // The criteria are an error only once the story is ready for Loom.
    let a = fs::read_to_string(dir.path().join(NEW_A))?.replace(
        "covers:",
        "loom: ready
covers:",
    );
    let cut = a.find("## Requirements").ok_or("no section")?;
    write(dir.path(), NEW_A, &a[..cut])?;
    let got = failures(&slicer_brief(dir.path()), Path::new("."))?;
    assert!(
        got.iter()
            .any(|f| f.contains("story-without-acs") && f.contains("story-new-a.md")),
        "{got:?}"
    );
    Ok(())
}

// AC: TU-04.2
#[test]
fn slicer_fails_for_committed_stories_with_an_invented_key() -> TestResult {
    let dir = planning_copy()?;
    for rel in [NEW_A, NEW_Z] {
        let text = fs::read_to_string(dir.path().join(rel))?.replace(
            "covers:",
            "key: ED-40
covers:",
        );
        write(dir.path(), rel, &text)?;
    }
    commit_all(dir.path())?;
    let got = failures(&slicer_brief(dir.path()), Path::new("."))?;
    for name in ["story-new-a.md", "story-new-z.md"] {
        assert!(
            got.iter()
                .any(|f| f.contains(name) && f.contains("origin: sliced")),
            "{got:?}"
        );
    }
    assert!(!got.iter().any(|f| f.contains("uncommitted")), "{got:?}");
    Ok(())
}

// AC: TU-04.2
#[test]
fn slicer_fails_for_uncommitted_changes_and_ignores_the_provisioned_runtime() -> TestResult {
    let dir = planning_copy()?;
    loom_plan::keys::assign(dir.path(), Some(EPIC))?;
    write(
        dir.path(),
        "_bmad/scripts/tickets.py",
        "x = 1
",
    )?;
    let got = failures(&slicer_brief(dir.path()), Path::new("."))?;
    let dirty = got
        .iter()
        .find(|f| f.contains("uncommitted changes in the output folder: commit them"))
        .ok_or("no uncommitted failure")?;
    assert!(
        dirty.contains("story-new-a.md") && !dirty.contains("_bmad"),
        "{dirty}"
    );
    commit_all(dir.path())?;
    let got = failures(&slicer_brief(dir.path()), Path::new("."))?;
    assert_eq!(got, Vec::<String>::new());
    Ok(())
}

/// A story file like `story-new-z` (read before any key is assigned) with another id and title, and
/// the given front matter line in place of its `parent`.
fn extra_story(
    dir: &Path,
    id: u32,
    parent_line: &str,
) -> Result<String, Box<dyn std::error::Error>> {
    Ok(fs::read_to_string(dir.join(NEW_Z))?
        .replace("story-new-z", &format!("story-extra-{id}"))
        .replace("id: 3\n", &format!("id: {id}\n"))
        .replace("parent: epic-cart\n", parent_line))
}

// AC: TU-04.2
#[test]
fn slicer_passes_with_a_new_dropped_story_without_key_or_origin() -> TestResult {
    let dir = planning_copy()?;
    let dropped = extra_story(dir.path(), 11, "parent: epic-cart\nstatus: dropped\n")?;
    loom_plan::keys::assign(dir.path(), Some(EPIC))?;
    let rel = "components/app/initiative-shop/tickets/epic-cart/tickets/story-extra-11.md";
    write(dir.path(), rel, &dropped)?;
    commit_all(dir.path())?;
    let got = failures(&slicer_brief(dir.path()), Path::new("."))?;
    assert_eq!(got, Vec::<String>::new());
    assert_eq!(fs::read_to_string(dir.path().join(rel))?, dropped);
    Ok(())
}

// AC: TU-04.2
#[test]
fn slicer_fails_for_a_new_story_outside_the_brief_epic() -> TestResult {
    let dir = planning_copy()?;
    let outside = extra_story(dir.path(), 12, "")?;
    loom_plan::keys::assign(dir.path(), Some(EPIC))?;
    let rel = "components/app/backlog/story-extra-12.md";
    write(dir.path(), rel, &outside)?;
    commit_all(dir.path())?;
    let got = failures(&slicer_brief(dir.path()), Path::new("."))?;
    assert!(
        got.iter().any(|f| f.contains(&format!(
            "new story outside the brief's epic: {rel} (the slicer writes only into {EPIC})"
        ))),
        "{got:?}"
    );
    assert!(
        !got.iter()
            .any(|f| f.contains(rel) && f.contains("origin: sliced")),
        "{got:?}"
    );
    Ok(())
}

// The slicer may write nothing outside its epic's stories, so an error that the planning repo had
// before is not its to fix; one that its own story brings is.
// AC: TU-05.6
#[test]
fn slicer_is_judged_only_by_the_errors_it_brings() -> TestResult {
    let dir = planning_copy()?;
    let (new_a, new_z) = (
        fs::read_to_string(dir.path().join(NEW_A))?,
        fs::read_to_string(dir.path().join(NEW_Z))?,
    );
    fs::remove_file(dir.path().join(NEW_A))?;
    fs::remove_file(dir.path().join(NEW_Z))?;
    // An older backlog story that waits for a key nobody has.
    let old = "components/app/backlog/story-old.md";
    let broken = "---\ntype: story\ntitle: \"Old\"\nkey: ED-90\nafter: [\"ED-99\"]\n---\n\n# Old\n";
    write(dir.path(), old, broken)?;
    commit_all(dir.path())?;
    git(
        dir.path(),
        &["update-ref", "refs/remotes/origin/seed", "HEAD"],
    )?;
    write(dir.path(), NEW_A, &new_a)?;
    write(dir.path(), NEW_Z, &new_z)?;
    loom_plan::keys::assign(dir.path(), Some(EPIC))?;
    commit_all(dir.path())?;
    let repo = loom_plan::read(dir.path())?;
    let of_the_repo = loom_plan::check(&repo)
        .iter()
        .any(|f| f.severity == loom_plan::Severity::Error && f.path == old);
    assert!(of_the_repo, "the seed has an error");
    let got = failures(&slicer_brief(dir.path()), Path::new("."))?;
    assert_eq!(got, Vec::<String>::new());

    let own = fs::read_to_string(dir.path().join(NEW_A))?
        .replace("covers:", "after: [\"ED-98\"]\ncovers:");
    write(dir.path(), NEW_A, &own)?;
    commit_all(dir.path())?;
    let got = failures(&slicer_brief(dir.path()), Path::new("."))?;
    assert_eq!(got.len(), 1, "{got:?}");
    assert!(
        got[0].contains("story-new-a.md") && got[0].contains("ED-98"),
        "{got:?}"
    );
    Ok(())
}

// A tag named as the seed's ref is no seed: what the slicer added would not count as new.
// AC: TU-04.2
#[test]
fn slicer_s_new_stories_are_told_from_the_seed_and_not_from_a_tag_of_its_name() -> TestResult {
    let dir = planning_copy()?;
    commit_all(dir.path())?;
    git(dir.path(), &["tag", "origin/HEAD"])?;
    let got = failures(&slicer_brief(dir.path()), Path::new("."))?;
    assert!(
        got.iter()
            .any(|f| f.contains("story-new-a.md") && f.contains("no key")),
        "{got:?}"
    );
    Ok(())
}
