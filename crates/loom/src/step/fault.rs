//! Whose fault it is that a step failed (spec P05 §11.2), told from the typed error, never from its
//! message. A new error variant is one new arm here, and the compiler asks for it.
//!
//! **Reached or refused?** `gh` and git fail the same way for a repository that is away and for one that
//! refuses what an item asks of it. After such a failure, also one the driver met, this asks once more
//! for something harmless of that repository. If it works, the fault is the item's: no other item has to
//! wait for it.
//!
//! **Refused or away?** The store is the same: a database that is away has no place, and every step would
//! fail on it. A move that it refuses, or an item it does not know, is the item's.

use std::time::Duration;

use loom_core::decider::DeciderError;
use loom_core::fault::{Fault, Place};
use loom_core::reconcile::Step;
use loom_core::state::{ItemKind, ItemRef};
use loom_plan::ReadError;
use loom_run::git::GitError;
use loom_store::StoreError;

use super::{ComponentRepo, StepDeps, StepError, start};
use crate::driver::{DriverError, faults};
use crate::github::GithubError;
use crate::inspect::InspectError;
use crate::poll::PollError;

/// How long opening Loom's own inspection repository may take for the question: another step may hold
/// its lock, and a repository that is busy is not broken.
const OPEN_LIMIT: Duration = Duration::from_secs(5);

/// The fault of `error`, which `step` ended with. `None` when there is none to hold: a database that fails
/// has no place, and a run that the server's shutdown cancelled is no fault.
pub async fn of(error: &StepError, step: &Step, deps: &StepDeps) -> Option<Fault> {
    let item = item_of(step);
    let place = match error {
        StepError::Store(error) => of_store(error, item)?,
        StepError::Driver(error) => return of_driver(error, step, deps).await,
        // Loom's clone is a folder of this machine. Every start reads it, so it is no story's own matter.
        StepError::MissingToken { .. } | StepError::Io { .. } | StepError::Clone(_) => Place::Host,
        StepError::Github(error) => match error {
            GithubError::MissingToken { .. } | GithubError::Spawn { .. } => Place::Host,
            GithubError::Failed { .. }
            | GithubError::TimedOut { .. }
            | GithubError::Unreadable { .. } => ask(step, deps).await,
        },
        StepError::Git(error) => match error {
            GitError::Failed { .. } | GitError::TimedOut { .. } => ask(step, deps).await,
            GitError::Spawn { .. } | GitError::WorkerClone { .. } => Place::Host,
        },
        // A tree that takes too long is the worker's, or the one its merge would make: no reason to stop
        // the others.
        StepError::Inspect(InspectError::OutOfTime(_))
        | StepError::Plan(_)
        | StepError::ItemGone { .. }
        | StepError::Run { .. }
        | StepError::NoPullRequest { .. }
        | StepError::NotMerged { .. }
        | StepError::StaleBranch { .. } => place_of(item),
        StepError::Inspect(error) => match repository(step, deps).await {
            Some(own) => {
                let fault = faults::inspect(error, &own.slug);
                asked(fault, step, deps).await.place
            }
            None => match faults::inspect(error, "").place {
                // Nobody can tell which one, and nobody else waits for a guess.
                Place::Repository { .. } => place_of(item),
                known => known,
            },
        },
        StepError::Poll(error) => {
            let fault = of_poll(error, &deps.planning_repo);
            asked(fault, step, deps).await.place
        }
        StepError::Decider(DeciderError::Unavailable(_)) => Place::Decider,
        // It failed on this call. While it is there, only this item has to wait.
        StepError::Decider(DeciderError::Failed(_)) => match start::ask_decider(deps).await {
            Ok(()) => place_of(item),
            Err(_) => Place::Decider,
        },
        StepError::Component { component, .. } => Place::Component {
            component: component.clone(),
        },
        StepError::BadUrl(_) => match item.kind {
            ItemKind::Epic => of_repository(&deps.planning_repo),
            ItemKind::Story => Place::Component {
                component: item.component.clone(),
            },
        },
    };
    Some(Fault::new(place, error.to_string()))
}

/// The fault of the driver's `error`. It names the places it knows; whether its repository refused or
/// was away is asked here, as for every other step.
async fn of_driver(error: &DriverError, step: &Step, deps: &StepDeps) -> Option<Fault> {
    match error {
        DriverError::Prepare(fault) | DriverError::Settle(fault) => {
            Some(asked(fault.clone(), step, deps).await)
        }
        DriverError::Start(error) => Some(Fault::new(Place::Host, error.to_string())),
        DriverError::Store(source) => {
            let place = of_store(source, item_of(step))?;
            Some(Fault::new(place, error.to_string()))
        }
        DriverError::Record { source, .. } => {
            let place = of_store(source, item_of(step))?;
            Some(Fault::new(place, error.to_string()))
        }
        DriverError::Cancelled => None,
    }
}

/// The place of a store's `error` in a step of `item`; `None` for a database that failed.
fn of_store(error: &StoreError, item: &ItemRef) -> Option<Place> {
    match error {
        StoreError::Database(_) | StoreError::Migrate(_) | StoreError::Testing(_) => None,
        StoreError::Illegal(_)
        | StoreError::KindMismatch { .. }
        | StoreError::IdempotencyMismatch { .. }
        | StoreError::IdentityMismatch { .. }
        | StoreError::Conflict { .. }
        | StoreError::UnknownEpic { .. }
        | StoreError::Corrupt { .. }
        | StoreError::Diverged { .. }
        | StoreError::StoryOpen { .. }
        | StoreError::NoSuchStory { .. }
        | StoreError::NoSuchRun { .. }
        | StoreError::NotEnded { .. }
        | StoreError::Json(_) => Some(place_of(item)),
    }
}

