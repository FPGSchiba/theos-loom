//! What a run's end means for its step (R-e, R-f).

use super::facts::{NotCounted, RunFact, RunOutcome};
use super::row::{Rest, rest};
use crate::fault::Place;
use crate::kit::Role;
use crate::run::{CapKind, StopCause};

/// The most findings a failure's note names, and the most characters of each: the note is for a
/// person, the run's stored verdict has all of it.
const NOTE_FINDINGS: usize = 5;
const NOTE_FINDING_CHARS: usize = 400;

/// What Loom's verdict found undone, on one line.
fn told(findings: &[String]) -> String {
    let mut said: Vec<String> = findings
        .iter()
        .take(NOTE_FINDINGS)
        .map(|f| {
            let line = f.split_whitespace().collect::<Vec<_>>().join(" ");
            match line.char_indices().nth(NOTE_FINDING_CHARS) {
                Some((end, _)) => format!("{}...", &line[..end]),
                None => line,
            }
        })
        .collect();
    if findings.len() > NOTE_FINDINGS {
        said.push(format!("and {} more", findings.len() - NOTE_FINDINGS));
    }
    said.join("; ")
}

/// What the record of an ended run says of how it ended and of the stages after that (spec P05 §11.4).
#[derive(Debug, Clone, Copy)]
pub struct RunRecord<'a> {
    /// The worker's role.
    pub role: Role,
    /// Why it ended.
    pub cause: &'a StopCause,
    /// What Loom's verdict found undone; `None` without a stored verdict.
    pub verdict: Option<&'a [String]>,
    /// The decider escalated a call of the run.
    pub escalated: bool,
    /// Loom found its work lost, or the run left open by a restart.
    pub interrupted: bool,
    /// How far Loom is with it.
    pub stage: RunStage,
}

/// How far Loom is with an ended run; its verdict, when it gets one, comes between the last two.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunStage {
    /// Its worker ended, and nothing was done since.
    Ended,
    /// Its clone is captured.
    Captured,
    /// Nothing of it is left to do, whether it was captured or not.
    Closed,
}

/// How a run ended (R-e), or that Loom has to settle it first (spec P05 §11.4): a run that completed
/// until it is captured and judged, one the decider escalated until it is captured, and an
/// implementer that Loom ended until its work is kept. A closed run is always settled.
///
/// An escalation wins over every cause: a person has to look at the item, and a new run would
/// only reach the same escalation again. `Cancelled` is Loom stopping the run (shutdown or
/// restart), so it isn't counted, and neither is a run whose work was lost, whatever its own end
/// was. A finding is the cause that is told, also of a run whose clone could not be captured.
#[must_use]
pub fn outcome(run: &RunRecord<'_>) -> RunOutcome {
    if run.escalated {
        return match run.stage {
            RunStage::Ended => RunOutcome::Unsettled,
            RunStage::Captured | RunStage::Closed => RunOutcome::Escalated,
        };
    }
    if run.interrupted {
        return loom_ended(run, NotCounted::Interrupted);
    }
    let failed = |note: String| RunOutcome::Failed { note };
    match run.cause {
        StopCause::Completed => match (run.stage, run.verdict) {
            (RunStage::Ended, _) | (RunStage::Captured, None) => RunOutcome::Unsettled,
            (RunStage::Captured | RunStage::Closed, Some([])) => RunOutcome::Passed,
            (RunStage::Captured | RunStage::Closed, Some(findings)) => {
                failed(format!("Loom's check: {}", told(findings)))
            }
            // Nobody judged it, and nobody will.
            (RunStage::Closed, None) => RunOutcome::NotCounted {
                why: NotCounted::Interrupted,
            },
        },
        StopCause::Failed { .. } if run.verdict.is_some_and(|f| !f.is_empty()) => {
            failed(told(run.verdict.unwrap_or_default()))
        }
        StopCause::Failed {
            exit_code: Some(code),
        } => failed(format!("the CLI failed with exit code {code}")),
        StopCause::Failed { exit_code: None } => failed("the CLI failed".to_owned()),
        StopCause::Cap(cap) => failed(format!("a cap stopped the run: {}", cap_name(*cap))),
        // Loom's price list lacks the model (spec P05 §11.2).
        StopCause::NoPrice { .. } => loom_ended(run, NotCounted::Fault { place: Place::Host }),
        StopCause::RateLimited { resets_at } => loom_ended(
            run,
            NotCounted::RateLimited {
                resets_at: *resets_at,
            },
        ),
        StopCause::AuthFailed => loom_ended(run, NotCounted::AuthFailed),
        StopCause::Cancelled => loom_ended(run, NotCounted::Interrupted),
        StopCause::Loom { fault, .. } => loom_ended(
            run,
            NotCounted::Fault {
                place: fault.place.clone(),
            },
        ),
    }
}

