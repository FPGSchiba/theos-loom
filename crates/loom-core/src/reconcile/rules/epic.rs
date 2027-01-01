//! The epic rows of §5.3: intake, slicing (R-o), Jann's changes (R-q) and `done` (R-p).

use super::Pass;
use crate::decider::{IntakeVerdict, SlicingVerdict};
use crate::kit::Role;
use crate::reconcile::facts::{ItemFacts, Mark, PrFact, PrState, RunFact, RunOutcome, SlicingMode};
use crate::reconcile::failure::{Progress, progress};
use crate::reconcile::step::Step;
use crate::state::{Cause, EpicState, EpicStatus, EpicWork, ItemStatus, StoryStatus, Target};

/// How many times an epic is sliced before a returned slicing blocks it: once, then twice more.
const SLICINGS: usize = 3;

/// The steps of one epic. An open slicing pull request that gets no other step is polled: Jann may
/// merge or close it whatever state its epic is in, and other slicings wait for its end.
pub(super) fn steps(pass: &mut Pass<'_>, e: &ItemFacts) {
    let before = pass.steps.len();
    by_state(pass, e);
    if pass.steps.len() == before
        && let Some(pr) = e.pr.as_ref().filter(|pr| pr.state == PrState::Open)
    {
        pass.push(e, poll(e, pr));
    }
}

fn poll(e: &ItemFacts, pr: &PrFact) -> Step {
    Step::PollPr {
        item: e.item.clone(),
        pr: pr.number,
    }
}

/// What the epic's state asks for.
fn by_state(pass: &mut Pass<'_>, e: &ItemFacts) {
    let ready = e.mark == Mark::Ready;
    let status = match e.status {
        None if ready => return intake(pass, e),
        Some(ItemStatus::Epic(status)) => status,
        None | Some(ItemStatus::Story(_)) => return,
    };
    match status {
        EpicStatus::Intake => taken_in(pass, e),
        EpicStatus::Slicing => slicing(pass, e),
        EpicStatus::Active | EpicStatus::Done | EpicStatus::Blocked { .. }
            if ready && e.changed =>
        {
            intake(pass, e);
        }
        // Jann merged the pull request of a slicing that blocked the epic: it goes on from there.
        EpicStatus::Blocked {
            from: EpicWork::Slicing,
        } => {
            if let Some(pr) = merged_pr(e) {
                let cause = Cause::SlicingMerged { pr };
                pass.push(e, move_to(e, EpicState::Slicing, cause));
            }
        }
        // A story that never ran came back (it is not dropped any more): there is work again.
        EpicStatus::Done if ready && !pass.new_stories(&e.item).is_empty() => intake(pass, e),
        EpicStatus::Active if all_merged(pass, e) => pass.push(
            e,
            Step::Move {
                item: e.item.clone(),
                to: Target::Epic(EpicState::Done),
                cause: Cause::StoriesMerged,
            },
        ),
        // Its content is the one the intake accepted, so whatever of it has no state is queued,
        // whichever pass finds it: a crash between the moves of the pass that activated the epic, a
        // plan error that is fixed or a story that is not dropped any more loses nothing.
        EpicStatus::Active if ready => pass.queue_new_stories(&e.item, &Cause::IntakeAccepted),
        EpicStatus::Active | EpicStatus::Done | EpicStatus::Blocked { .. } => {}
    }
}

fn intake(pass: &mut Pass<'_>, e: &ItemFacts) {
    pass.push(
        e,
        Step::IntakeEpic {
            epic: e.item.clone(),
        },
    );
}

/// An epic in `intake`: the verdict on its current content decides.
fn taken_in(pass: &mut Pass<'_>, e: &ItemFacts) {
    let verdict = match &e.intake {
        Some(verdict) if !e.changed => verdict,
        _ => {
            if e.mark == Mark::Ready {
                intake(pass, e);
            }
            return;
        }
    };
    let note = match verdict {
        IntakeVerdict::Accepted | IntakeVerdict::AcceptedWithNotes { .. } => {
            let cause = Cause::IntakeAccepted;
            if pass.stories_of(&e.item).is_empty() && !e.stories_left_out {
                return pass.push(e, move_to(e, EpicState::Slicing, cause));
            }
            pass.push(e, move_to(e, EpicState::Active, cause.clone()));
            return pass.queue_new_stories(&e.item, &cause);
        }
        IntakeVerdict::Questions { questions } => {
            format!("the intake asked: {}", questions.join("; "))
        }
        IntakeVerdict::Escalated { reason } => format!("the intake escalated: {reason}"),
    };
    pass.push(
        e,
        Step::Block {
            item: e.item.clone(),
            runs: Vec::new(),
            note,
        },
    );
}

