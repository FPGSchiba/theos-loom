//! The run driver (spec §5.4) with the local launcher, the scripted fake `claude`, local bare
//! remotes, the fake `gh`, a throwaway PostgreSQL and the test stand-in. Linux, like the socket.
#![cfg(unix)]
// Test code throughout.
#![cfg(test)]

mod support;
#[path = "driver/world.rs"]
mod world;

use std::sync::Arc;
use std::time::Duration;

use loom::driver::{DriverError, Settled};
use loom::inspect::head_ref;
use loom::verdict::Check;
use loom_core::decider::{
    ApprovalCall, BoxFuture, Decider, DeciderContext, DeciderError, IntakeVerdict, SlicingPr,
    SlicingVerdict,
};
use loom_core::fault::Place;
use loom_core::kit::{
    AskDecider, BRIEF_FORMAT, DECIDER_TOOL, DecidedBy, DeciderReply, Outcome, Role,
};
use loom_core::run::{RunEvent, StopCause};
use loom_core::state::{ItemKind, ItemRef};
use loom_run::capture::LocalCapturer;
use loom_run::prices::PriceBook;
use loom_store::StoreError;
use serde_json::json;
use support::stand_in::StandIn;
use world::{BARE_KIT, Broken, EPIC, Ran, Res, Rig, STORY, failing, git};

/// The refiner's run, to its end; the rig, the run's result and what the fake `claude` reported.
async fn refined(rig: &Rig) -> Res<Ran> {
    let result = rig
        .run(rig.world.plan(Role::Refiner, 1, Vec::new()))
        .await?;
    assert!(
        result.passed(),
        "{:?} {:?}
{}",
        result.cause,
        result.report,
        rig.stderr(result.run).await?
    );
    Ok(result)
}

#[tokio::test]
async fn a_refiner_run_is_started_with_its_brief_its_planning_copy_and_its_tools() -> Res<()> {
    let rig = Rig::new().await?;

    let result = refined(&rig).await?;

    let run = result.run;
    assert_eq!(result.cause, StopCause::Completed);
    assert!(!result.escalated);
    // The brief is format 2 and names the run, its story's runs and the planning copy.
    let brief = &result.brief;
    assert_eq!(
        (brief.format, brief.role, brief.run_id),
        (BRIEF_FORMAT, Role::Refiner, run)
    );
    assert_eq!(brief.story_runs, [run]);
    assert_eq!(brief.decider_tool, DECIDER_TOOL);
    // What the CLI was started with.
    let report = rig.report()?;
    let args = report["args"].as_array().expect("args");
    let value_of = |flag: &str| {
        let at = args
            .iter()
            .position(|a| a == flag)
            .expect("the flag is given");
        args[at + 1].as_str().expect("a value").to_owned()
    };
    assert_eq!(
        value_of("--disallowedTools"),
        "AskUserQuestion,EnterPlanMode,ExitPlanMode"
    );
    let mcp: serde_json::Value = serde_json::from_str(&value_of("--mcp-config"))?;
    assert_eq!(
        mcp["mcpServers"]["loom"]["command"],
        env!("CARGO_BIN_EXE_loom")
    );
    assert_eq!(mcp["mcpServers"]["loom"]["args"][0], "kit");
    assert_eq!(mcp["mcpServers"]["loom"]["args"][1], "decider");
    assert_eq!(report["env"]["LOOM_ROLE"], "refiner");
    let dir = rig.world.data.join("runs").join(run.to_string());
    assert_eq!(
        report["env"]["LOOM_BRIEF"],
        dir.join("brief.json").display().to_string()
    );
    assert_eq!(
        report["prompt"],
        format!("Your role: refiner. Your item: {STORY}.")
    );
    // The refiner's planning copy: its story and its epic, not the other stories.
    let files: Vec<&str> = report["plan_files"]
        .as_array()
        .expect("plan_files")
        .iter()
        .filter_map(|f| f.as_str())
        .collect();
    let tickets = "components/web/initiative-shop/tickets/epic-cart";
    assert!(
        files.contains(&format!("{tickets}/tickets/story-add.md").as_str()),
        "{files:?}"
    );
    assert!(
        files.contains(&format!("{tickets}/epic-cart.md").as_str()),
        "{files:?}"
    );
    assert!(
        !files.iter().any(|f| f.ends_with("story-remove.md")),
        "{files:?}"
    );
    rig.finish().await
}

#[tokio::test]
async fn a_refiner_run_is_recorded_with_its_inputs_events_calls_and_verdict() -> Res<()> {
    let rig = Rig::new().await?;

    let result = refined(&rig).await?;

    let run = result.run;
    let dir = rig.world.data.join("runs").join(run.to_string());
    // What was stored: the run, its inputs, its end with the verdict, its events and its calls.
    let row = rig.runs.get(run).await?.expect("the run is recorded");
    assert_eq!(
        row.inputs.prompt,
        format!("Your role: refiner. Your item: {STORY}.")
    );
    assert_eq!(row.inputs.brief.run_id, run);
    let hashed: Vec<&str> = row
        .inputs
        .mounts
        .iter()
        .map(|(path, _)| path.as_str())
        .collect();
    assert_eq!(hashed, ["/loom/brief.json", "/plan"]);
    assert!(row.inputs.mounts.iter().all(|(_, hash)| hash.len() == 64));
    assert_eq!(row.stop_cause, Some(StopCause::Completed));
    assert_eq!(row.kit_version, "1.0.0");
    assert_eq!(row.cli_version.as_deref(), Some("9.9.9 (Fake)"));
    assert_eq!(row.head_commit, result.head);
    assert_eq!(row.attempt, 1);
    let stored = row.verdict.expect("the verdict is stored");
    assert_eq!(stored["failures"], json!([]));
    let events = rig.runs.events(run).await?;
    assert!(
        matches!(events.first(), Some(RunEvent::Kit { .. })),
        "{events:?}"
    );
    assert!(events.iter().any(|e| matches!(e, RunEvent::Init { .. })));
    assert!(matches!(
        events.last(),
        Some(RunEvent::RunEnded {
            cause: StopCause::Completed
        })
    ));
    let calls = rig.runs.calls(run).await?;
    assert_eq!(calls.len(), 3, "a question and two approvals");
    // Each approval carries the hash Loom computed of the document it was handed.
    assert!(calls.iter().all(|c| c.reply.is_some()));
    assert_eq!(
        calls.iter().filter(|c| c.document_sha256.is_some()).count(),
        2
    );
    // The commit-msg hook named the story and the run on every commit (read from the capture).
    let captured = rig.captured(run).await?.expect("the run is captured");
    let range = format!("{}..{}", row.base_commit, head_ref(run));
    let log = git(captured.repo().path(), &["log", "--format=%B", &range])?;
    assert!(log.contains(&format!("Loom-Story: {STORY}")), "{log}");
    assert_eq!(log.matches(&format!("Loom-Run: {run}")).count(), 2, "{log}");
    // The socket, the planning copy and the clone are gone once the run is captured: nothing on
    // the host reads the clone after its capture. The capture stays until it is discarded.
    assert!(!dir.join("decider.sock").exists());
    assert!(!dir.join("plan").exists());
    assert!(
        !dir.exists(),
        "the run directory is removed after the capture"
    );
    rig.discard(run).await?;
    assert!(rig.captured(run).await?.is_none());
    rig.finish().await
}

// The run's head is the capture's: the manifest's, checked against the run's ref in Loom's
// inspection repository. The capture lives until the run is discarded, then its folder and refs go.
// AC: TU-05.2
#[tokio::test]
async fn a_run_is_captured_its_head_is_the_manifests_and_discard_removes_the_capture() -> Res<()> {
    // The clone is kept here (`keep_run_dirs`), so the test can read its real HEAD.
    let rig = Rig::with(keep_run_dirs, |gh| gh, Arc::new(StandIn::default())).await?;

    let result = refined(&rig).await?;

    let run = result.run;
    let captured = rig.captured(run).await?.expect("the run is captured");
    let head = git(&clone_of(&rig, run), &["rev-parse", "HEAD"])?;
    assert_eq!(captured.refs().head, head);
    assert_eq!(captured.capture().manifest.head, head);
    assert_eq!(result.head.as_deref(), Some(head.as_str()));
    let row = rig.runs.get(run).await?.expect("recorded");
    assert_eq!(row.head_commit.as_deref(), Some(head.as_str()));
    let folder = rig.world.data.join("captures").join(run.to_string());
    assert!(folder.join("run.bundle").is_file());
    let refs = |what: &str| {
        git(
            captured.repo().path(),
            &["for-each-ref", &format!("refs/runs/{run}/"), what],
        )
    };
    // Its head, its snapshot and its pinned base.
    assert_eq!(refs("--format=%(refname)")?.lines().count(), 3);

    rig.discard(run).await?;

    assert!(!folder.exists(), "the capture folder is removed");
    assert_eq!(
        refs("--format=%(refname)")?,
        "",
        "the run's refs are dropped"
    );
    assert!(rig.captured(run).await?.is_none());
    rig.finish().await
}