/// The outcome of a run that Loom ended, for `why`: an implementer's work is kept for the next one
/// before that one starts, a refiner's or slicer's is not.
fn loom_ended(run: &RunRecord<'_>, why: NotCounted) -> RunOutcome {
    match run.role {
        Role::Implementer if run.stage != RunStage::Closed => RunOutcome::Unsettled,
        Role::Implementer | Role::Refiner | Role::Slicer => RunOutcome::NotCounted { why },
    }
}

fn cap_name(cap: CapKind) -> String {
    match cap {
        CapKind::Tokens(kind) => format!("tokens ({kind:?})"),
        CapKind::Spend => "spend".to_owned(),
        CapKind::WallTime => "wall time".to_owned(),
    }
}

/// What a role's step needs next, from that role's runs (R-e, R-f).
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Progress<'a> {
    /// Start a run with this attempt: none ran yet, or the last one ended without counting.
    Start(u8),
    /// A run is running.
    Wait,
    /// The last run hit the account's rate limit, which has not reset yet.
    Limited,
    /// Loom ended the last runs in a row: the item rests before the next one.
    Resting(Rest),
    /// The last run ended and is not settled: what it comes to decides what is next.
    Settle(&'a RunFact),
    /// The last run passed.
    Passed(&'a RunFact),
    /// The last run ended on an escalation.
    Escalated(&'a RunFact),
    /// The last run is the step's first failure.
    Retry(&'a RunFact),
    /// The step failed twice; the item is blocked with `note`, naming `runs`, oldest first.
    GivenUp {
        /// The runs that led there.
        runs: Vec<&'a RunFact>,
        /// Why.
        note: String,
    },
}

/// The progress of `role`'s step. A step's attempts are counted since the role's last run that
/// passed or escalated, so a new step (a new slicing, a resumed refiner) starts a new count.
pub(super) fn progress(runs: &[RunFact], role: Role, now: i64) -> Progress<'_> {
    let of_role: Vec<&RunFact> = runs.iter().filter(|r| r.role == role).collect();
    let Some(last) = of_role.last().copied() else {
        return Progress::Start(1);
    };
    match &last.outcome {
        RunOutcome::Running => Progress::Wait,
        RunOutcome::Unsettled => Progress::Settle(last),
        RunOutcome::Passed => Progress::Passed(last),
        RunOutcome::Escalated => Progress::Escalated(last),
        RunOutcome::NotCounted { why } => match why {
            NotCounted::RateLimited {
                resets_at: Some(at),
            } if now < *at => Progress::Limited,
            NotCounted::RateLimited { .. }
            | NotCounted::AuthFailed
            | NotCounted::Interrupted
            | NotCounted::Fault { .. } => match rest(&of_role, now) {
                Some(rest) if now < rest.until => Progress::Resting(rest),
                Some(_) | None => Progress::Start(last.attempt),
            },
        },
        RunOutcome::Failed { .. } => {
            let step_starts = of_role
                .iter()
                .rposition(|r| matches!(r.outcome, RunOutcome::Passed | RunOutcome::Escalated))
                .map_or(0, |i| i + 1);
            let failures: Vec<&RunFact> = of_role[step_starts..]
                .iter()
                .copied()
                .filter(|r| matches!(r.outcome, RunOutcome::Failed { .. }))
                .collect();
            if failures.len() < 2 {
                Progress::Retry(last)
            } else {
                Progress::GivenUp {
                    note: failed_twice_note(role, &failures),
                    runs: failures,
                }
            }
        }
    }
}

/// The note of a step that failed twice: the role, and each run with its cause.
fn failed_twice_note(role: Role, runs: &[&RunFact]) -> String {
    let each: Vec<String> = runs
        .iter()
        .map(|r| match &r.outcome {
            RunOutcome::Failed { note } => format!("run {}: {note}", r.id),
            _ => format!("run {}", r.id),
        })
        .collect();
    format!("the {role} failed twice; {}", each.join("; "))
}

#[cfg(test)]
mod tests {
    use super::{RunRecord, RunStage, outcome};
    use crate::fault::{Fault, Place};
    use crate::kit::Role;
    use crate::reconcile::{NotCounted, RunOutcome};
    use crate::run::{CapKind, StopCause};

    /// A captured run of a refiner, with nothing else known of it.
    fn of(cause: &StopCause) -> RunRecord<'_> {
        RunRecord {
            role: Role::Refiner,
            cause,
            verdict: None,
            escalated: false,
            interrupted: false,
            stage: RunStage::Captured,
        }
    }

    fn judged<'a>(cause: &'a StopCause, verdict: &'a [String]) -> RunRecord<'a> {
        RunRecord {
            verdict: Some(verdict),
            ..of(cause)
        }
    }

    const INTERRUPTED: RunOutcome = RunOutcome::NotCounted {
        why: NotCounted::Interrupted,
    };

    fn failed(o: &RunOutcome) -> bool {
        matches!(o, RunOutcome::Failed { .. })
    }

    fn found(what: &[&str]) -> Vec<String> {
        what.iter().map(|w| (*w).to_owned()).collect()
    }

    // AC: TU-05.4
    #[test]
    fn completed_runs_pass_or_fail_by_the_verdict() {
        assert_eq!(
            outcome(&judged(&StopCause::Completed, &[])),
            RunOutcome::Passed
        );
        let findings = found(&["plan not committed", "no pull request"]);
        assert_eq!(
            outcome(&judged(&StopCause::Completed, &findings)),
            RunOutcome::Failed {
                note: "Loom's check: plan not committed; no pull request".to_owned()
            }
        );
    }

    // Work nobody judged: it is judged later, never done again.
    // AC: TU-05.4
    #[test]
    fn a_completed_run_without_a_capture_or_a_verdict_is_unsettled() {
        for role in [Role::Refiner, Role::Implementer, Role::Slicer] {
            let completed = RunRecord {
                role,
                ..of(&StopCause::Completed)
            };
            assert_eq!(outcome(&completed), RunOutcome::Unsettled, "{role}");
            let only_captured = RunRecord {
                stage: RunStage::Ended,
                ..completed
            };
            assert_eq!(outcome(&only_captured), RunOutcome::Unsettled, "{role}");
            // A verdict is of a capture; without one it is of nothing.
            let passed = RunRecord {
                verdict: Some(&[]),
                ..only_captured
            };
            assert_eq!(outcome(&passed), RunOutcome::Unsettled, "{role}");
            // Closed without a verdict: nobody judges it any more.
            let closed = RunRecord {
                stage: RunStage::Closed,
                ..only_captured
            };
            assert_eq!(outcome(&closed), INTERRUPTED, "{role}");
        }
    }

    // A closed run keeps its verdict: only its data is gone.
    // AC: TU-05.4
    #[test]
    fn closing_a_run_changes_nothing_of_what_it_came_to() {
        let findings = found(&["no pull request"]);
        for verdict in [&[][..], &findings[..]] {
            let open = judged(&StopCause::Completed, verdict);
            let closed = RunRecord {
                stage: RunStage::Closed,
                ..open
            };
            assert_eq!(outcome(&open), outcome(&closed));
        }
        let uncaptured = RunRecord {
            stage: RunStage::Closed,
            ..judged(&StopCause::Failed { exit_code: None }, &findings)
        };
        assert!(failed(&outcome(&uncaptured)));
    }

    // What an implementer did before Loom ended it is captured before the next one starts; a refiner
    // or slicer starts again.
    // AC: TU-05.4
    #[test]
    fn an_implementer_that_loom_ended_is_unsettled_until_it_is_closed() {
        let ends = [
            StopCause::Loom {
                fault: Fault::new(Place::Claude, "API outage"),
                worked: true,
            },
            StopCause::Cancelled,
            StopCause::AuthFailed,
            StopCause::RateLimited { resets_at: None },
            StopCause::NoPrice {
                model: "m".to_owned(),
            },
        ];
        for cause in &ends {
            for stage in [RunStage::Ended, RunStage::Captured] {
                let implementer = RunRecord {
                    role: Role::Implementer,
                    stage,
                    ..of(cause)
                };
                assert_eq!(outcome(&implementer), RunOutcome::Unsettled, "{cause:?}");
                let closed = RunRecord {
                    stage: RunStage::Closed,
                    ..implementer
                };
                let others = [Role::Refiner, Role::Slicer].map(|role| RunRecord {
                    role,
                    ..implementer
                });
                for over in [closed, others[0], others[1]] {
                    let got = outcome(&over);
                    assert!(
                        matches!(got, RunOutcome::NotCounted { .. }),
                        "{cause:?} of {over:?}: {got:?}"
                    );
                }
            }
        }
    }

    // A restart that found the run open, or its work lost: whatever its own end said.
    // AC: TU-05.4
    #[test]
    fn an_interrupted_run_is_not_counted_and_an_implementer_s_is_settled_first() {
        for cause in [StopCause::Cancelled, StopCause::Completed] {
            let lost = RunRecord {
                interrupted: true,
                ..judged(&cause, &[])
            };
            assert_eq!(outcome(&lost), INTERRUPTED, "{cause:?}");
            let implementer = RunRecord {
                role: Role::Implementer,
                stage: RunStage::Ended,
                ..lost
            };
            assert_eq!(outcome(&implementer), RunOutcome::Unsettled, "{cause:?}");
            let closed = RunRecord {
                stage: RunStage::Closed,
                ..implementer
            };
            assert_eq!(outcome(&closed), INTERRUPTED, "{cause:?}");
        }
    }

    // The worker's own failure is over at once: nothing of it is kept.
    // AC: TU-05.4
    #[test]
    fn a_run_its_worker_failed_needs_no_settling() {
        for cause in [
            StopCause::Failed { exit_code: Some(1) },
            StopCause::Cap(CapKind::WallTime),
        ] {
            let implementer = RunRecord {
                role: Role::Implementer,
                stage: RunStage::Ended,
                ..of(&cause)
            };
            assert!(failed(&outcome(&implementer)), "{cause:?}");
        }
    }

    // AC: TU-05.4
    #[test]
    fn a_capture_that_failed_is_the_cause_that_is_told() {
        let findings = found(&["capture: HEAD is not the story branch"]);
        let RunOutcome::Failed { note } =
            outcome(&judged(&StopCause::Failed { exit_code: None }, &findings))
        else {
            panic!("not a failure");
        };
        assert!(
            note.contains("capture: HEAD is not the story branch"),
            "{note}"
        );
    }

    #[test]
    fn a_note_stays_short_whatever_the_check_found() {
        let findings: Vec<String> = (0..50)
            .map(|n| format!("{n} {}", "ä".repeat(5000)))
            .collect();
        let RunOutcome::Failed { note } = outcome(&judged(&StopCause::Completed, &findings)) else {
            panic!("not a failure");
        };
        assert!(note.chars().count() < 3000, "{}", note.chars().count());
        assert!(note.ends_with("and 45 more"), "{note}");
    }

    // AC: TU-05.4
    #[test]
    fn a_cli_that_fails_and_a_cap_are_failures() {
        let causes = [
            StopCause::Failed { exit_code: Some(1) },
            StopCause::Failed { exit_code: None },
            StopCause::Cap(CapKind::Spend),
            StopCause::Cap(CapKind::WallTime),
        ];
        for cause in causes {
            let o = outcome(&of(&cause));
            assert!(failed(&o), "{cause:?} gave {o:?}");
        }
    }

    // AC: TU-05.4
    #[test]
    fn usage_limits_sign_in_a_missing_price_and_loom_s_own_stops_are_not_counted() {
        assert_eq!(
            outcome(&of(&StopCause::RateLimited {
                resets_at: Some(42)
            })),
            RunOutcome::NotCounted {
                why: NotCounted::RateLimited {
                    resets_at: Some(42)
                }
            }
        );
        assert_eq!(
            outcome(&of(&StopCause::AuthFailed)),
            RunOutcome::NotCounted {
                why: NotCounted::AuthFailed
            }
        );
        assert_eq!(
            outcome(&of(&StopCause::Cancelled)),
            RunOutcome::NotCounted {
                why: NotCounted::Interrupted
            }
        );
        // Loom's own price list lacks the model (spec §11.2).
        let no_price = StopCause::NoPrice {
            model: "m".to_owned(),
        };
        assert_eq!(
            outcome(&of(&no_price)),
            RunOutcome::NotCounted {
                why: NotCounted::Fault { place: Place::Host }
            }
        );
    }

    // A run Loom's fault ended is not the worker's failure, with findings or without.
    // AC: TU-05.4
    #[test]
    fn a_run_that_loom_s_fault_ended_is_not_counted() {
        let cause = StopCause::Loom {
            fault: Fault::new(Place::Claude, "API outage"),
            worked: true,
        };
        let want = RunOutcome::NotCounted {
            why: NotCounted::Fault {
                place: Place::Claude,
            },
        };
        assert_eq!(outcome(&of(&cause)), want);
        let findings = found(&["no pull request"]);
        assert_eq!(outcome(&judged(&cause, &findings)), want);
        assert_eq!(outcome(&judged(&cause, &[])), want);
    }

    // AC: TU-05.4
    #[test]
    fn an_escalated_run_is_escalated_whatever_its_cause_once_it_is_captured() {
        for cause in [
            StopCause::Completed,
            StopCause::Failed { exit_code: Some(2) },
            StopCause::Cancelled,
        ] {
            for interrupted in [false, true] {
                let escalated = RunRecord {
                    escalated: true,
                    interrupted,
                    ..of(&cause)
                };
                assert_eq!(outcome(&escalated), RunOutcome::Escalated, "{cause:?}");
                let uncaptured = RunRecord {
                    stage: RunStage::Ended,
                    ..escalated
                };
                assert_eq!(outcome(&uncaptured), RunOutcome::Unsettled, "{cause:?}");
                // It could not be captured: a person has to look all the same.
                let closed = RunRecord {
                    stage: RunStage::Closed,
                    ..uncaptured
                };
                assert_eq!(outcome(&closed), RunOutcome::Escalated, "{cause:?}");
            }
        }
    }

    #[test]
    fn a_failure_note_says_what_ended_the_run() {
        let note = |cause: StopCause| match outcome(&of(&cause)) {
            RunOutcome::Failed { note } => note,
            other => format!("{other:?}"),
        };
        assert!(note(StopCause::Failed { exit_code: Some(3) }).contains('3'));
        assert!(note(StopCause::Cap(CapKind::WallTime)).contains("cap"));
    }
}
