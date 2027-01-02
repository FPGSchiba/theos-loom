//! The world of a step test: the driver's rig (remotes, kit, throwaway PostgreSQL, the fake `claude`
//! and `gh`, the stand-in decider), a poller on the planning remote and the dependencies of the
//! steps built over them.
//!
//! A binary includes this file with `#[path = "steps/world.rs"] mod loop_world;` after the driver's
//! `world`; it uses all of it (see `common/mod.rs`).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use loom::driver::RunCapturer;
use loom::facts::Stores;
use loom::github::Gh;
use loom::poll::{PollConfig, Poller};
use loom::step::{
    ANSWER_LIMIT, ComponentRepo, ComponentRepos, Identity, Remote, RoleCaps, StepDeps, StepError,
    StepSettings,
};
use loom_core::decider::{BoxFuture, Decider};
use loom_core::reconcile::holds::Hold;
use loom_core::run::RunId;
use loom_core::state::{Actor, Cause, EpicState, ItemKind, ItemRef, StoryState, Target};
use loom_run::capture::CaptureLimits;
use loom_store::holds::HoldStore;
use loom_store::state::MoveRequest;
use serde_json::{Value, json};

use crate::support::stand_in::StandIn;
use crate::world::{EPIC, MAIN, Res, Rig, STORY, example, git, local_capturer};

/// The name of the token variable of the fake `gh` on the component repositories.
const TOKEN_VAR: &str = "LOOM_TEST_GH_TOKEN_B12B";
/// The name of the token variable of the fake `gh` on the planning repo.
const PLANNING_TOKEN_VAR: &str = "LOOM_TEST_GH_PLANNING_TOKEN";
/// The value of the components' token, as the fake `gh` records it.
pub const GH_TOKEN: &str = "token";
/// The value of the planning token, as the fake `gh` records it.
pub const GH_PLANNING_TOKEN: &str = "planning-token";

/// A `gh` on the fake, signed in with `value` of `var`, recording into the world's files and
/// running in the world's own `gh` folder.
pub fn fake_gh(world: &crate::world::World, var: &'static str, value: &'static str) -> Gh {
    Gh::new(var)
        .with_program(example("fake_gh"))
        .with_home(world.file("gh-home"))
        .with_env_source(move |name| (name == var).then(|| value.to_owned()))
        .with_env(
            "FAKE_GH_STATE",
            world.file("gh-state.json").display().to_string(),
        )
        .with_env(
            "FAKE_GH_LOG",
            world.file("gh-calls.jsonl").display().to_string(),
        )
}

/// The components' and the planning repo's `gh` of the world.
pub fn fake_ghs(world: &crate::world::World) -> (Gh, Gh) {
    (
        fake_gh(world, TOKEN_VAR, GH_TOKEN),
        fake_gh(world, PLANNING_TOKEN_VAR, GH_PLANNING_TOKEN),
    )
}

/// The repository the component's pull requests are in, as `gh` names it.
pub const COMPONENT_SLUG: &str = "shop/web";
/// The repository the slicing pull requests are in, as `gh` names it.
pub const PLANNING_SLUG: &str = "shop/planning";

/// The component's repository as the test's remote.
struct Fixed(ComponentRepo);

impl ComponentRepos for Fixed {
    fn find<'a>(&'a self, _: &'a str) -> BoxFuture<'a, Result<ComponentRepo, StepError>> {
        let repo = self.0.clone();
        Box::pin(async move { Ok(repo) })
    }
}

/// A rig with the steps' dependencies over it.
pub struct Loop {
    pub rig: Rig,
    pub deps: StepDeps,
}

impl Loop {
    /// A loop with the stand-in decider.
    pub async fn new() -> Res<Self> {
        Self::over(Rig::new().await?, Arc::new(StandIn::default())).await
    }

    /// A loop whose decider is `decider`.
    pub async fn with(decider: Arc<dyn Decider>) -> Res<Self> {
        let rig = Rig::with(|c| c, |gh| gh, Arc::clone(&decider)).await?;
        Self::over(rig, decider).await
    }

