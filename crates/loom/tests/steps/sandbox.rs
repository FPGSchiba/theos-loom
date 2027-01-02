//! The sandbox of the loop tests: the fixtures of `tests/fixtures/sandbox/` as local bare remotes
//! (a planning repo, the component `sandbox` and the component `sandbox-review`), the fake `gh` in
//! its remote mode (its pull requests act on those remotes), and a reconciler over them with the
//! test stand-in, the fake worker and a throwaway PostgreSQL.
//!
//! The live test (B16) restores the same fixtures in the two GitHub sandbox repos.
//!
//! Part of the `steps` test binary (included from `steps.rs`), like the rest of the steps' world.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use loom::facts::Stores;
use loom::poll::{PollConfig, Poller, clone_path};
use loom::reconciler::{PollSource, Reconciler, ReconcilerConfig, no_sweep, workspace_sweep};
use loom::step::{ANSWER_LIMIT, Identity, PlanningRepos, Remote, RoleCaps, StepDeps, StepSettings};
use loom_core::decider::Decider;
use loom_core::state::{ItemKind, ItemRef};
use loom_run::capture::CaptureLimits;
use loom_run::config::RunConfig;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::loop_world::{Loop, fake_ghs};
use crate::support::stand_in::StandIn;
use crate::world::{Broken, MAIN, Res, Rig, example, git};

/// The project of the sandbox planning repo.
pub const PROJECT: &str = "sandbox";
/// The planning repo as `gh` names it.
pub const PLANNING_SLUG: &str = "sandbox/planning";
/// The component `sandbox` as `gh` names it.
pub const COMPONENT_SLUG: &str = "sandbox/component";
/// The epic of the fixture that has a story.
pub const EPIC: &str = "SB-1";
/// Its story, of two criteria.
pub const STORY: &str = "SB-2";
/// The epic of the component `sandbox` that has no stories.
pub const BARE_EPIC: &str = "SB-3";
/// The ready backlog story of the component `sandbox`.
pub const BACKLOG: &str = "SB-4";
/// The epic of the component `sandbox-review`, which has no stories.
pub const REVIEW_EPIC: &str = "SR-1";

/// The folder of the epic that has a story, in the planning fixture.
pub const WITH_STORY: &str = "components/sandbox/initiative-sandbox/tickets/epic-greeting";
/// The folder of the epic without stories.
pub const WITHOUT_STORIES: &str = "components/sandbox/initiative-sandbox/tickets/epic-farewell";
/// The backlog story's file.
pub const BACKLOG_FILE: &str = "components/sandbox/backlog/story-shout.md";
/// The component `sandbox-review`.
pub const REVIEW: &str = "components/sandbox-review";

/// The poll interval of a sandbox that is driven pass by pass. Nothing waits for the timer then, and the
/// holds' gaps, which start at it, are over at once.
const NO_GAPS: Duration = Duration::ZERO;

/// The text of the remotes' folder in the fixtures' `component.toml`.
const REMOTES: &str = "@REMOTES@";

/// The fixtures' folder.
fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/sandbox")
}

/// The text of the file `path` of the planning fixture.
pub fn fixture(path: &str) -> Res<String> {
    Ok(fs::read_to_string(fixtures().join("planning").join(path))?)
}

/// Copies `from` to `to`; `@REMOTES@` in a file is `remotes`.
fn copy_tree(from: &Path, to: &Path, remotes: &str) -> Res<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_tree(&entry.path(), &target, remotes)?;
        } else {
            let text = fs::read_to_string(entry.path())?;
            fs::write(target, text.replace(REMOTES, remotes))?;
        }
    }
    Ok(())
}

/// The planning fixture as a folder, with `remotes` in the components' repositories.
pub fn planning_fixture(to: &Path, remotes: &str) -> Res<()> {
    copy_tree(&fixtures().join("planning"), to, remotes)
}

/// A bare repository at `remote` whose `main` is one commit of the files of `seed`.
fn bare_remote(seed: &Path, remote: &Path) -> Res<()> {
    git(seed, &["init", "-q", "-b", MAIN])?;
    git(seed, &["add", "-A"])?;
    git(seed, &["commit", "-q", "-m", "chore: the sandbox"])?;
    fs::create_dir_all(remote)?;
    git(remote, &["init", "-q", "--bare", "-b", MAIN])?;
    git(
        seed,
        &[
            "push",
            "-q",
            &remote.display().to_string(),
            &format!("HEAD:{MAIN}"),
        ],
    )?;
    Ok(())
}