// A run that completed but whose clone cannot be captured is the worker's failure: failed with
// `capture: <what>`, no head, nothing left of the capture.
// AC: TU-05.4
#[tokio::test]
async fn a_capture_that_fails_fails_the_run_with_the_capture_as_its_cause() -> Res<()> {
    let rig = Rig::new().await?;
    rig.script(&json!({"break_clone_first": {"refiner": 1}}))?;

    let result = rig
        .run(rig.world.plan(Role::Refiner, 1, Vec::new()))
        .await?;

    assert_eq!(result.cause, StopCause::Failed { exit_code: None });
    assert!(!result.passed() && result.head.is_none());
    let report = result
        .report
        .as_ref()
        .expect("a report that names the capture");
    assert_eq!(report.failures.len(), 1, "{report:?}");
    assert_eq!(report.failures[0].check, Check::Capture);
    assert!(
        report.failures[0].what.starts_with("capture: "),
        "{report:?}"
    );
    let row = rig.runs.get(result.run).await?.expect("recorded");
    assert_eq!(row.stop_cause, Some(StopCause::Failed { exit_code: None }));
    assert_eq!(row.head_commit, None);
    assert_eq!(row.verdict, Some(serde_json::to_value(report)?));
    assert!(row.interrupted_at.is_none(), "it counts as a failure");
    assert!(rig.captured(result.run).await?.is_none());
    assert!(
        !rig.world
            .data
            .join("captures")
            .join(result.run.to_string())
            .exists()
    );
    assert_eq!(rig.runs.open().await?.len(), 0);
    rig.finish().await
}

// A run that ended another way keeps its cause when its capture fails: nothing is captured, and
// the run has no head commit and no verdict of the capture's.
// AC: TU-05.4
#[tokio::test]
async fn a_capture_that_fails_after_a_failed_run_leaves_its_cause_alone() -> Res<()> {
    let rig = Rig::new().await?;
    rig.script(&json!({
        "break_clone_first": {"refiner": 1},
        "fail_after_first": {"refiner": 1},
    }))?;

    let result = rig
        .run(rig.world.plan(Role::Refiner, 1, Vec::new()))
        .await?;

    assert_eq!(result.cause, StopCause::Failed { exit_code: Some(1) });
    assert!(result.report.is_none() && result.head.is_none());
    assert!(rig.captured(result.run).await?.is_none());
    rig.finish().await
}

/// A capturer whose command prints a NUL to its stderr and fails.
fn refusing_capturer(dir: &std::path::Path) -> Res<LocalCapturer> {
    use std::os::unix::fs::PermissionsExt;
    let program = dir.join("refuses");
    let script = "#!/bin/sh\n{ printf no; head -c 1 /dev/zero; printf clone; } >&2\nexit 1\n";
    std::fs::write(&program, script)?;
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755))?;
    Ok(LocalCapturer::new(program))
}

// PostgreSQL stores no NUL. A worker that writes one, wherever it is kept or quoted, is settled in
// one pass like any other, and not asked for again for ever.
// AC: TU-05.4
#[tokio::test]
async fn a_nul_from_a_worker_is_stored_with_its_run() -> Res<()> {
    const STORED: &str = "\u{fffd}";
    for (template, at, passes) in [("task-reviewer", "\0", true), ("\0", "now", false)] {
        let rig = Rig::new().await?;
        let refiner = refined(&rig).await?;
        push_refined(&rig, refiner.run).await?;
        let plan = rig.world.plan(Role::Implementer, 1, vec![refiner.run]);
        let run = rig.driver.run(plan.clone()).await?.run;
        let log = clone_of(&rig, run).join(".git/loom/dispatches.jsonl");
        let line = json!({"role": "implementer", "template": template, "allowed": true, "at": at});
        let whole = format!("{}{line}\n", std::fs::read_to_string(&log)?);
        std::fs::write(&log, whole)?;
        let row = rig.recorded(run).await?;

        let settled = rig.driver.settle(&row).await?;

        let row = rig.recorded(run).await?;
        assert!(
            matches!(&settled, Settled::Judged(r) if r.passed() == passes),
            "{settled:?}"
        );
        let stored = if passes { row.build_log } else { row.verdict };
        let stored = stored.ok_or("nothing is stored")?.to_string();
        assert!(stored.contains(STORED), "{stored}");
        rig.finish().await?;
    }

    let tmp = tempfile::tempdir()?;
    let rig = Rig::capturing(
        |c| c,
        |gh| gh,
        Arc::new(StandIn::default()),
        Arc::new(refusing_capturer(tmp.path())?),
        loom_run::capture::CaptureLimits::default(),
    )
    .await?;
    let result = rig
        .run(rig.world.plan(Role::Refiner, 1, Vec::new()))
        .await?;
    assert_eq!(result.cause, StopCause::Failed { exit_code: None });
    let report = result.report.ok_or("no verdict")?;
    let what = &report.failures[0].what;
    assert!(what.contains(&format!("no{STORED}clone")), "{what}");
    rig.finish().await
}

// A host that cannot capture says nothing of the worker: the run keeps its end and its clone, and is
// captured once the host works again.
// AC: TU-05.4
#[tokio::test]
async fn a_capture_that_fails_on_loom_s_side_is_a_fault_and_is_made_again() -> Res<()> {
    let rig = Rig::capturing(
        |c| c,
        |gh| gh,
        Arc::new(StandIn::default()),
        Arc::new(Broken::for_tries(2)),
        loom_run::capture::CaptureLimits::default(),
    )
    .await?;
    let plan = rig.world.plan(Role::Refiner, 1, Vec::new());

    let run = rig.driver.run(plan.clone()).await?.run;

    for _ in 0..2 {
        let row = rig.recorded(run).await?;
        let fault = rig.driver.settle(&row).await;
        assert!(
            matches!(&fault, Err(DriverError::Settle(f))
                if f.place == Place::Host && f.what.contains("capture: ") && f.what.contains("rootless")),
            "{fault:?}"
        );
        let row = rig.recorded(run).await?;
        assert_eq!(row.stop_cause, Some(StopCause::Completed));
        assert!(row.captured_at.is_none() && row.closed_at.is_none() && row.verdict.is_none());
        assert!(row.interrupted_at.is_none(), "{row:?}");
        assert!(clone_of(&rig, run).is_dir(), "its clone stays");
    }
    let row = rig.recorded(run).await?;
    let settled = rig.driver.settle(&row).await?;
    assert!(
        matches!(&settled, Settled::Judged(report) if report.passed()),
        "{settled:?}"
    );
    let row = rig.recorded(run).await?;
    assert!(row.captured_at.is_some() && row.closed_at.is_none());
    assert!(!clone_of(&rig, run).exists(), "the capture has all of it");
    rig.finish().await
}