    /// A loop whose captures run under `limits`.
    pub async fn limited(limits: CaptureLimits) -> Res<Self> {
        let decider: Arc<dyn Decider> = Arc::new(StandIn::default());
        let capturer = Arc::new(local_capturer());
        let rig = Rig::capturing(|c| c, |gh| gh, Arc::clone(&decider), capturer, limits).await?;
        Self::over(rig, decider).await
    }

    /// A loop whose runs are captured by `capturer`, under the default caps.
    pub async fn capturing(capturer: Arc<dyn RunCapturer>) -> Res<Self> {
        let decider: Arc<dyn Decider> = Arc::new(StandIn::default());
        let rig = Rig::capturing(
            |c| c,
            |gh| gh,
            Arc::clone(&decider),
            capturer,
            CaptureLimits::default(),
        )
        .await?;
        Self::over(rig, decider).await
    }

    /// A loop whose driver keeps run directories (`keep_run_dirs`), so a test can reach a run's
    /// clone after its capture.
    pub async fn keeping_run_dirs() -> Res<Self> {
        let decider: Arc<dyn Decider> = Arc::new(StandIn::default());
        let keep = |mut c: loom_run::config::RunConfig| {
            c.keep_run_dirs = true;
            c
        };
        let rig = Rig::with(keep, |gh| gh, Arc::clone(&decider)).await?;
        Self::over(rig, decider).await
    }

    /// From now on no verdict can be stored, as when the server goes at that moment, or (`false`) it
    /// can again.
    pub async fn lose_verdicts(&self, lost: bool) -> Res<()> {
        let sql: &[&str] = if lost {
            &[
                "create or replace function no_verdict() returns trigger language plpgsql as $$ \
                 begin raise exception 'the server is gone'; end $$",
                "create trigger no_verdict before update on runs for each row \
                 when (new.verdict is distinct from old.verdict) execute function no_verdict()",
            ]
        } else {
            &["drop trigger no_verdict on runs"]
        };
        for statement in sql {
            sqlx::query(statement).execute(self.rig.db.pool()).await?;
        }
        Ok(())
    }

    /// Puts another driver in the place of this one, as a restart of Loom does, which captures under
    /// `limits`.
    pub fn restart(&mut self, limits: CaptureLimits) {
        self.rig.restart(limits);
        self.deps.driver = self.rig.driver.clone();
    }

    /// The steps' dependencies over `rig`; `decider` is the one the steps ask.
    async fn over(rig: Rig, decider: Arc<dyn Decider>) -> Res<Self> {
        let world = &rig.world;
        let (gh, planning_gh) = fake_ghs(world);
        let poller = Arc::new(Poller::new(PollConfig {
            project: "shop".into(),
            remote: world.planning_remote.display().to_string(),
            branch: MAIN.into(),
            clone: loom::poll::clone_path(&world.data),
        }));
        // The loop polls before it runs anything: the planning clone is there.
        poller.poll().await?;
        let deps = StepDeps {
            project: "shop".into(),
            planning_repo: PLANNING_SLUG.into(),
            poller,
            stores: Stores {
                runs: rig.runs.clone(),
                ..Stores::new(rig.db.pool())
            },
            driver: rig.driver.clone(),
            gh,
            planning_gh,
            decider,
            repos: Arc::new(Fixed(ComponentRepo {
                url: world.component.display().to_string(),
                default_branch: MAIN.into(),
                slug: COMPONENT_SLUG.into(),
            })),
            component_remote: Remote::ambient(),
            planning_remote: Remote::ambient(),
            settings: StepSettings {
                kit: world.kit_ref(),
                caps: RoleCaps::default(),
                model: None,
                identity: Some(Identity {
                    name: "Loom Test".into(),
                    email: "loom@example.test".into(),
                }),
                answer_limit: ANSWER_LIMIT,
            },
        };
        Ok(Self { rig, deps })
    }

    /// The run directory of `run`, which holds its clone while it exists.
    pub fn run_dir(&self, run: RunId) -> PathBuf {
        self.rig.world.data.join("runs").join(run.to_string())
    }

