//! What the end of a run, and how far it came, say of the places it used (spec P05 §11.3, §11.6).

use loom_core::fault::{Fault, Place};
use loom_core::run::StopCause;

use crate::driver::Reached;

/// Whether a start that has come this far got past `place`.
pub(super) fn is_past(reached: Reached, place: &Place) -> bool {
    let needed = match place {
        Place::Decider => Reached::Decider,
        Place::Host
        | Place::Repository { .. }
        | Place::Component { .. }
        // Its brief was built, and its branch is as its next attempt needs it.
        | Place::Item { .. } => Reached::Worker,
        Place::Claude => Reached::Model,
    };
    needed == reached
}

/// Whether the CLI must have started for a run to end so.
pub(super) fn worker_started(cause: &StopCause) -> bool {
    match cause {
        StopCause::Completed
        | StopCause::Failed { .. }
        | StopCause::Cap(_)
        | StopCause::NoPrice { .. }
        | StopCause::RateLimited { .. }
        | StopCause::AuthFailed => true,
        StopCause::Cancelled => false,
        StopCause::Loom { fault, .. } => fault.place == Place::Claude,
    }
}

/// How long the next start waits after a run's end.
pub(super) enum Wait {
    Gap,
    /// Until the account's limit resets, as Unix seconds.
    Reset(i64),
    /// A restart reads the sign-in and the prices anew.
    Restart,
}

/// What the end of a run holds back every start for; `None` when it is the worker's own.
pub(super) fn held_by(cause: &StopCause) -> Option<(Fault, Wait)> {
    match cause {
        StopCause::Completed
        | StopCause::Failed { .. }
        | StopCause::Cap(_)
        | StopCause::Cancelled => None,
        StopCause::RateLimited { resets_at } => Some((
            Fault::new(Place::Claude, "the plan's rate limit is reached"),
            resets_at.map_or(Wait::Gap, Wait::Reset),
        )),
        StopCause::AuthFailed => Some((
            Fault::new(Place::Claude, "the CLI's sign-in failed"),
            Wait::Restart,
        )),
        StopCause::NoPrice { model } => {
            let what =
                format!("there is no price for the model `{model}`, and the run has a spend cap");
            Some((Fault::new(Place::Host, what), Wait::Restart))
        }
        StopCause::Loom { fault, .. } => Some((fault.clone(), Wait::Gap)),
    }
}

#[cfg(test)]
mod tests {
    use loom_core::run::CapKind;
    use loom_core::state::ItemKind;

    use super::*;

    // AC: TU-05.4
    #[test]
    fn a_start_is_past_a_place_once_the_worker_needed_it_no_more() {
        let repository = Place::Repository { repo: "o/n".into() };
        let component = Place::Component {
            component: "c".into(),
        };
        let item = Place::Item {
            kind: ItemKind::Story,
            key: "S1".into(),
        };
        for (place, needed) in [
            (Place::Decider, Reached::Decider),
            (Place::Host, Reached::Worker),
            (repository, Reached::Worker),
            (component, Reached::Worker),
            (item, Reached::Worker),
            (Place::Claude, Reached::Model),
        ] {
            for reached in [Reached::Decider, Reached::Worker, Reached::Model] {
                assert_eq!(is_past(reached, &place), reached == needed, "{place}");
            }
        }
    }

    // AC: TU-05.4
    #[test]
    fn only_an_end_for_loom_s_reasons_holds_anything() {
        for own in [
            StopCause::Completed,
            StopCause::Failed { exit_code: Some(1) },
            StopCause::Cap(CapKind::WallTime),
            StopCause::Cancelled,
        ] {
            assert!(held_by(&own).is_none(), "{own:?}");
            assert_eq!(worker_started(&own), own != StopCause::Cancelled);
        }
        let place = |cause| held_by(&cause).map(|(fault, _)| fault.place);
        let limit = StopCause::RateLimited { resets_at: None };
        assert_eq!(place(limit), Some(Place::Claude));
        assert_eq!(place(StopCause::AuthFailed), Some(Place::Claude));
        let no_price = StopCause::NoPrice { model: "m".into() };
        assert_eq!(place(no_price), Some(Place::Host));
        for (at, started) in [(Place::Claude, true), (Place::Host, false)] {
            let ended = StopCause::Loom {
                fault: Fault::new(at.clone(), "broken"),
                worked: false,
            };
            assert_eq!(worker_started(&ended), started);
            assert_eq!(place(ended), Some(at));
        }
    }
}
