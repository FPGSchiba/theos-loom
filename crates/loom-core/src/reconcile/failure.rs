//! What a run's end means for its step (R-e, R-f).

use super::facts::{NotCounted, RunFact, RunOutcome};
use crate::kit::Role;
use crate::run::{CapKind, StopCause};

/// How a run ended, from its stop cause, Loom's verdict and whether the decider escalated (R-e).
///
/// An escalation wins over every cause: a person has to look at the item, and a new run would
/// only reach the same escalation again. `Cancelled` is Loom stopping the run (shutdown or
/// restart), so it isn't counted.
#[must_use]
pub fn outcome(cause: &StopCause, verdict_passed: bool, escalated: bool) -> RunOutcome {
    if escalated {
        return RunOutcome::Escalated;
    }
    let failed = |note: String| RunOutcome::Failed { note };
    match cause {
        StopCause::Completed if verdict_passed => RunOutcome::Passed,
        StopCause::Completed => failed("Loom's check of the run failed".to_owned()),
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

/// The interrupted runs `of_role` ends with. A wait for the account (rate limit, sign-in) neither
/// counts nor breaks the row.
fn interrupted_last<'a>(of_role: &[&'a RunFact]) -> Vec<&'a RunFact> {
    let mut row: Vec<&RunFact> = of_role
        .iter()
        .rev()
        .copied()
        .take_while(|r| matches!(r.outcome, RunOutcome::NotCounted { .. }))
        .filter(|r| {
            r.outcome
                == RunOutcome::NotCounted {
                    why: NotCounted::Interrupted,
                }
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
            NotCounted::Interrupted if interrupted_last(&of_role).len() >= INTERRUPTIONS => {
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
            NotCounted::RateLimited { .. } | NotCounted::AuthFailed | NotCounted::Interrupted => {
                Progress::Start(last.attempt)
            }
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
    use crate::reconcile::{NotCounted, RunOutcome};
    use crate::run::{CapKind, StopCause};

    fn failed(o: &RunOutcome) -> bool {
        matches!(o, RunOutcome::Failed { .. })
    }

    // AC: TU-05.4
    #[test]
    fn completed_runs_pass_or_fail_by_the_verdict() {
        assert_eq!(
            outcome(&StopCause::Completed, true, false),
            RunOutcome::Passed
        );
        let o = outcome(&StopCause::Completed, false, false);
        assert!(failed(&o), "{o:?}");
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
            let o = outcome(&cause, true, false);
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
                false,
                false
            ),
            RunOutcome::NotCounted {
                why: NotCounted::RateLimited {
                    resets_at: Some(42)
                }
            }
        );
        assert_eq!(
            outcome(&StopCause::AuthFailed, false, false),
            RunOutcome::NotCounted {
                why: NotCounted::AuthFailed
            }
        );
        assert_eq!(
            outcome(&StopCause::Cancelled, false, false),
            RunOutcome::NotCounted {
                why: NotCounted::Interrupted
            }
        );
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
                outcome(&cause, false, true),
                RunOutcome::Escalated,
                "{cause:?}"
            );
        }
    }

    #[test]
    fn a_failure_note_says_what_ended_the_run() {
        let note = |cause: StopCause, passed| match outcome(&cause, passed, false) {
            RunOutcome::Failed { note } => note,
            other => format!("{other:?}"),
        };
        assert!(note(StopCause::Completed, false).contains("check"));
        assert!(note(StopCause::Failed { exit_code: Some(3) }, true).contains('3'));
        assert!(note(StopCause::NoPrice { model: "m1".into() }, true).contains("m1"));
        assert!(note(StopCause::Cap(CapKind::WallTime), true).contains("cap"));
    }
}