    /// Commits `files` (path, text) to the planning remote's `main`, as somebody's push would.
    pub fn commit_to_planning(&self, files: &[(&str, &str)]) -> Res<()> {
        let work = self.rig.world.file("planning-push");
        let remote = self.rig.world.planning_remote.display().to_string();
        git(
            self.rig.world.tmp.path(),
            &["clone", "-q", &remote, "planning-push"],
        )?;
        for (path, text) in files {
            let target = work.join(path);
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(target, text)?;
        }
        git(&work, &["add", "-A"])?;
        git(
            &work,
            &["commit", "-q", "-m", "docs: a change of somebody's"],
        )?;
        git(&work, &["push", "-q", "origin", "HEAD:main"])?;
        fs::remove_dir_all(&work)?;
        Ok(())
    }

    /// The story of the fixture.
    pub fn story(&self) -> ItemRef {
        item(&self.deps.project, ItemKind::Story, STORY, Some(EPIC))
    }

    /// The epic of the fixture.
    pub fn epic(&self) -> ItemRef {
        item(&self.deps.project, ItemKind::Epic, EPIC, None)
    }

    /// Puts `item` through `targets`, as a script would.
    pub async fn seed(&self, item: &ItemRef, targets: &[Target]) -> Res<()> {
        let (state, project) = (&self.deps.stores.state, &item.project);
        let done = state.events(project, item.kind, &item.key).await?.len();
        for (n, to) in targets.iter().enumerate() {
            self.deps
                .stores
                .state
                .apply(&MoveRequest {
                    item: item.clone(),
                    to: *to,
                    actor: Actor::Loom,
                    cause: Cause::Scripted {
                        note: "a test".into(),
                    },
                    idempotency_key: format!("seed:{}:{}", item.key, done + n),
                })
                .await?;
        }
        Ok(())
    }

    /// The epic active and the story queued: where the loop picks the story up.
    pub async fn queued(&self) -> Res<()> {
        let active = [
            Target::Epic(EpicState::Intake),
            Target::Epic(EpicState::Active),
        ];
        self.seed(&self.epic(), &active).await?;
        self.seed(&self.story(), &[Target::Story(StoryState::Queued)])
            .await
    }

    /// The epic in `slicing`.
    pub async fn slicing(&self) -> Res<()> {
        let to = [
            Target::Epic(EpicState::Intake),
            Target::Epic(EpicState::Slicing),
        ];
        self.seed(&self.epic(), &to).await
    }

    /// Makes the next `n` `gh pr merge` fail, as GitHub does while a check is missing.
    pub fn refuse_merges(&self, n: u32) -> Res<()> {
        fs::write(
            self.rig.world.file("gh-state.json.fail-merges"),
            n.to_string(),
        )?;
        Ok(())
    }

    /// GitHub's API is away, or (`false`) there again: every `gh` fails.
    pub fn github_is_away(&self, away: bool) -> Res<()> {
        self.marker("gh-state.json.away", away)
    }

    /// No worker starts on this host, or (`false`) they do again.
    pub fn launcher_is_down(&self, down: bool) -> Res<()> {
        self.marker("launcher-down", down)
    }

    fn marker(&self, name: &str, there: bool) -> Res<()> {
        let path = self.rig.world.file(name);
        if there {
            fs::write(path, "")?;
        } else {
            fs::remove_file(path)?;
        }
        Ok(())
    }

    /// What is held now, oldest first.
    pub async fn holds(&self) -> Res<Vec<Hold>> {
        Ok(self.hold_store().current().await?)
    }

    /// The store of the holds, whose gaps start at a minute.
    pub fn hold_store(&self) -> HoldStore {
        HoldStore::new(self.rig.db.pool().clone(), Duration::from_mins(1))
    }

    /// Lets the gap of every hold pass: each one that waits for a time is due now.
    pub async fn gaps_pass(&self) -> Res<()> {
        sqlx::query(
            "update holds set next_try = 0 where ended_at is null and next_try is not null",
        )
        .execute(self.rig.db.pool())
        .await?;
        Ok(())
    }

    /// Every hold there was: its place, its kind, how many tries failed and whether it has ended.
    pub async fn hold_history(&self) -> Res<Vec<(String, String, i32, bool)>> {
        let all = sqlx::query_as(
            "select place, kind, tries, ended_at is not null from holds order by id",
        );
        Ok(all.fetch_all(self.rig.db.pool()).await?)
    }