// Every stage is in the record, the clone, the capture folder and the inspection repository: each
// settle here is another process's. A capture that was cut off after the folder was made, or after
// the bundle was fetched, is made afresh.
// AC: TU-05.4
#[tokio::test]
async fn a_settle_that_was_cut_off_is_made_again_by_another_process() -> Res<()> {
    let limits = loom_run::capture::CaptureLimits::default;
    let mut rig = Rig::new().await?;
    let plan = rig.world.plan(Role::Refiner, 1, Vec::new());
    let run = rig.driver.run(plan.clone()).await?.run;
    let folder = rig.world.data.join("captures").join(run.to_string());

    // After the folder was made.
    std::fs::create_dir_all(folder.join("logs"))?;
    std::fs::write(folder.join("run.bundle"), "half of a bundle")?;
    rig.restart(limits());
    let row = rig.recorded(run).await?;
    let first = rig.driver.settle(&row).await?;
    assert!(
        matches!(&first, Settled::Judged(r) if r.passed()),
        "{first:?}"
    );
    let captured = rig.captured(run).await?.expect("captured");

    // After the bundle was fetched, before that was stored: the refs are there, and the clone is.
    let rig_two = Rig::new().await?;
    let other = rig_two
        .driver
        .run(rig_two.world.plan(Role::Refiner, 1, vec![]))
        .await?;
    let mut rig_two = rig_two;
    let row = rig_two.recorded(other.run).await?;
    let inspection = rig_two.driver.inspection("shop/web").await?;
    for name in ["head", "snapshot"] {
        let reference = format!("refs/runs/{}/{name}", other.run);
        git(
            inspection.path(),
            &["update-ref", &reference, &row.base_commit],
        )?;
    }
    rig_two.restart(limits());
    let second = rig_two.driver.settle(&row).await?;
    assert!(
        matches!(&second, Settled::Judged(r) if r.passed()),
        "{second:?}"
    );
    rig_two.finish().await?;

    // After it was stored: the capture is opened again, and not made again.
    let made = std::fs::metadata(folder.join("run.bundle"))?.modified()?;
    rig.restart(limits());
    let row = rig.recorded(run).await?;
    let again = rig.driver.settle(&row).await?;
    assert!(
        matches!(&again, Settled::Judged(r) if r.passed()),
        "{again:?}"
    );
    assert_eq!(
        std::fs::metadata(folder.join("run.bundle"))?.modified()?,
        made
    );
    let same = rig.captured(run).await?.expect("captured");
    assert_eq!(same.refs(), captured.refs());
    rig.finish().await
}

// The capture needs the run's base and nothing of the mirror; when Loom's own repository is gone too,
// GitHub has the base and the capture folder the rest.
// AC: TU-05.4
#[tokio::test]
async fn a_run_is_settled_without_the_mirror_and_without_the_inspection_repository() -> Res<()> {
    let rig = Rig::new().await?;
    let plan = rig.world.plan(Role::Refiner, 1, Vec::new());
    let run = rig.driver.run(plan.clone()).await?.run;
    std::fs::remove_dir_all(rig.world.data.join("mirrors"))?;

    let row = rig.recorded(run).await?;
    let settled = rig.driver.settle(&row).await?;

    assert!(
        matches!(&settled, Settled::Judged(r) if r.passed()),
        "{settled:?}"
    );
    let refs = rig.captured(run).await?.expect("captured").refs().clone();
    // The capture is opened again from its folder alone.
    std::fs::remove_dir_all(rig.world.data.join("inspect"))?;
    let back = rig.captured(run).await?.expect("its folder has it");
    assert_eq!(back.refs(), &refs);

    // The same before the capture was made.
    let second = rig.driver.run(plan.clone()).await?.run;
    std::fs::remove_dir_all(rig.world.data.join("mirrors"))?;
    std::fs::remove_dir_all(rig.world.data.join("inspect"))?;
    // While the remote is away the base can't be fetched: that is the repository's fault.
    let away = rig.world.file("component-away.git");
    std::fs::rename(&rig.world.component, &away)?;
    let row = rig.recorded(second).await?;
    let fault = rig.driver.settle(&row).await;
    let repository = Place::Repository {
        repo: "shop/web".to_owned(),
    };
    assert!(
        matches!(&fault, Err(DriverError::Settle(f)) if f.place == repository),
        "{fault:?}"
    );
    std::fs::rename(&away, &rig.world.component)?;
    let settled = rig.driver.settle(&row).await?;
    assert!(
        matches!(&settled, Settled::Judged(r) if r.passed()),
        "{settled:?}"
    );
    rig.finish().await
}

/// Takes the object `id` out of the repository at `repo`, as a disk loses it. What the fetches packed
/// is unpacked first, so that only the one goes.
fn lose_object(repo: &std::path::Path, id: &str) -> Res<()> {
    let aside = tempfile::tempdir()?;
    for entry in std::fs::read_dir(repo.join("objects/pack"))? {
        let entry = entry?;
        let away = aside.path().join(entry.file_name());
        std::fs::copy(entry.path(), &away)?;
        std::fs::remove_file(entry.path())?;
        if away.extension().is_some_and(|e| e == "pack") {
            let unpacked = std::process::Command::new("git")
                .arg("--git-dir")
                .arg(repo)
                .args(["unpack-objects", "-q"])
                .stdin(std::fs::File::open(&away)?)
                .status()?;
            assert!(unpacked.success());
        }
    }
    let (dir, file) = id.split_at(2);
    std::fs::remove_file(repo.join("objects").join(dir).join(file))?;
    Ok(())
}

// Loom's own repository lost the base commit: it is fetched again, and the worker, whose bundle needs
// it, is not at fault.
// AC: TU-05.4
#[tokio::test]
async fn a_pinned_base_that_the_disk_lost_costs_the_run_nothing() -> Res<()> {
    let rig = Rig::new().await?;
    let plan = rig.world.plan(Role::Refiner, 1, Vec::new());
    let run = rig.driver.run(plan.clone()).await?.run;
    let row = rig.recorded(run).await?;
    let inspection = rig.driver.inspection("shop/web").await?;
    lose_object(inspection.path(), &row.base_commit)?;

    let settled = rig.driver.settle(&row).await?;

    assert!(
        matches!(&settled, Settled::Judged(r) if r.passed()),
        "{settled:?}"
    );
    let row = rig.recorded(run).await?;
    assert_eq!(row.stop_cause, Some(StopCause::Completed));
    rig.finish().await
}

// Its repository lost its head and takes no objects: a good capture is not damaged by that. It is
// opened again once the repository works.
// AC: TU-05.4
#[tokio::test]
async fn a_repository_that_cannot_take_a_capture_again_does_not_drop_it() -> Res<()> {
    let rig = Rig::new().await?;
    let run = refined(&rig).await?.run;
    let inspection = rig.driver.inspection("shop/web").await?;
    let repo = inspection.path();
    let row = rig.recorded(run).await?;
    let head = row.head_commit.clone().ok_or("no head")?;
    lose_object(repo, &head)?;
    for name in ["head", "snapshot"] {
        let reference = format!("refs/runs/{run}/{name}");
        git(repo, &["update-ref", "-d", &reference])?;
    }
    let packs = repo.join("objects/pack");
    std::fs::remove_dir(&packs)?;
    std::fs::write(&packs, "")?;

    let fault = rig.driver.settle(&row).await;

    let repository = Place::Repository {
        repo: "shop/web".to_owned(),
    };
    assert!(
        matches!(&fault, Err(DriverError::Settle(f)) if f.place == repository),
        "{fault:?}"
    );
    let row = rig.recorded(run).await?;
    assert!(row.interrupted_at.is_none() && row.closed_at.is_none());
    std::fs::remove_file(&packs)?;
    std::fs::create_dir(&packs)?;
    let settled = rig.driver.settle(&row).await?;
    assert!(
        matches!(&settled, Settled::Judged(r) if r.passed()),
        "{settled:?}"
    );
    rig.finish().await
}

// The disk lost the run's work, before it was captured or after: nothing is left to judge, and it was
// not the worker's doing.
// AC: TU-05.4
#[tokio::test]
async fn a_run_whose_clone_and_capture_are_gone_is_interrupted_and_closed() -> Res<()> {
    let rig = Rig::new().await?;
    let plan = rig.world.plan(Role::Refiner, 1, Vec::new());
    for settle_first in [false, true] {
        let run = if settle_first {
            rig.run(plan.clone()).await?.run
        } else {
            rig.driver.run(plan.clone()).await?.run
        };
        rig.lose(run);
        let row = rig.recorded(run).await?;

        let settled = rig.driver.settle(&row).await?;

        assert!(matches!(settled, Settled::NoCheckpoint), "{settled:?}");
        let row = rig.recorded(run).await?;
        assert!(row.interrupted_at.is_some() && row.closed_at.is_some());
        assert_eq!(row.stop_cause, Some(StopCause::Completed), "its end stays");
    }
    rig.finish().await
}

