//! The story rows of §5.3, backlog intake (D4, R-w), and the failure rules (R-e, R-f).

use super::Pass;
use crate::decider::IntakeVerdict;
use crate::kit::Role;
use crate::reconcile::facts::{ItemFacts, Mark, PrState};
use crate::reconcile::failure::{Progress, progress};
use crate::reconcile::step::Step;
use crate::state::{Cause, ItemStatus, StoryState, StoryStatus, Target};

/// The steps of one story.
pub(super) fn steps(pass: &mut Pass<'_>, s: &ItemFacts) {
    let status = match s.status {
        None => return untracked(pass, s),
        Some(ItemStatus::Story(status)) => status,
        Some(ItemStatus::Epic(_)) => return,
    };
    match status {
        StoryStatus::Queued if s.waits_for.is_empty() => {
            pass.start(s, start(s, Role::Refiner, 1));
        }
        StoryStatus::Refining => working(pass, s, Role::Refiner),
        StoryStatus::Refined => {
            pass.start(s, start(s, Role::Implementer, 1));
        }
        StoryStatus::Implementing => working(pass, s, Role::Implementer),
        StoryStatus::InReview => in_review(pass, s),
        StoryStatus::Queued | StoryStatus::Blocked { .. } | StoryStatus::Merged => {}
    }
}

fn start(s: &ItemFacts, role: Role, attempt: u8) -> Step {
    Step::StartRun {
        item: s.item.clone(),
        role,
        attempt,
    }
}

/// A story in `refining` or `implementing`: its role's run decides.
fn working(pass: &mut Pass<'_>, s: &ItemFacts, role: Role) {
    match progress(&s.runs, role, pass.now) {
        Progress::Start(attempt) => {
            pass.start(s, start(s, role, attempt));
        }
        Progress::Wait => {}
        Progress::Limited => pass.limited(s),
        Progress::Resting(rest) => pass.resting(s, rest),
        Progress::Passed(run) => pass.push(
            s,
            Step::Finish {
                item: s.item.clone(),
                run: run.id,
            },
        ),
        // A refiner's finish pushes its checkpoint (R-g) and then blocks the story itself: one
        // step per item and pass. An implementer has no checkpoint to push.
        Progress::Escalated(run) if role == Role::Refiner => pass.push(
            s,
            Step::Finish {
                item: s.item.clone(),
                run: run.id,
            },
        ),
        Progress::Escalated(run) => pass.push(
            s,
            Step::Block {
                item: s.item.clone(),
                runs: vec![run.id],
                note: format!("the {role} escalated in run {}", run.id),
            },
        ),
        Progress::Retry(run) => {
            let retry = Step::Retry {
                item: s.item.clone(),
                role,
                failed: run.id,
            };
            pass.start(s, retry);
        }
        Progress::GivenUp { runs, note } => pass.push(
            s,
            Step::Block {
                item: s.item.clone(),
                runs: runs.iter().map(|r| r.id).collect(),
                note,
            },
        ),
    }
}

/// A story in `in-review`: its PR's state decides (R-p).
fn in_review(pass: &mut Pass<'_>, s: &ItemFacts) {
    let Some(pr) = &s.pr else {
        return pass.push(
            s,
            Step::Block {
                item: s.item.clone(),
                runs: Vec::new(),
                note: "the story is in review but has no recorded PR".to_owned(),
            },
        );
    };
    pass.push(
        s,
        match &pr.state {
            PrState::Open => Step::PollPr {
                item: s.item.clone(),
                pr: pr.number,
            },
            PrState::Merged { commit } => Step::Move {
                item: s.item.clone(),
                to: Target::Story(StoryState::Merged),
                cause: Cause::PrMerged {
                    pr: pr.number,
                    commit: commit.clone(),
                },
            },
            PrState::Closed => Step::Block {
                item: s.item.clone(),
                runs: vec![pr.run],
                note: format!("PR #{} was closed without merging", pr.number),
            },
        },
    );
}

/// A story without a state: a ready backlog story is taken in (D4); its verdict queues it, or
/// blocks it (R-w; the block step queues it first, as a story has no state before `queued`). A
/// story of an epic waits for its epic to queue it.
fn untracked(pass: &mut Pass<'_>, s: &ItemFacts) {
    if s.item.epic.is_some() || s.mark != Mark::Ready {
        return;
    }
    let verdict = match &s.intake {
        Some(verdict) if !s.changed => verdict,
        _ => {
            return pass.push(
                s,
                Step::IntakeStory {
                    story: s.item.clone(),
                },
            );
        }
    };
    let note = match verdict {
        IntakeVerdict::Accepted | IntakeVerdict::AcceptedWithNotes { .. } => {
            return pass.push(
                s,
                Step::Move {
                    item: s.item.clone(),
                    to: Target::Story(StoryState::Queued),
                    cause: Cause::IntakeAccepted,
                },
            );
        }
        IntakeVerdict::Questions { questions } => {
            format!("the intake asked: {}", questions.join("; "))
        }
        IntakeVerdict::Escalated { reason } => format!("the intake escalated: {reason}"),
    };
    pass.push(
        s,
        Step::Block {
            item: s.item.clone(),
            runs: Vec::new(),
            note,
        },
    );
}