    /// The plain state of `item`.
    pub async fn state(&self, item: &ItemRef) -> Res<String> {
        let current = self
            .deps
            .stores
            .state
            .current(&item.project, item.kind, &item.key)
            .await?;
        Ok(current.map_or_else(|| "none".to_owned(), |c| c.status.name().to_owned()))
    }

    /// The cause of the item's latest move.
    pub async fn cause(&self, item: &ItemRef) -> Res<Cause> {
        let events = self
            .deps
            .stores
            .state
            .events(&item.project, item.kind, &item.key)
            .await?;
        Ok(events.last().ok_or("the item has no moves")?.cause.clone())
    }

    /// The runs of `item` (since its last restart), oldest first.
    pub async fn runs(&self, item: &ItemRef) -> Res<Vec<loom_store::runs::RunRow>> {
        let runs = &self.deps.stores.runs;
        Ok(match item.kind {
            ItemKind::Story => runs.runs_of(&item.project, &item.key).await?,
            ItemKind::Epic => runs.epic_runs_of(&item.project, &item.key).await?,
        })
    }

    /// The latest run of `item`.
    pub async fn last_run(&self, item: &ItemRef) -> Res<RunId> {
        Ok(self
            .runs(item)
            .await?
            .last()
            .ok_or("the item has no run")?
            .id)
    }

    /// Leaves the facts of pull request `key` (a number or a branch) for the fake `gh`.
    pub fn gh_pr(&self, key: &str, pr: &Value) -> Res<()> {
        let path = self.rig.world.file("gh-state.json");
        let mut state: Value = fs::read_to_string(&path)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_else(|| json!({}));
        state[key] = pr.clone();
        fs::write(path, state.to_string())?;
        Ok(())
    }

    /// The arguments of the calls the fake `gh` got whose first two words are `command`.
    pub fn gh_calls_of(&self, command: &str) -> Res<Vec<Vec<String>>> {
        let words: Vec<&str> = command.split(' ').collect();
        Ok(self
            .rig
            .gh_calls()?
            .into_iter()
            .filter(|call| call.iter().zip(&words).filter(|(a, b)| a == *b).count() == words.len())
            .collect())
    }

    /// The bodies Loom gave pull requests, in order (`gh api --method PATCH .../pulls/<n>`).
    pub fn bodies(&self) -> Res<Vec<String>> {
        let mut bodies = Vec::new();
        for text in self.gh_stdin_of("api")? {
            let fields: Value = serde_json::from_str(&text)?;
            bodies.push(fields["body"].as_str().ok_or("no body")?.to_owned());
        }
        Ok(bodies)
    }

    /// The comments Loom made on pull requests, in order.
    pub fn comments(&self) -> Res<Vec<String>> {
        self.gh_stdin_of("pr comment")
    }

    /// What the calls of `command` got on their stdin.
    fn gh_stdin_of(&self, command: &str) -> Res<Vec<String>> {
        let log = fs::read_to_string(self.rig.world.file("gh-calls.jsonl")).unwrap_or_default();
        let mut given = Vec::new();
        for line in log.lines() {
            let call: Value = serde_json::from_str(line)?;
            let argv: Vec<String> = serde_json::from_value(call["argv"].clone())?;
            if let Some(text) = call["stdin"].as_str()
                && argv.join(" ").starts_with(command)
            {
                given.push(text.to_owned());
            }
        }
        Ok(given)
    }

    /// Drops the throwaway database.
    pub async fn finish(self) -> Res<()> {
        self.rig.finish().await
    }
}

/// The commit the branch `branch` of the bare repository `remote` points at; empty without it.
pub fn tip(remote: &Path, branch: &str) -> String {
    git(remote, &["rev-parse", &format!("refs/heads/{branch}")]).unwrap_or_default()
}

/// Whether the branch exists in the bare repository.
pub fn has_branch(remote: &Path, branch: &str) -> bool {
    git(
        remote,
        &["rev-parse", "--verify", &format!("refs/heads/{branch}")],
    )
    .is_ok()
}

fn item(project: &str, kind: ItemKind, key: &str, epic: Option<&str>) -> ItemRef {
    ItemRef {
        project: project.into(),
        kind,
        key: key.into(),
        component: "web".into(),
        epic: epic.map(str::to_owned),
    }
}