// A capture folder that the disk damaged is made again from the clone when that is still there, and is
// gone otherwise. Behind its header only the digest tells a damaged bundle from a broken repository.
// AC: TU-05.4
#[tokio::test]
async fn a_damaged_capture_is_made_again_while_the_clone_is_there() -> Res<()> {
    let rig = Rig::with(keep_run_dirs, |gh| gh, Arc::new(StandIn::default())).await?;
    let run = refined(&rig).await?.run;
    let folder = rig.world.data.join("captures").join(run.to_string());
    let damage_bundle = || -> Res<()> {
        let path = folder.join("run.bundle");
        let mut bytes = std::fs::read(&path)?;
        *bytes.last_mut().ok_or("an empty bundle")? ^= 1;
        std::fs::write(&path, bytes)?;
        // The refs are gone too, so the folder is read for them.
        Ok(std::fs::remove_dir_all(rig.world.data.join("inspect"))?)
    };
    for bundle_only in [false, true] {
        if bundle_only {
            damage_bundle()?;
        } else {
            std::fs::write(folder.join("capture.json"), "{")?;
        }
        assert!(rig.captured(run).await?.is_none());
        let row = rig.recorded(run).await?;
        let settled = rig.driver.settle(&row).await?;
        assert!(
            matches!(&settled, Settled::Judged(r) if r.passed()),
            "{settled:?}"
        );
        assert!(rig.captured(run).await?.is_some());
    }

    damage_bundle()?;
    std::fs::remove_dir_all(clone_of(&rig, run))?;
    let settled = rig.driver.settle(&rig.recorded(run).await?).await?;
    assert!(matches!(settled, Settled::NoCheckpoint), "{settled:?}");
    let row = rig.recorded(run).await?;
    assert!(row.interrupted_at.is_some() && row.closed_at.is_some());
    rig.finish().await
}

