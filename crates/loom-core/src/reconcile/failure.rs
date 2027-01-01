//! What a run's end means for its step (R-e, R-f).

use super::facts::{NotCounted, RunFact, RunOutcome};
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

/// How a run ended, from its stop cause, what Loom's verdict found undone (`None` without a stored
/// verdict) and whether the decider escalated (R-e).
///
/// A completed run without a verdict was never judged: Loom stopped or could not reach what it
/// judges by. That is Loom's interruption, not the run's failure. A finding is the cause that is
/// told, also of a run that Loom failed because it could not capture it.
///
/// An escalation wins over every cause: a person has to look at the item, and a new run would
/// only reach the same escalation again. `Cancelled` is Loom stopping the run (shutdown or
/// restart), so it isn't counted.
#[must_use]
pub fn outcome(cause: &StopCause, verdict: Option<&[String]>, escalated: bool) -> RunOutcome {
    if escalated {
        return RunOutcome::Escalated;
    }
    let failed = |note: String| RunOutcome::Failed { note };
    match cause {
        StopCause::Completed => match verdict {
            Some([]) => RunOutcome::Passed,
            Some(findings) => failed(format!("Loom's check: {}", told(findings))),
            None => RunOutcome::NotCounted {
                why: NotCounted::Interrupted,
            },
        },
        StopCause::Failed { .. } if verdict.is_some_and(|f| !f.is_empty()) => {
            failed(told(verdict.unwrap_or_default()))
        }
        StopCause::Failed {
            exit_code: Some(code),
        } => failed(format!("the CLI failed with exit code {code}")),
        StopCause::Failed { exit_code: None } => failed("the CLI failed".to_owned()),
        StopCause::Cap(cap) => failed(format!("a cap stopped the run: {}", cap_name(*cap))),
        StopCause::NoPrice { model } => failed(format!(
            "a spend cap is set but the model `{model}` has no price"
        )),
        StopCause::RateLimited { resets_at } => RunOutcome::NotCounted {
            why: NotCounted::RateLimited {
                resets_at: *resets_at,
            },
        },
        StopCause::AuthFailed => RunOutcome::NotCounted {
            why: NotCounted::AuthFailed,
        },
        StopCause::Cancelled => RunOutcome::NotCounted {
            why: NotCounted::Interrupted,
        },
        StopCause::Loom { fault, .. } => RunOutcome::NotCounted {
            why: NotCounted::Fault {
                place: fault.place.clone(),
            },
        },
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
    /// A run is running, or the last one may not start again yet.
    Wait,
    /// The last run passed.
    Passed(&'a RunFact),
    /// The last run ended on an escalation.
    Escalated(&'a RunFact),
    /// The last run is the step's first failure.
    Retry(&'a RunFact),
    /// The step is over without a result; the item is blocked with `note`, naming `runs`, oldest
    /// first: it failed twice, or it was interrupted [`INTERRUPTIONS`] times in a row.
    GivenUp {
        /// The runs that led there.
        runs: Vec<&'a RunFact>,
        /// Why.
        note: String,
    },
}

/// How many runs of a step in a row may end interrupted before the item is blocked: an
/// interruption uses no retry (R-e), so a cause that stays would start paid runs without end while
/// nobody watches.
const INTERRUPTIONS: usize = 5;

/// The interrupted runs `of_role` ends with, those Loom's fault ended too (until the holds of
/// spec P05 §11.3 take over, a fault that stays must not start paid runs without end). A wait for the account (rate limit, sign-in) neither
/// counts nor breaks the row.
fn interrupted_last<'a>(of_role: &[&'a RunFact]) -> Vec<&'a RunFact> {
    let mut row: Vec<&RunFact> = of_role
        .iter()
        .rev()
        .copied()
        .take_while(|r| matches!(r.outcome, RunOutcome::NotCounted { .. }))
        .filter(|r| {
            matches!(
                r.outcome,
                RunOutcome::NotCounted {
                    why: NotCounted::Interrupted | NotCounted::Fault { .. }
                }
            )
        })
        .collect();
    row.reverse();
    row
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
        RunOutcome::Passed => Progress::Passed(last),
        RunOutcome::Escalated => Progress::Escalated(last),
        RunOutcome::NotCounted { why } => match why {
            NotCounted::RateLimited {
                resets_at: Some(at),
            } if now < *at => Progress::Wait,
            NotCounted::Interrupted | NotCounted::Fault { .. }
                if interrupted_last(&of_role).len() >= INTERRUPTIONS =>
            {
                let runs = interrupted_last(&of_role);
                let ids: Vec<String> = runs.iter().map(|r| r.id.to_string()).collect();
                Progress::GivenUp {
                    note: format!(
                        "Loom interrupted the {role} {} times in a row; runs {}",
                        runs.len(),
                        ids.join(", ")
                    ),
                    runs,
                }
            }
            NotCounted::RateLimited { .. }
            | NotCounted::AuthFailed
            | NotCounted::Interrupted
            | NotCounted::Fault { .. } => Progress::Start(last.attempt),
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
    use super::outcome;
    use crate::fault::{Fault, Place};
    use crate::reconcile::{NotCounted, RunOutcome};
    use crate::run::{CapKind, StopCause};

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
            outcome(&StopCause::Completed, Some(&[]), false),
            RunOutcome::Passed
        );
        let findings = found(&["plan not committed", "no pull request"]);
        assert_eq!(
            outcome(&StopCause::Completed, Some(&findings), false),
            RunOutcome::Failed {
                note: "Loom's check: plan not committed; no pull request".to_owned()
            }
        );
    }

    // A completed run without a verdict is work nobody judged: Loom's fault, never the run's.
    // AC: TU-05.4
    #[test]
    fn a_completed_run_without_a_verdict_is_interrupted() {
        assert_eq!(
            outcome(&StopCause::Completed, None, false),
            RunOutcome::NotCounted {
                why: NotCounted::Interrupted
            }
        );
    }

    // AC: TU-05.4
    #[test]
    fn a_capture_that_failed_is_the_cause_that_is_told() {
        let findings = found(&["capture: HEAD is not the story branch"]);
        let RunOutcome::Failed { note } = outcome(
            &StopCause::Failed { exit_code: None },
            Some(&findings),
            false,
        ) else {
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
        let RunOutcome::Failed { note } = outcome(&StopCause::Completed, Some(&findings), false)
        else {
            panic!("not a failure");
        };
        assert!(note.chars().count() < 3000, "{}", note.chars().count());
        assert!(note.ends_with("and 45 more"), "{note}");
    }

    // AC: TU-05.4
    #[test]
    fn every_other_end_of_the_cli_is_a_failure() {
        let causes = [
            StopCause::Failed { exit_code: Some(1) },
            StopCause::Failed { exit_code: None },
            StopCause::Cap(CapKind::Spend),
            StopCause::Cap(CapKind::WallTime),
            StopCause::NoPrice {
                model: "m".to_owned(),
            },
        ];
        for cause in causes {
            let o = outcome(&cause, None, false);
            assert!(failed(&o), "{cause:?} gave {o:?}");
        }
    }

    // AC: TU-05.4
    #[test]
    fn usage_limits_sign_in_and_loom_s_own_stops_are_not_counted() {
        assert_eq!(
            outcome(
                &StopCause::RateLimited {
                    resets_at: Some(42)
                },
                None,
                false
            ),
            RunOutcome::NotCounted {
                why: NotCounted::RateLimited {
                    resets_at: Some(42)
                }
            }
        );
        assert_eq!(
            outcome(&StopCause::AuthFailed, None, false),
            RunOutcome::NotCounted {
                why: NotCounted::AuthFailed
            }
        );
        assert_eq!(
            outcome(&StopCause::Cancelled, None, false),
            RunOutcome::NotCounted {
                why: NotCounted::Interrupted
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
        assert_eq!(outcome(&cause, None, false), want);
        let findings = found(&["no pull request"]);
        assert_eq!(outcome(&cause, Some(&findings), false), want);
        assert_eq!(outcome(&cause, Some(&[]), false), want);
    }

    // AC: TU-05.4
    #[test]
    fn an_escalated_run_is_escalated_whatever_its_cause() {
        for cause in [
            StopCause::Completed,
            StopCause::Failed { exit_code: Some(2) },
            StopCause::Cancelled,
        ] {
            assert_eq!(
                outcome(&cause, None, true),
                RunOutcome::Escalated,
                "{cause:?}"
            );
        }
    }

    #[test]
    fn a_failure_note_says_what_ended_the_run() {
        let note = |cause: StopCause| match outcome(&cause, None, false) {
            RunOutcome::Failed { note } => note,
            other => format!("{other:?}"),
        };
        assert!(note(StopCause::Failed { exit_code: Some(3) }).contains('3'));
        assert!(note(StopCause::NoPrice { model: "m1".into() }).contains("m1"));
        assert!(note(StopCause::Cap(CapKind::WallTime)).contains("cap"));
    }
}