/// An epic in `slicing`: a merged slicing PR makes it active, else its slicer's runs decide.
fn slicing(pass: &mut Pass<'_>, e: &ItemFacts) {
    if let Some(pr) = merged_pr(e) {
        let cause = Cause::SlicingMerged { pr };
        pass.push(e, move_to(e, EpicState::Active, cause.clone()));
        return pass.queue_new_stories(&e.item, &cause);
    }
    match progress(&e.runs, Role::Slicer, pass.now) {
        Progress::Start(attempt) => pass.start_slicer(
            e,
            Step::StartRun {
                item: e.item.clone(),
                role: Role::Slicer,
                attempt,
            },
        ),
        Progress::Wait => {}
        Progress::Limited => pass.limited(e),
        Progress::Resting(rest) => pass.resting(e, rest),
        Progress::Passed(run) => slicing_pr(pass, e, run),
        Progress::Escalated(run) => pass.push(
            e,
            Step::Block {
                item: e.item.clone(),
                runs: vec![run.id],
                note: format!("the slicer escalated in run {}", run.id),
            },
        ),
        Progress::Retry(run) => slice_again(pass, e, run),
        Progress::GivenUp { runs, note } => pass.push(
            e,
            Step::Block {
                item: e.item.clone(),
                runs: runs.iter().map(|r| r.id).collect(),
                note,
            },
        ),
    }
}

/// The pull request of this slicing: one that a run since the epic's last intake opened. An
/// earlier slicing's, merged or not, belongs to the content that intake replaced.
fn own_pr(e: &ItemFacts) -> Option<&PrFact> {
    e.pr.as_ref()
        .filter(|pr| e.runs.iter().any(|r| r.id == pr.run))
}

/// The number of the epic's own slicing pull request, when it is merged.
fn merged_pr(e: &ItemFacts) -> Option<u64> {
    own_pr(e)
        .filter(|pr| matches!(pr.state, PrState::Merged { .. }))
        .map(|pr| pr.number)
}

/// After a slicer passed: open its PR, have it reviewed, merge it with `auto` (R-o).
fn slicing_pr(pass: &mut Pass<'_>, e: &ItemFacts, run: &RunFact) {
    let Some(pr) = own_pr(e).filter(|pr| pr.run == run.id) else {
        return pass.push(
            e,
            Step::Finish {
                item: e.item.clone(),
                run: run.id,
            },
        );
    };
    match (&pr.state, &pr.verdict) {
        (PrState::Open, None) => pass.push(
            e,
            Step::ReviewSlicing {
                epic: e.item.clone(),
                pr: pr.number,
            },
        ),
        (PrState::Open, Some(SlicingVerdict::Approved)) => {
            // With `review` Jann merges (or closes) it: poll GitHub to see which. Of an epic that he
            // paused or dropped nothing is merged either.
            pass.push(
                e,
                if e.slicing == SlicingMode::Auto && e.mark == Mark::Ready {
                    Step::MergeSlicing {
                        epic: e.item.clone(),
                        pr: pr.number,
                    }
                } else {
                    poll(e, pr)
                },
            );
        }
        (PrState::Open, Some(SlicingVerdict::Escalated { reason })) => pass.push(
            e,
            Step::Block {
                item: e.item.clone(),
                runs: vec![run.id],
                note: format!("the decider escalated slicing PR #{}: {reason}", pr.number),
            },
        ),
        (PrState::Open, Some(SlicingVerdict::Returned { .. })) | (PrState::Closed, _) => {
            returned(pass, e, run);
        }
        // Handled before the slicer's runs are looked at.
        (PrState::Merged { .. }, _) => {}
    }
}

/// A returned or closed slicing: sliced again, at most twice more, then blocked (R-o).
fn returned(pass: &mut Pass<'_>, e: &ItemFacts, run: &RunFact) {
    let slicings: Vec<&RunFact> = e
        .runs
        .iter()
        .filter(|r| r.role == Role::Slicer && r.outcome == RunOutcome::Passed)
        .collect();
    if slicings.len() < SLICINGS {
        return slice_again(pass, e, run);
    }
    pass.push(
        e,
        Step::Block {
            item: e.item.clone(),
            runs: slicings.iter().map(|r| r.id).collect(),
            note: format!("the slicing was returned {} times", slicings.len()),
        },
    );
}

fn slice_again(pass: &mut Pass<'_>, e: &ItemFacts, after: &RunFact) {
    pass.start_slicer(
        e,
        Step::Retry {
            item: e.item.clone(),
            role: Role::Slicer,
            failed: after.id,
        },
    );
}

/// Every story of the epic that isn't dropped has merged, there is at least one, and none is left
/// out of the poll.
fn all_merged(pass: &Pass<'_>, e: &ItemFacts) -> bool {
    let stories = pass.stories_of(&e.item);
    !e.stories_left_out
        && !stories.is_empty()
        && stories
            .iter()
            .all(|s| s.status == Some(ItemStatus::Story(StoryStatus::Merged)))
}

fn move_to(e: &ItemFacts, to: EpicState, cause: Cause) -> Step {
    Step::Move {
        item: e.item.clone(),
        to: Target::Epic(to),
        cause,
    }
}