// The database is away when the worker ends. The run stays one this process works on for as long as that
// takes (spec P05 §11.7). When the driver stops before it is over, the record stays open, for whoever
// ends it, and the work is all there.
// AC: TU-05.4
#[tokio::test]
async fn an_end_that_cannot_be_stored_is_tried_again_and_a_stop_loses_nothing() -> Res<()> {
    let rig = Rig::new().await?;
    for sql in [
        "create function no_end() returns trigger language plpgsql as $$ begin \
         raise exception 'the database is away'; end $$",
        "create trigger no_end before update on runs for each row \
         when (new.ended_at is not null) execute function no_end()",
    ] {
        sqlx::query(sql).execute(rig.db.pool()).await?;
    }

    let run = rig.driver.run(rig.world.plan(Role::Refiner, 1, Vec::new()));
    let watching = async {
        // The worker writes its report when it is done, and then its end is refused again and again.
        let report = rig.world.file("report.json");
        for _ in 0..1200 {
            if report.exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(report.exists(), "the worker did not get to its end");
        tokio::time::sleep(Duration::from_secs(1)).await;
        let here = rig.driver.running();
        rig.driver.stop();
        here
    };
    let (ended, here) = tokio::join!(run, watching);

    let error = ended.expect_err("the end is not stored");
    assert!(matches!(error, DriverError::Store(_)), "{error}");
    let open = rig.runs.open().await?;
    assert_eq!(open.len(), 1);
    assert!(here.contains(&open[0].id), "its slot is taken");
    assert_eq!(rig.driver.running().len(), 0);
    assert!(open[0].closed_at.is_none());
    assert!(clone_of(&rig, open[0].id).join(".git").is_dir());
    rig.finish().await
}

// What an implementer had done when Loom ended it is captured, its dispatch log with it, and the run
// is no failure of its own. Nothing of a refiner is kept.
// AC: TU-05.4
#[tokio::test]
async fn an_implementer_that_loom_ended_is_captured_and_closed() -> Res<()> {
    let rig = Rig::new().await?;
    let refiner = refined(&rig).await?;
    push_refined(&rig, refiner.run).await?;
    let plan = rig.world.plan(Role::Implementer, 1, vec![refiner.run]);
    for broken in [false, true] {
        let tries = if broken { 2 } else { 0 };
        // It had not pushed yet.
        rig.script(&json!({
            "break_clone_first": {"implementer": tries},
            "skip": ["push", "pr"],
        }))?;
        let run = rig.driver.run(plan.clone()).await?.run;
        // As a crash leaves it, and the next start's recovery ends it.
        rig.runs.interrupt(run).await?;
        let row = rig.recorded(run).await?;

        let settled = rig.driver.settle(&row).await?;

        let row = rig.recorded(run).await?;
        assert!(row.closed_at.is_some() && row.verdict.is_none(), "{row:?}");
        assert_eq!(row.stop_cause, Some(StopCause::Completed));
        assert!(!clone_of(&rig, run).exists());
        let log = row.build_log.as_ref().and_then(|log| log.as_array());
        if broken {
            assert!(matches!(settled, Settled::NoCheckpoint), "{settled:?}");
            assert!(row.captured_at.is_none() && log.is_none());
        } else {
            assert!(matches!(settled, Settled::Kept), "{settled:?}");
            assert!(row.head_commit.is_some());
            assert_eq!(log.map(Vec::len), Some(2), "its two subagents");
        }
    }
    rig.finish().await
}

/// The last lines of a run that the plan's limit ended, and of one that an outage of the API did.
fn limited() -> serde_json::Value {
    json!([{"type": "rate_limit_event", "rate_limit_info": {
        "status": "rejected", "resetsAt": 1, "rateLimitType": "five_hour"
    }}])
}
fn away() -> serde_json::Value {
    json!([
        {"type": "system", "subtype": "api_retry", "attempt": 10, "error_status": 529,
         "error": "overloaded_error"},
        {"type": "result", "subtype": "error_during_execution", "is_error": true, "result": "away"},
    ])
}

// The same for the ends that Loom itself gives a run, with and without a clone that can be captured.
// AC: TU-05.4
#[tokio::test]
async fn an_implementer_that_a_limit_an_outage_or_a_stop_ended_keeps_its_cause() -> Res<()> {
    for (end, detached) in [
        ("limit", false),
        ("limit", true),
        ("outage", false),
        ("outage", true),
        ("stop", false),
        ("stop", true),
    ] {
        let rig = Rig::new().await?;
        let refiner = refined(&rig).await?;
        push_refined(&rig, refiner.run).await?;
        let plan = rig.world.plan(Role::Implementer, 1, vec![refiner.run]);
        rig.script(&match end {
            "limit" => json!({"skip": ["push", "pr"], "last_lines": limited()}),
            "outage" => json!({"skip": ["push", "pr"], "last_lines": away()}),
            _ => json!({"hang": true}),
        })?;
        let hanging = rig.world.file("script.json.hanging");
        let stop = async {
            while end == "stop" && !hanging.exists() {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
            if end == "stop" {
                rig.driver.stop();
            }
        };
        let (ended, ()) = tokio::join!(rig.driver.run(plan.clone()), stop);
        let ended = ended?;
        let run = ended.run;
        assert!(
            match end {
                "limit" => matches!(ended.cause, StopCause::RateLimited { .. }),
                "outage" => matches!(&ended.cause, StopCause::Loom { fault, worked: true }
                    if fault.place == Place::Claude),
                _ => ended.cause == StopCause::Cancelled,
            },
            "{end}: {:?}",
            ended.cause
        );
        if detached {
            git(&clone_of(&rig, run), &["checkout", "-q", "--detach"])?;
        }
        let row = rig.recorded(run).await?;
        assert!(row.closed_at.is_none(), "{end}");

        let settled = rig.driver.settle(&row).await?;

        let row = rig.recorded(run).await?;
        assert_eq!(row.stop_cause, Some(ended.cause), "{end}");
        assert!(row.closed_at.is_some() && row.verdict.is_none(), "{row:?}");
        assert!(row.interrupted_at.is_none(), "{row:?}");
        assert!(!clone_of(&rig, run).exists());
        if detached {
            assert!(matches!(settled, Settled::NoCheckpoint), "{settled:?}");
        } else {
            assert!(matches!(settled, Settled::Kept), "{settled:?}");
        }
        assert_eq!(row.head_commit.is_some(), !detached, "{end}");
        rig.finish().await?;
    }
    Ok(())
}

// A run that needs nothing more is closed when it ends, and nothing of it stays; the clone of every
// other one waits.
// AC: TU-05.4
#[tokio::test]
async fn a_run_is_closed_at_its_end_unless_it_is_to_be_settled() -> Res<()> {
    let rig = Rig::new().await?;
    let closed = async |run| -> Res<bool> {
        let row = rig.recorded(run).await?;
        assert!(row.ended_at.is_some());
        let there = clone_of(&rig, run).exists();
        assert_eq!(there, row.closed_at.is_none(), "{row:?}");
        Ok(row.closed_at.is_some())
    };
    let done = rig
        .driver
        .run(rig.world.plan(Role::Refiner, 1, vec![]))
        .await?;
    assert_eq!(done.cause, StopCause::Completed);
    assert!(!closed(done.run).await?);
    rig.script(&failing())?;
    for plan in [
        rig.world.plan(Role::Refiner, 1, vec![]),
        rig.world.plan(Role::Implementer, 1, vec![]),
        rig.world.slicing_plan(),
    ] {
        let failed = rig.driver.run(plan).await?;
        assert!(closed(failed.run).await?, "its worker failed it");
    }
    // The server stops: a refiner starts again, an implementer's work is kept first.
    for (role, over) in [(Role::Refiner, true), (Role::Implementer, false)] {
        let rig = Rig::new().await?;
        rig.script(&json!({"hang": true}))?;
        let hanging = rig.world.file("script.json.hanging");
        let stop = async {
            while !hanging.exists() {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
            rig.driver.stop();
        };
        let (ended, ()) = tokio::join!(rig.driver.run(rig.world.plan(role, 1, vec![])), stop);
        let ended = ended?;
        assert_eq!(ended.cause, StopCause::Cancelled);
        let row = rig.recorded(ended.run).await?;
        assert_eq!(row.closed_at.is_some(), over, "{role}");
        assert_eq!(clone_of(&rig, ended.run).exists(), !over, "{role}");
        rig.finish().await?;
    }
    rig.finish().await
}

// R4 reads the captured commits: an implementer without tagged tests fails R4 on the data the
// capture brought.
// AC: TU-05.2
#[tokio::test]
async fn an_implementer_without_tests_fails_r4_on_the_captured_commits() -> Res<()> {
    let rig = Rig::new().await?;
    let refiner = refined(&rig).await?;
    push_refined(&rig, refiner.run).await?;
    rig.script(&json!({"skip": ["tests", "commit"]}))?;

    let result = rig
        .run(rig.world.plan(Role::Implementer, 1, vec![refiner.run]))
        .await?;

    let report = result.report.expect("a verdict");
    assert!(
        report.failures.iter().any(|f| f.check == Check::R4),
        "{report:?}"
    );
    rig.finish().await
}

#[tokio::test]
async fn a_failed_run_is_ended_with_its_cause_and_has_no_verdict() -> Res<()> {
    let rig = Rig::new().await?;
    rig.script(&failing())?;

    let result = rig
        .run(rig.world.plan(Role::Refiner, 1, Vec::new()))
        .await?;

    assert_eq!(result.cause, StopCause::Failed { exit_code: Some(1) });
    assert!(result.report.is_none() && !result.passed());
    let row = rig.runs.get(result.run).await?.expect("recorded");
    assert_eq!(
        row.stop_cause,
        Some(StopCause::Failed { exit_code: Some(1) })
    );
    assert!(row.verdict.is_none() && row.ended_at.is_some());
    assert_eq!(rig.runs.calls(result.run).await?.len(), 0);
    assert_eq!(rig.runs.open().await?.len(), 0);
    rig.finish().await
}

#[tokio::test]
async fn a_refiner_that_skips_an_approval_fails_its_verdict() -> Res<()> {
    let rig = Rig::new().await?;
    rig.script(&json!({"skip": ["plan_approval"]}))?;

    let result = rig
        .run(rig.world.plan(Role::Refiner, 1, Vec::new()))
        .await?;

    let report = result.report.expect("a completed run has a verdict");
    assert!(!report.passed());
    assert!(
        report.failures.iter().any(|f| f.check == Check::Approvals),
        "{report:?}"
    );
    let stored = rig
        .runs
        .get(result.run)
        .await?
        .expect("recorded")
        .verdict
        .expect("stored");
    assert_ne!(stored["failures"], json!([]));
    rig.finish().await
}

// AC: TU-05.5
#[tokio::test]
async fn an_implementer_run_holds_nothing_of_the_refiners_run() -> Res<()> {
    let rig = Rig::new().await?;
    let refiner = refined(&rig).await?;
    push_refined(&rig, refiner.run).await?;
    let refiner_row = rig.runs.get(refiner.run).await?.expect("recorded");
    rig.discard(refiner.run).await?;

    let result = rig
        .run(rig.world.plan(Role::Implementer, 1, vec![refiner.run]))
        .await?;

    assert_eq!(result.cause, StopCause::Completed);
    assert!(result.passed(), "{:?}", result.report);
    let row = rig.runs.get(result.run).await?.expect("recorded");
    // The prompt names the role and the story key, and nothing of the refiner's run.
    assert_eq!(
        row.inputs.prompt,
        format!("Your role: implementer. Your item: {STORY}.")
    );
    assert_ne!(row.inputs.prompt, refiner_row.inputs.prompt);
    assert!(!row.inputs.prompt.contains(&refiner.run.to_string()));
    // Its planning copy is the implementer's own selection, hashed apart from the refiner's.
    let plan_hash = |inputs: &loom_store::runs::RunInputs| {
        inputs
            .mounts
            .iter()
            .find(|(path, _)| path == "/plan")
            .map(|(_, hash)| hash.clone())
    };
    assert_ne!(plan_hash(&row.inputs), plan_hash(&refiner_row.inputs));
    let report = rig.report()?;
    let files = report["plan_files"].as_array().expect("plan_files");
    assert!(
        !files
            .iter()
            .any(|f| f.as_str().is_some_and(|f| f.ends_with("epic-cart.md")))
    );
    // Its brief lists the story's runs, which is all it knows of the refiner's.
    assert_eq!(row.inputs.brief.story_runs, [refiner.run, result.run]);
    assert_eq!(row.attempt, 1);
    // No decider call of the refiner's run reached it.
    assert_eq!(rig.runs.calls(result.run).await?.len(), 0);
    // The verdict found the pull request through the fake `gh`, which was asked in the clone.
    assert!(
        rig.gh_calls()?
            .iter()
            .any(|argv| argv.starts_with(&["pr".into(), "create".into()]))
    );
    assert!(
        rig.gh_calls()?
            .iter()
            .any(|argv| argv.starts_with(&["pr".into(), "view".into()]))
    );
    rig.finish().await
}

// A pull request into another branch is not the work the story asked for, whatever that branch is.
// AC: TU-05.2
#[tokio::test]
async fn an_implementer_whose_pull_request_goes_into_another_branch_fails_its_verdict() -> Res<()> {
    let rig = Rig::new().await?;
    let refiner = refined(&rig).await?;
    push_refined(&rig, refiner.run).await?;
    git(&rig.world.component, &["branch", "develop", "main"])?;
    rig.script(&serde_json::json!({"base": "develop"}))?;

    let result = rig
        .run(rig.world.plan(Role::Implementer, 1, vec![refiner.run]))
        .await?;

    let report = result.report.expect("a verdict");
    let found: Vec<&str> = report.failures.iter().map(|f| f.what.as_str()).collect();
    assert!(
        matches!(found.as_slice(), [one] if one.contains("`develop`") && one.contains("`main`")),
        "{found:?}"
    );
    rig.finish().await
}

// What came to `main` while the run worked is not the run's, also when it merged it (0041).
// AC: TU-05.2
#[tokio::test]
async fn a_run_that_merged_the_current_main_is_not_judged_for_main_s_own_commits() -> Res<()> {
    let rig = Rig::new().await?;
    let refiner = refined(&rig).await?;
    push_refined(&rig, refiner.run).await?;
    rig.script(&serde_json::json!({"main_moves": true}))?;

    let result = rig
        .run(rig.world.plan(Role::Implementer, 1, vec![refiner.run]))
        .await?;

    assert!(result.passed(), "{:?}", result.report);
    rig.finish().await
}

#[tokio::test]
async fn an_implementer_that_opens_no_pull_request_fails_its_verdict() -> Res<()> {
    let rig = Rig::new().await?;
    let refiner = refined(&rig).await?;
    push_refined(&rig, refiner.run).await?;
    rig.script(&json!({"skip": ["pr"]}))?;

    let result = rig
        .run(rig.world.plan(Role::Implementer, 1, vec![refiner.run]))
        .await?;

    let report = result.report.expect("a verdict");
    assert!(
        report
            .failures
            .iter()
            .any(|f| f.what.contains("no pull request")),
        "{report:?}"
    );
    rig.finish().await
}

#[tokio::test]
async fn a_slicer_run_works_in_a_clone_of_the_planning_repo_and_passes() -> Res<()> {
    let rig = Rig::with(keep_run_dirs, |gh| gh, Arc::new(StandIn::default())).await?;

    let result = rig.run(rig.world.slicing_plan()).await?;
    let work = clone_of(&rig, result.run);

    assert!(result.passed(), "{:?}", result.report);
    // The slicer's clone is the planning repo, on the slicing branch, at the output folder.
    assert_eq!(
        result.brief.output_dir.as_deref(),
        Some(&*work.display().to_string())
    );
    assert_eq!(
        git(&work, &["rev-parse", "--abbrev-ref", "HEAD"])?,
        format!("loom/slice-{EPIC}")
    );
    assert!(
        work.join("_bmad/scripts").is_dir(),
        "the kit's runtime is provisioned"
    );
    let stories = git(&work, &["diff", "--name-only", "origin/main", "HEAD"])?;
    assert_eq!(stories.lines().count(), 2, "{stories}");
    let row = rig.runs.get(result.run).await?.expect("recorded");
    assert_eq!(
        row.inputs.mounts.len(),
        1,
        "a slicer has a brief and no planning copy"
    );
    assert_eq!(result.brief.story_runs, []);
    assert!(!work.join(".git/hooks/commit-msg").exists());
    rig.finish().await
}

// Loom's fault, at its place; the database refused the second after its base was pinned.
// AC: TU-05.4
#[tokio::test]
async fn a_run_that_cannot_be_prepared_is_not_recorded_and_leaves_nothing() -> Res<()> {
    let rig = Rig::new().await?;
    let mut plan = rig.world.plan(Role::Refiner, 1, Vec::new());
    plan.item = ItemRef {
        key: "SH-99".into(),
        ..plan.item
    };

    let error = rig.run(plan).await.expect_err("an unknown story");

    assert!(
        matches!(&error, DriverError::Prepare(fault) if fault.what.contains("brief")),
        "{error}"
    );
    let hook: loom::driver::StartHook =
        Box::new(|run| Box::pin(async move { Err(StoreError::NoSuchRun { run }) }));
    let refused = rig
        .driver
        .run_with(rig.world.plan(Role::Refiner, 1, Vec::new()), Some(hook))
        .await;
    assert!(
        matches!(refused, Err(DriverError::Record { .. })),
        "{refused:?}"
    );
    let inspection = rig.driver.inspection("shop/web").await?;
    assert_eq!(
        git(inspection.path(), &["for-each-ref", "refs/runs/"])?,
        "",
        "no base stays pinned"
    );
    assert_eq!(rig.runs.open().await?.len(), 0);
    assert!(
        !rig.world
            .data
            .join("runs")
            .read_dir()
            .is_ok_and(|mut d| d.next().is_some())
    );
    rig.finish().await
}

#[tokio::test]
async fn a_planning_repo_that_cannot_be_read_stops_the_run_before_it_starts() -> Res<()> {
    let rig = Rig::new().await?;
    let mut plan = rig.world.plan(Role::Refiner, 1, Vec::new());
    plan.planning = loom::poll::PlanningClone::at(rig.world.file("no-such-planning-repo"));

    let error = rig.run(plan).await.expect_err("no planning repo");

    assert!(
        matches!(&error, DriverError::Prepare(fault) if fault.what.contains("planning")),
        "{error}"
    );
    rig.finish().await
}

// Loom's own fault never costs finished work: a GitHub that fails for a moment is asked again.
#[tokio::test]
async fn a_github_that_fails_twice_does_not_cost_the_run_its_verdict() -> Res<()> {
    let rig = Rig::new().await?;
    let refiner = refined(&rig).await?;
    push_refined(&rig, refiner.run).await?;
    rig.fail_views(2)?;

    let result = rig
        .run(rig.world.plan(Role::Implementer, 1, vec![refiner.run]))
        .await?;

    assert!(result.passed(), "{:?}", result.report);
    rig.finish().await
}

// GitHub is away for longer than a moment: the run is captured and waits for its verdict.
// AC: TU-05.4
#[tokio::test]
async fn a_verdict_that_cannot_be_made_is_a_fault_and_the_run_is_judged_later() -> Res<()> {
    let rig = Rig::new().await?;
    let refiner = refined(&rig).await?;
    push_refined(&rig, refiner.run).await?;
    let plan = rig.world.plan(Role::Implementer, 1, vec![refiner.run]);
    let run = rig.driver.run(plan.clone()).await?.run;
    rig.fail_views(1000)?;

    let row = rig.recorded(run).await?;
    let fault = rig.driver.settle(&row).await;

    let repository = Place::Repository {
        repo: "shop/web".to_owned(),
    };
    assert!(
        matches!(&fault, Err(DriverError::Settle(f)) if f.place == repository
            && f.what.starts_with("the verdict could not be made: gh: ")),
        "{fault:?}"
    );
    let row = rig.recorded(run).await?;
    assert_eq!(row.stop_cause, Some(StopCause::Completed));
    assert!(row.captured_at.is_some() && row.verdict.is_none() && row.closed_at.is_none());
    rig.fail_views(0)?;
    let settled = rig.driver.settle(&row).await?;
    assert!(
        matches!(&settled, Settled::Judged(r) if r.passed()),
        "{settled:?}"
    );
    rig.finish().await
}

#[tokio::test]
async fn a_run_whose_decider_calls_cannot_be_read_is_ended_all_the_same() -> Res<()> {
    let rig = Rig::new().await?;
    // Every recorded run gets a stored call that does not read back: `calls` fails at the end.
    sqlx::query(
        "create function corrupt_call() returns trigger language plpgsql as $$ begin \
         insert into decider_calls (run_id, seq, ask, at) \
         values (new.id, 999, '{\"not\": \"an ask\"}'::jsonb, now()); \
         return new; end $$",
    )
    .execute(rig.db.pool())
    .await?;
    sqlx::query(
        "create trigger corrupt_call after insert on runs \
         for each row execute function corrupt_call()",
    )
    .execute(rig.db.pool())
    .await?;

    let error = rig
        .run(rig.world.plan(Role::Refiner, 1, Vec::new()))
        .await
        .expect_err("the calls do not read");

    assert!(matches!(error, DriverError::Store(_)), "{error}");
    // The end was stored before the read, and the run waits for its verdict.
    assert_eq!(rig.runs.open().await?.len(), 0);
    let (verdict,): (Option<serde_json::Value>,) = sqlx::query_as("select verdict from runs")
        .fetch_one(rig.db.pool())
        .await?;
    assert_eq!(verdict, None);
    rig.finish().await
}

/// What `run` says when the run cannot be prepared, for the message that names `part`.
fn prepare_error(error: &DriverError, part: &str) -> bool {
    matches!(error, DriverError::Prepare(fault) if fault.what.contains(part))
}

/// The place a run that cannot be prepared is told to have failed at.
fn prepare_place(error: &DriverError) -> &Place {
    match error {
        DriverError::Prepare(fault) => &fault.place,
        other => panic!("not a preparation fault: {other}"),
    }
}

// AC: TU-05.4
#[tokio::test]
async fn a_slicer_whose_epic_is_unknown_or_whose_kit_has_no_scripts_is_not_started() -> Res<()> {
    let rig = Rig::new().await?;
    let mut unknown = rig.world.slicing_plan();
    unknown.item = ItemRef {
        key: "SH-99".into(),
        ..unknown.item
    };
    let mut bare = rig.world.slicing_plan();
    bare.kit.version = BARE_KIT.into();

    let unknown = rig.run(unknown).await.expect_err("no such epic");
    let bare = rig.run(bare).await.expect_err("nothing to provision");

    assert!(prepare_error(&unknown, "brief"), "{unknown}");
    assert!(prepare_error(&bare, "provision"), "{bare}");
    assert_eq!(
        prepare_place(&unknown),
        &Place::Item {
            kind: ItemKind::Epic,
            key: "SH-99".to_owned()
        }
    );
    assert_eq!(
        prepare_place(&bare),
        &Place::Repository {
            repo: "shop/kit".to_owned()
        }
    );
    assert_eq!(rig.runs.open().await?.len(), 0);
    rig.finish().await
}

// AC: TU-05.4
#[tokio::test]
async fn a_socket_path_that_is_too_long_stops_the_run_before_it_starts() -> Res<()> {
    let rig = Rig::with(
        |mut config| {
            // A Unix socket's path has about a hundred bytes.
            config.data_dir = config.data_dir.join("d".repeat(120));
            config
        },
        |gh| gh,
        Arc::new(StandIn::default()),
    )
    .await?;

    let error = rig
        .run(rig.world.plan(Role::Refiner, 1, Vec::new()))
        .await
        .expect_err("the socket cannot be opened");

    assert!(prepare_error(&error, "socket"), "{error}");
    assert_eq!(prepare_place(&error), &Place::Host);
    assert_eq!(rig.runs.open().await?.len(), 0);
    rig.finish().await
}

// AC: TU-05.4
#[tokio::test]
async fn a_run_whose_clone_cannot_be_made_ends_before_it_is_prepared() -> Res<()> {
    let rig = Rig::new().await?;
    let mut plan = rig.world.plan(Role::Refiner, 1, Vec::new());
    plan.repo_url = rig.world.file("no-such-repo.git").display().to_string();
    let plan_slug = plan.repo_slug.clone();

    let error = rig.run(plan).await.expect_err("no repository");

    assert_eq!(
        prepare_place(&error),
        &Place::Repository { repo: plan_slug },
        "{error}"
    );
    assert_eq!(rig.runs.open().await?.len(), 0);
    // The failed run left no directory of its own.
    let left = std::fs::read_dir(rig.world.data.join("runs")).map_or(0, Iterator::count);
    assert_eq!(left, 0);
    rig.finish().await
}

/// A decider that sends every call to a human.
struct Escalating;

impl Decider for Escalating {
    fn available(&self) -> BoxFuture<'_, Result<(), DeciderError>> {
        Box::pin(async { Ok(()) })
    }

    fn answer<'a>(
        &'a self,
        _: &'a AskDecider,
        _: &'a DeciderContext,
    ) -> BoxFuture<'a, Result<DeciderReply, DeciderError>> {
        Box::pin(async {
            Ok(DeciderReply {
                outcome: Outcome::Escalated,
                answer: "A human decides.".into(),
                reasons: vec![],
                decided_by: DecidedBy::StandIn,
            })
        })
    }

    fn approve<'a>(
        &'a self,
        ask: &'a AskDecider,
        ctx: &'a DeciderContext,
        _: &'a ApprovalCall<'a>,
    ) -> BoxFuture<'a, Result<DeciderReply, DeciderError>> {
        self.answer(ask, ctx)
    }

    fn review_slicing<'a>(
        &'a self,
        _: &'a SlicingPr,
        _: &'a DeciderContext,
    ) -> BoxFuture<'a, Result<SlicingVerdict, DeciderError>> {
        Box::pin(async { Ok(SlicingVerdict::Approved) })
    }

    fn intake_epic<'a>(
        &'a self,
        _: &'a ItemRef,
        _: &'a DeciderContext,
    ) -> BoxFuture<'a, Result<IntakeVerdict, DeciderError>> {
        Box::pin(async { Ok(IntakeVerdict::Accepted) })
    }

    fn intake_story<'a>(
        &'a self,
        _: &'a ItemRef,
        _: &'a DeciderContext,
    ) -> BoxFuture<'a, Result<IntakeVerdict, DeciderError>> {
        Box::pin(async { Ok(IntakeVerdict::Accepted) })
    }
}