/// The sandbox with its reconciler.
pub struct Sandbox {
    /// The rig and the steps' dependencies.
    pub l: Loop,
    /// The reconciler the tests drive pass by pass.
    pub rec: Arc<Reconciler>,
    /// The component `sandbox`'s remote.
    pub component: PathBuf,
    /// The configuration of its reconciler.
    config: ReconcilerConfig,
}

impl Sandbox {
    /// The sandbox with the stand-in decider, without the files `without` names (paths in the
    /// planning fixture, files or folders), so that a test runs only what it is about.
    pub async fn new(without: &[&str]) -> Res<Self> {
        Self::deciding(without, Arc::new(StandIn::default())).await
    }

    /// The sandbox whose decider is `decider`.
    pub async fn deciding(without: &[&str], decider: Arc<dyn Decider>) -> Res<Self> {
        let rig = Rig::with(|c| c, |gh| gh, Arc::clone(&decider)).await?;
        Self::over(without, rig, decider)
    }

    /// The sandbox on a host that cannot capture for its first `tries` captures.
    pub async fn broken_for(without: &[&str], tries: usize) -> Res<Self> {
        let decider: Arc<dyn Decider> = Arc::new(StandIn::default());
        let rig = Rig::capturing(
            |c| c,
            |gh| gh,
            Arc::clone(&decider),
            Arc::new(Broken::for_tries(tries)),
            CaptureLimits::default(),
        )
        .await?;
        Self::over(without, rig, decider)
    }