/// The fault of a poll of the planning repo `repo` (`owner/name`) that did not complete.
pub(crate) fn of_poll(error: &PollError, repo: &str) -> Fault {
    let place = match error {
        PollError::Git(GitError::Failed { .. } | GitError::TimedOut { .. })
        | PollError::Read(ReadError::NoLoomToml(_)) => of_repository(repo),
        PollError::Git(GitError::Spawn { .. } | GitError::WorkerClone { .. })
        | PollError::Read(ReadError::NotADirectory(_) | ReadError::Io { .. })
        | PollError::MissingToken { .. }
        | PollError::Io(_)
        | PollError::Task(_) => Place::Host,
    };
    Fault::new(place, error.to_string())
}

/// `fault`, at the item when it was told at the repository the step works in and that one works. A fault
/// at the workflow kit's repository stays there: it is the same one for every item.
async fn asked(fault: Fault, step: &Step, deps: &StepDeps) -> Fault {
    let Place::Repository { repo } = &fault.place else {
        return fault;
    };
    match repository(step, deps).await {
        Some(own) if own.slug == *repo && works(deps, &own).await => Fault {
            place: place_of(item_of(step)),
            ..fault
        },
        Some(_) | None => fault,
    }
}

/// The place of a `gh` or git call that failed on the step's repository.
async fn ask(step: &Step, deps: &StepDeps) -> Place {
    match repository(step, deps).await {
        Some(own) if !works(deps, &own).await => of_repository(&own.slug),
        // Without a repository there is nobody to ask, and nobody else waits for a guess.
        Some(_) | None => place_of(item_of(step)),
    }
}

/// Whether the repository works now: GitHub and its git host answer something harmless about it, and
/// Loom's inspection repository of it is as Loom made it.
async fn works(deps: &StepDeps, repo: &ComponentRepo) -> bool {
    let remote = if repo.slug == deps.planning_repo {
        &deps.planning_remote
    } else {
        &deps.component_remote
    };
    let opened = tokio::time::timeout(OPEN_LIMIT, deps.driver.inspection(&repo.slug));
    let (api, git, opened) = tokio::join!(
        deps.gh_for(&repo.slug).reachable(&repo.slug),
        remote.reachable(&repo.url),
        opened,
    );
    api && git && !matches!(opened, Ok(Err(_)))
}

/// The repository `step` works in; `None` when it uses none or when it cannot be told now.
async fn repository(step: &Step, deps: &StepDeps) -> Option<ComponentRepo> {
    let planning = || {
        let config = deps.poller.config();
        ComponentRepo {
            url: config.remote.clone(),
            default_branch: config.branch.clone(),
            slug: deps.planning_repo.clone(),
        }
    };
    let run = match step {
        Step::IntakeEpic { .. }
        | Step::IntakeStory { .. }
        | Step::ReviewSlicing { .. }
        | Step::MergeSlicing { .. } => return Some(planning()),
        Step::StartRun { item, .. } | Step::Retry { item, .. } => {
            return match item.kind {
                ItemKind::Epic => Some(planning()),
                ItemKind::Story => deps.repos.find(&item.component).await.ok(),
            };
        }
        Step::PollPr { item, pr } => {
            let prs = deps
                .stores
                .runs
                .prs_of(&item.project, item.kind, &item.key)
                .await
                .ok()?;
            prs.iter().find(|row| row.number == *pr)?.run
        }
        Step::Settle { run, .. } | Step::Finish { run, .. } => *run,
        Step::Block { .. } | Step::Move { .. } => return None,
    };
    let row = deps.record(run).await.ok()?;
    Some(ComponentRepo::from(&row.inputs.repo))
}

fn of_repository(repo: &str) -> Place {
    Place::Repository {
        repo: repo.to_owned(),
    }
}

/// The place that is the item itself.
pub(crate) fn place_of(item: &ItemRef) -> Place {
    Place::Item {
        kind: item.kind,
        key: item.key.clone(),
    }
}

/// The item a step is about.
pub(crate) fn item_of(step: &Step) -> &ItemRef {
    match step {
        Step::IntakeEpic { epic }
        | Step::ReviewSlicing { epic, .. }
        | Step::MergeSlicing { epic, .. } => epic,
        Step::IntakeStory { story } => story,
        Step::StartRun { item, .. }
        | Step::Settle { item, .. }
        | Step::Finish { item, .. }
        | Step::Retry { item, .. }
        | Step::Block { item, .. }
        | Step::PollPr { item, .. }
        | Step::Move { item, .. } => item,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn disk() -> std::io::Error {
        std::io::Error::other("disk")
    }

    // AC: TU-05.4
    #[test]
    fn a_poll_that_fails_is_the_planning_repo_s_fault_or_the_host_s() {
        let away = GitError::TimedOut {
            command: "git fetch".into(),
            limit: Duration::from_secs(1),
        };
        let no_git = GitError::Spawn {
            command: "git".into(),
            source: disk(),
        };
        let read = |source| ReadError::Io {
            path: "p".into(),
            source,
        };
        for (error, place) in [
            (PollError::Git(away), of_repository("o/plan")),
            (
                PollError::Read(ReadError::NoLoomToml("p".into())),
                of_repository("o/plan"),
            ),
            (PollError::Git(no_git), Place::Host),
            (PollError::Read(read(disk())), Place::Host),
            (
                PollError::Read(ReadError::NotADirectory("p".into())),
                Place::Host,
            ),
            (PollError::MissingToken { var: "T".into() }, Place::Host),
            (PollError::Io(disk()), Place::Host),
        ] {
            let text = error.to_string();
            assert_eq!(of_poll(&error, "o/plan"), Fault::new(place, text));
        }
    }
}