#[tokio::test]
async fn a_run_whose_call_the_decider_escalated_says_so() -> Res<()> {
    let rig = Rig::with(|c| c, |gh| gh, Arc::new(Escalating)).await?;

    let result = rig
        .run(rig.world.plan(Role::Refiner, 1, Vec::new()))
        .await?;

    assert!(result.escalated);
    assert!(
        !result.passed(),
        "an escalated refiner has no approved design"
    );
    rig.finish().await
}

#[tokio::test]
async fn a_configuration_that_keeps_run_directories_keeps_them_on_discard() -> Res<()> {
    let rig = Rig::with(
        |mut c| {
            c.keep_run_dirs = true;
            c
        },
        |gh| gh,
        Arc::new(StandIn::default()),
    )
    .await?
    .with_prices();
    let result = refined(&rig).await?;

    rig.discard(result.run).await?;

    assert!(clone_of(&rig, result.run).join(".git").exists());
    rig.finish().await
}

impl Rig {
    /// Closes `run` and removes its data, as its finish does.
    pub async fn discard(&self, run: loom_core::run::RunId) -> Res<()> {
        let row = self.recorded(run).await?;
        Ok(self.driver.discard(&row).await?)
    }

    /// The same rig with a price book, which only has to be accepted.
    fn with_prices(mut self) -> Self {
        let driver = Arc::into_inner(self.driver).expect("the rig is the driver's only owner");
        self.driver = Arc::new(driver.with_prices(PriceBook::default()));
        self
    }
}