    /// The sandbox over `rig`; `decider` is the one the steps ask.
    fn over(without: &[&str], mut rig: Rig, decider: Arc<dyn Decider>) -> Res<Self> {
        // The rig's own remotes are replaced by the sandbox's.
        let remotes = rig.world.tmp.path().join("remotes");
        let named = remotes.join("sandbox");
        fs::create_dir_all(&named)?;
        let (planning, component, review) = (
            named.join("planning.git"),
            named.join("component.git"),
            named.join("review.git"),
        );
        let seeds = rig.world.tmp.path().join("seeds");
        let planning_seed = seeds.join("planning");
        let remotes_text = remotes.display().to_string().replace('\\', "/");
        planning_fixture(&planning_seed, &remotes_text)?;
        for path in without {
            let path = planning_seed.join(path);
            if path.is_dir() {
                fs::remove_dir_all(path)?;
            } else {
                fs::remove_file(path)?;
            }
        }
        bare_remote(&planning_seed, &planning)?;
        let component_seed = seeds.join("component");
        copy_tree(&fixtures().join("component"), &component_seed, "")?;
        bare_remote(&component_seed, &component)?;
        // The second component's repository: the same crate, as far as the loop needs one.
        let review_seed = seeds.join("review");
        copy_tree(&fixtures().join("component"), &review_seed, "")?;
        bare_remote(&review_seed, &review)?;
        rig.world.planning_remote = planning;
        rig.world.component = component.clone();

        let world = &rig.world;
        // The fake `gh` in its remote mode: its pull requests act on the remotes.
        fs::write(world.file("gh-state.json"), "{}")?;
        fs::write(world.file("gh-state.json.remote"), "")?;
        // `gh` is told the repository by name; the fake finds its remote under `remotes`.
        let remotes_var = remotes.display().to_string();
        let (gh, planning_gh) = fake_ghs(world);
        let (gh, planning_gh) = (
            gh.with_env("FAKE_GH_REMOTES", remotes_var.clone()),
            planning_gh.with_env("FAKE_GH_REMOTES", remotes_var),
        );
        let poller = Arc::new(Poller::new(PollConfig {
            project: PROJECT.into(),
            remote: world.planning_remote.display().to_string(),
            branch: MAIN.into(),
            clone: clone_path(&world.data),
        }));
        let deps = StepDeps {
            project: PROJECT.into(),
            planning_repo: PLANNING_SLUG.into(),
            poller: Arc::clone(&poller),
            stores: Stores {
                runs: rig.runs.clone(),
                ..Stores::new(rig.db.pool())
            },
            driver: rig.driver.clone(),
            gh,
            planning_gh,
            decider,
            repos: Arc::new(PlanningRepos::new(poller.planning())),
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
        let config = config(NO_GAPS);
        let rec = Reconciler::new(deps.clone(), rig.db.pool(), config, no_sweep());
        let rec = Arc::new(rec);
        Ok(Self {
            l: Loop { rig, deps },
            rec,
            component,
            config,
        })
    }

    /// The same sandbox, whose holds wait as in production: a minute, doubling. Whoever drives it lets
    /// the gaps pass (`Loop::gaps_pass`).
    pub fn with_gaps(mut self, max_runs: usize) -> Self {
        self.config = ReconcilerConfig {
            max_runs,
            ..config(Duration::from_mins(1))
        };
        let (deps, pool) = (self.l.deps.clone(), self.l.rig.db.pool());
        self.rec = Arc::new(Reconciler::new(deps, pool, self.config, no_sweep()));
        self
    }

    /// Restarts Loom: another driver and another reconciler over the same data directory and database,
    /// which recovers as the server does before its first pass.
    pub async fn restart(&mut self) -> Res<()> {
        self.l.restart(CaptureLimits::default());
        let run = RunConfig::from_toml(&format!(
            "data_dir = '{}'\nimage = 'i'\nproxy_image = 'p'\n",
            self.l.rig.world.data.display()
        ))?;
        let (deps, pool) = (self.l.deps.clone(), self.l.rig.db.pool());
        let rec = Reconciler::new(deps, pool, self.config, workspace_sweep(run));
        rec.recover().await?;
        self.rec = Arc::new(rec);
        Ok(())
    }

    /// Passes of the reconciler, each after the steps of the one before have ended, until
    /// `done` holds. Nothing waits for a timer: a pass is the poll and the steps it starts.
    pub async fn drive_until(
        &self,
        what: &str,
        mut done: impl AsyncFnMut(&Self) -> Res<bool>,
    ) -> Res<()> {
        let mut last = Vec::new();
        for _ in 0..80 {
            last = self.rec.pass(PollSource::Fresh).await?;
            self.rec.idle().await;
            if done(self).await? {
                return Ok(());
            }
        }
        let mut states = Vec::new();
        for s in self.l.deps.stores.state.snapshot(PROJECT).await? {
            let cause = self.l.cause(&s.item).await?;
            let verdicts: Vec<_> = self
                .l
                .runs(&s.item)
                .await?
                .iter()
                .map(|r| (r.role, r.attempt, r.verdict.clone()))
                .collect();
            states.push(format!(
                "{} {} ({cause:?}; runs {verdicts:?})",
                s.item.key,
                s.status.name()
            ));
        }
        Err(
            format!("the loop did not reach: {what}; states {states:?}; last steps {last:?}")
                .into(),
        )
    }

    /// Runs the loop as the server does (`Reconciler::run`: a poll every `poll_interval`, a pass on
    /// every step's end) until `done` holds, then shuts it down.
    pub async fn run_until(
        &self,
        poll_interval: Duration,
        what: &str,
        mut done: impl AsyncFnMut(&Self) -> Res<bool>,
    ) -> Res<()> {
        let rec = Reconciler::new(
            self.l.deps.clone(),
            self.l.rig.db.pool(),
            config(poll_interval),
            no_sweep(),
        );
        let cancel = CancellationToken::new();
        let running = tokio::spawn({
            let cancel = cancel.clone();
            async move { rec.run(cancel).await }
        });
        let mut reached = false;
        for _ in 0..600 {
            reached = done(self).await?;
            if reached {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        cancel.cancel();
        running.await??;
        if reached {
            return Ok(());
        }
        let mut states = Vec::new();
        for s in self.l.deps.stores.state.snapshot(PROJECT).await? {
            let runs = self.l.runs(&s.item).await?.len();
            states.push(format!("{} {} ({runs} runs)", s.item.key, s.status.name()));
        }
        Err(format!("the running loop did not reach: {what}; states {states:?}").into())
    }

    /// `passes` passes, each after the steps of the one before have ended.
    pub async fn drive(&self, passes: usize) -> Res<()> {
        for _ in 0..passes {
            self.rec.pass(PollSource::Fresh).await?;
            self.rec.idle().await;
        }
        Ok(())
    }

    /// The story `key` of the component `sandbox`, in `epic`.
    pub fn story(key: &str, epic: Option<&str>) -> ItemRef {
        item(ItemKind::Story, key, "sandbox", epic)
    }

    /// The epic `key` of `component`.
    pub fn epic(key: &str, component: &str) -> ItemRef {
        item(ItemKind::Epic, key, component, None)
    }

    /// The facts of the pull request `number` as the fake `gh` keeps them.
    pub fn gh_pr(&self, number: u64) -> Res<Value> {
        let text = fs::read_to_string(self.l.rig.world.file("gh-state.json"))?;
        let state: Value = serde_json::from_str(&text)?;
        Ok(state[number.to_string()].clone())
    }

    /// Does what Jann does on GitHub: squash-merges pull request `number`.
    pub fn jann_merges(&self, number: u64) -> Res<()> {
        merge_as_jann(&self.gh_state(), number, "--squash")
    }

    /// The fake `gh`'s state file: all [`merge_as_jann`] needs.
    pub fn gh_state(&self) -> PathBuf {
        self.l.rig.world.file("gh-state.json")
    }

    /// Does what Jann does in the planning repo: commits `edit` of the file `path` on `main` and
    /// pushes it. Returns the commit.
    pub fn jann_edits(&self, path: &str, edit: impl FnOnce(String) -> String) -> Res<String> {
        let remote = &self.l.rig.world.planning_remote;
        let text = Self::show(remote, MAIN, path)?;
        commit_as_jann(remote, MAIN, &[(path, &edit(text))])
    }

    /// The head of pull request `number` is `head` now, as `gh` tells it after a push.
    pub fn move_head(&self, number: u64, head: &str) -> Res<()> {
        let path = self.gh_state();
        let mut state: Value = serde_json::from_str(&fs::read_to_string(&path)?)?;
        state[number.to_string()]["headRefOid"] = json!(head);
        fs::write(path, state.to_string())?;
        Ok(())
    }

    /// The text of `path` on `branch` of the bare repository `remote`.
    pub fn show(remote: &Path, branch: &str, path: &str) -> Res<String> {
        git(remote, &["show", &format!("refs/heads/{branch}:{path}")])
    }

    /// The script that makes the first `n` runs of `role` fail.
    pub fn fail_first(role: &str, n: u32) -> Value {
        json!({"fail_first": {role: n}})
    }

    /// Drops the throwaway database.
    pub async fn finish(self) -> Res<()> {
        self.l.finish().await
    }
}

/// Commits `files` (path, text) on `branch` of the bare repository `remote`, as Jann's push would;
/// returns the commit.
pub fn commit_as_jann(remote: &Path, branch: &str, files: &[(&str, &str)]) -> Res<String> {
    let tmp = tempfile::tempdir()?;
    let work = tmp.path().join("work");
    let (from, to) = (remote.display().to_string(), work.display().to_string());
    git(tmp.path(), &["clone", "-q", "--branch", branch, &from, &to])?;
    for (path, text) in files {
        let path = work.join(path);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, text)?;
    }
    git(&work, &["add", "-A"])?;
    git(&work, &["commit", "-q", "-m", "docs: Jann's edit"])?;
    git(&work, &["push", "-q", "origin", branch])?;
    git(&work, &["rev-parse", "HEAD"])
}

/// Merges pull request `number` on GitHub the way `how` says (`--squash`, `--merge`, `--rebase`): the
/// fake `gh`, whose state file is `gh_state`, merges it into the remote it was opened for.
pub fn merge_as_jann(gh_state: &Path, number: u64, how: &str) -> Res<()> {
    let out = Command::new(example("fake_gh"))
        .args(["pr", "merge", &number.to_string(), how])
        .env("FAKE_GH_STATE", gh_state)
        .output()?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!("merge: {}", String::from_utf8_lossy(&out.stderr)).into())
    }
}

/// The configuration of the sandbox's reconcilers.
fn config(poll_interval: Duration) -> ReconcilerConfig {
    ReconcilerConfig {
        poll_interval,
        max_runs: 1,
        shutdown_grace: Duration::from_secs(120),
    }
}

fn item(kind: ItemKind, key: &str, component: &str, epic: Option<&str>) -> ItemRef {
    ItemRef {
        project: PROJECT.into(),
        kind,
        key: key.into(),
        component: component.into(),
        epic: epic.map(str::to_owned),
    }
}