/// Pushes the refiner run `run`'s head to the story branch, from Loom's inspection repository, as
/// its finish would.
async fn push_refined(rig: &Rig, run: loom_core::run::RunId) -> Res<()> {
    let captured = rig.captured(run).await?.ok_or("the refiner is captured")?;
    let spec = format!("{}:refs/heads/story/{STORY}", head_ref(run));
    let url = rig.world.component.display().to_string();
    git(captured.repo().path(), &["push", "-q", &url, &spec])?;
    Ok(())
}

/// A configuration that keeps run directories, so a test can read a run's clone.
fn keep_run_dirs(mut config: loom_run::config::RunConfig) -> loom_run::config::RunConfig {
    config.keep_run_dirs = true;
    config
}

/// Where the run `run`'s clone is (or was).
fn clone_of(rig: &Rig, run: loom_core::run::RunId) -> std::path::PathBuf {
    rig.world
        .data
        .join("runs")
        .join(run.to_string())
        .join("work")
}

// The steps reach Loom's inspection repository of a repository by its slug; a slug that is no
// `owner/name` is refused before anything is made.
#[tokio::test]
async fn an_inspection_repository_is_opened_by_its_slug() -> Res<()> {
    let rig = Rig::new().await?;

    let repo = rig.driver.inspection("shop/web").await?;
    let bad = rig.driver.inspection("no-slash").await;

    assert!(
        repo.path().ends_with("inspect/shop/web.git"),
        "{}",
        repo.path().display()
    );
    assert!(
        matches!(bad, Err(loom::inspect::InspectError::Name(_))),
        "{bad:?}"
    );
    rig.finish().await
}

// What a live worker may still write to is not opened up: it could put a link where Loom saw a
// folder, and Loom would change what the link names.
#[tokio::test]
async fn a_run_whose_session_did_not_stop_keeps_its_permissions() -> Res<()> {
    use std::os::unix::fs::PermissionsExt;
    let rig = Rig::new().await?;
    rig.script(&json!({"close_folder": "closed"}))?;
    let closed_after = async |stays: bool| -> Res<Option<u32>> {
        let marker = rig.world.file("session-stays");
        if stays {
            std::fs::write(&marker, "")?;
        } else if marker.exists() {
            std::fs::remove_file(&marker)?;
        }
        let plan = rig.world.plan(Role::Refiner, 1, Vec::new());
        let run = rig.driver.run(plan.clone()).await?.run;
        if !stays {
            let row = rig.recorded(run).await?;
            rig.driver.settle(&row).await?;
        }
        // A run that may still go on is not discarded.
        assert_eq!(rig.discard(run).await.is_err(), stays);
        let row = rig.recorded(run).await?;
        assert_eq!(row.closed_at.is_none(), stays);
        let closed = clone_of(&rig, run).join("closed");
        let mode = std::fs::metadata(&closed)
            .ok()
            .map(|m| m.permissions().mode() & 0o777);
        if mode.is_some() {
            // Let the tempdir clean up.
            std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o700))?;
        }
        Ok(mode)
    };

    assert_eq!(closed_after(true).await?, Some(0o000));
    assert_eq!(closed_after(false).await?, None, "a stopped run is removed");
    rig.finish().await
}

// A stop that failed once is tried again by the settle. Until it works the clone is not captured, nor
// is anything in it opened up: the session may still write there.
// AC: TU-05.4
#[tokio::test]
async fn a_session_that_did_not_stop_is_removed_before_its_run_is_captured() -> Res<()> {
    let rig = Rig::new().await?;
    rig.script(&json!({"close_folder": "closed"}))?;
    let marker = rig.world.file("session-stays");
    std::fs::write(&marker, "")?;
    let plan = rig.world.plan(Role::Refiner, 1, Vec::new());
    let run = rig.driver.run(plan.clone()).await?.run;
    let row = rig.recorded(run).await?;

    for _ in 0..2 {
        let fault = rig.driver.settle(&row).await;
        assert!(
            matches!(&fault, Err(DriverError::Settle(f))
                if f.place == Place::Host && f.what.contains("does not go away")),
            "{fault:?}"
        );
        assert!(clone_of(&rig, run).join("closed").exists());
        assert!(!rig.world.data.join("captures").exists(), "nothing began");
    }
    std::fs::remove_file(&marker)?;
    let settled = rig.driver.settle(&row).await?;

    assert!(
        matches!(&settled, Settled::Judged(r) if r.passed()),
        "{settled:?}"
    );
    // Nothing runs any more, so also what the worker closed is opened up and goes.
    assert!(!clone_of(&rig, run).exists());
    rig.finish().await
}

// The same for a run that has nothing to settle: it ends as its worker ended it, and is closed later.
// AC: TU-05.4
#[tokio::test]
async fn a_failed_run_whose_session_did_not_stop_is_not_closed_yet() -> Res<()> {
    let rig = Rig::new().await?;
    rig.script(&failing())?;
    let marker = rig.world.file("session-stays");
    std::fs::write(&marker, "")?;

    let ended = rig
        .driver
        .run(rig.world.plan(Role::Refiner, 1, Vec::new()))
        .await?;

    assert_eq!(ended.cause, StopCause::Failed { exit_code: Some(1) });
    let row = rig.recorded(ended.run).await?;
    assert!(row.ended_at.is_some() && row.closed_at.is_none());
    assert!(clone_of(&rig, ended.run).exists());
    std::fs::remove_file(&marker)?;
    rig.discard(ended.run).await?;
    assert!(!clone_of(&rig, ended.run).exists());
    rig.finish().await
}

// What is reviewed and merged is the pull request's head, so that is what the verdict must be about.
// AC: TU-05.2
#[tokio::test]
async fn an_implementer_whose_pull_request_has_another_head_fails_its_check() -> Res<()> {
    let rig = Rig::new().await?;
    let refiner = refined(&rig).await?;
    push_refined(&rig, refiner.run).await?;
    rig.script(&json!({"pr_head": "0123456789012345678901234567890123456789"}))?;

    let plan = rig.world.plan(Role::Implementer, 1, vec![refiner.run]);
    let result = rig.run(plan).await?;

    let report = result.report.ok_or("no verdict")?;
    assert_eq!(report.failures.len(), 1, "{report:?}");
    assert_eq!(report.failures[0].check, Check::Role);
    assert!(
        report.failures[0].what.contains("the head of pull request"),
        "{report:?}"
    );
    rig.finish().await
}

// A kit that cannot be fetched is its repository's fault, not the item's.
// AC: TU-05.4
#[tokio::test]
async fn a_kit_that_cannot_be_fetched_is_its_repository_s_fault() -> Res<()> {
    let rig = Rig::new().await?;
    let mut plan = rig.world.plan(Role::Refiner, 1, Vec::new());
    plan.kit.version = "no-such-tag".into();

    let error = rig.run(plan).await.expect_err("no such kit version");

    assert_eq!(
        prepare_place(&error),
        &Place::Repository {
            repo: "shop/kit".to_owned()
        }
    );
    assert!(prepare_error(&error, "kit"), "{error}");
    assert_eq!(rig.runs.open().await?.len(), 0);
    rig.finish().await
}

// A story's bad default branch is its component's fault; a slicer clones the planning repository,
// so the same fault there is that repository's.
// AC: TU-05.4
#[tokio::test]
async fn a_default_branch_that_is_not_there_is_the_component_s_or_the_planning_repo_s_fault()
-> Res<()> {
    let rig = Rig::new().await?;
    let mut story = rig.world.plan(Role::Refiner, 1, Vec::new());
    story.default_branch = "no-such-branch".into();
    let mut slicer = rig.world.slicing_plan();
    slicer.default_branch = "no-such-branch".into();

    let story = rig.run(story).await.expect_err("no default branch");
    let slicer = rig.run(slicer).await.expect_err("no default branch");

    assert_eq!(
        prepare_place(&story),
        &Place::Component {
            component: "web".to_owned()
        }
    );
    assert_eq!(
        prepare_place(&slicer),
        &Place::Repository {
            repo: "shop/planning".to_owned()
        }
    );
    rig.finish().await
}

// A run cancelled before it is prepared is a cancel, not a fault of the host.
// AC: TU-05.4
#[tokio::test]
async fn a_run_cancelled_before_it_is_prepared_is_a_cancel() -> Res<()> {
    let rig = Rig::new().await?;
    rig.driver.stop();

    let error = rig
        .run(rig.world.plan(Role::Refiner, 1, Vec::new()))
        .await
        .expect_err("stopped");

    assert!(matches!(error, DriverError::Cancelled), "{error}");
    rig.finish().await
}

// A start that the store refuses and a record that the database does not take are told apart: the first is
// the item's, and the second has no place.
// AC: TU-05.4
#[tokio::test]
async fn a_store_s_error_in_the_preparation_is_told_by_its_type() -> Res<()> {
    let rig = Rig::new().await?;
    let hook: loom::driver::StartHook =
        Box::new(|run| Box::pin(async move { Err(StoreError::NoSuchRun { run }) }));

    let refused = rig
        .driver
        .run_with(rig.world.plan(Role::Refiner, 1, Vec::new()), Some(hook))
        .await
        .expect_err("the hook fails");
    sqlx::query("alter table runs rename to runs_gone")
        .execute(rig.db.pool())
        .await?;
    let unwritten = rig
        .run(rig.world.plan(Role::Refiner, 1, Vec::new()))
        .await
        .expect_err("no record can be written");

    assert!(
        matches!(&refused, DriverError::Record { source, .. }
            if matches!(**source, StoreError::NoSuchRun { .. })),
        "{refused}"
    );
    assert!(refused.to_string().contains("not allowed to start"));
    assert!(
        matches!(&unwritten, DriverError::Record { source, .. }
            if matches!(**source, StoreError::Database(_))),
        "{unwritten}"
    );
    rig.finish().await
}

// Loom's own repository of the component is broken when the run is to start: no worker is paid, nothing is
// recorded, and the fault is the repository's.
// AC: TU-05.4
#[tokio::test]
async fn a_base_that_cannot_be_pinned_stops_the_run_before_it_starts() -> Res<()> {
    let rig = Rig::new().await?;
    let inspection = rig.driver.inspection("shop/web").await?;
    std::fs::write(inspection.path().join("config"), "[core]\n\tbare = no\n")?;

    let failed = rig.run(rig.world.plan(Role::Refiner, 1, Vec::new())).await;

    let error = failed.expect_err("its base cannot be pinned");
    assert!(prepare_error(&error, "pin the run's base"), "{error}");
    let repository = Place::Repository {
        repo: "shop/web".into(),
    };
    assert_eq!(prepare_place(&error), &repository);
    assert_eq!(rig.runs.open().await?.len(), 0);
    assert!(!rig.world.file("report.json").exists());
    rig.finish().await
}

// The disk does not give up what an earlier capture left: the host's fault, and the run is captured once it
// does.
// AC: TU-05.4
#[tokio::test]
async fn a_capture_folder_that_cannot_be_cleared_is_the_host_s_fault() -> Res<()> {
    let rig = Rig::new().await?;
    let run = rig
        .driver
        .run(rig.world.plan(Role::Refiner, 1, Vec::new()))
        .await?
        .run;
    let captures = rig.world.data.join("captures");
    std::fs::write(&captures, "no folder")?;
    let row = rig.recorded(run).await?;

    let failed = rig.driver.settle(&row).await;

    assert!(
        matches!(&failed, Err(DriverError::Settle(f)) if f.place == Place::Host),
        "{failed:?}"
    );
    std::fs::remove_file(&captures)?;
    let settled = rig.driver.settle(&row).await?;
    assert!(
        matches!(&settled, Settled::Judged(r) if r.passed()),
        "{settled:?}"
    );
    rig.finish().await
}
