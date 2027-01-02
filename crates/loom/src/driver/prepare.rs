//! What happens between the runner's clone and the CLI's start (spec §5.4 step 1).
//!
//! P03's runner makes the run's id and the run's clone itself, and starts the CLI right after
//! asking its launcher for a session. Everything that needs the id or the clone (the planning
//! copy, the brief, the `commit-msg` hook, the socket, the run's record) therefore happens in
//! [`PrepLauncher`], which wraps the real launcher: its `start` is told the id and the clone,
//! prepares the run and only then starts the session, with the run's mounts and variables added.

use std::fmt::Display;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use loom_core::decider::{Decider, DeciderContext};
use loom_core::fault::{Fault, Place};
use loom_core::kit::{Brief, Role};
use loom_core::run::RunId;
use loom_core::state::ItemKind;
use loom_run::clone_hooks::install_commit_msg;
use loom_run::config::RunConfig;
use loom_run::fault_of;
use loom_run::kit::Kit;
use loom_run::launcher::{LaunchContext, LaunchError, Launcher, Session};
use loom_run::workspace::{mirror_path, run_dir};
use loom_store::StoreError;
use loom_store::runs::{NewRun, RunInputs, RunRepo, RunStore};
use tokio::net::UnixListener;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use super::events::Recorded;
use super::plan_copy::{self, PlanCopy};
use super::running::Running;
use super::spec::{Layout, Settings, prompt};
use super::{RunPlan, RunWatch, StartHook, faults, inspection};
use crate::decider_socket::{RunSocket, serve_run};
use crate::git_auth::GitAuth;
use crate::poll::hash::content_hash;

/// A step of the preparation failed: a fault of Loom's (spec P05 §11.6, everything before the CLI
/// starts is), at the place of the step that failed. The driver returns it; the runner passes it on
/// as the run's cause.
#[derive(Debug, Clone, thiserror::Error)]
pub(super) enum PrepareError {
    /// A fault of Loom's at a place.
    #[error("{}", .0.what)]
    Fault(Fault),
    /// The store failed or refused to record the run (a start hook, the run's record). Whether that has a
    /// place depends on its error (spec P05 §11.2), so the driver returns it apart from a fault.
    #[error("{what}: {source}")]
    Record {
        /// What was being done.
        what: &'static str,
        /// The store's error.
        source: Arc<StoreError>,
    },
}

impl PrepareError {
    fn new(place: Place, what: String) -> Self {
        Self::Fault(Fault::new(place, what))
    }
}

/// Adds what was being done to an error of the store.
fn record(what: &'static str) -> impl FnOnce(StoreError) -> PrepareError {
    move |source| PrepareError::Record {
        what,
        source: Arc::new(source),
    }
}

/// Adds what was being done to an error that is the host's: a disk, a socket, a git of this
/// machine, the database.
fn at<E: Display>(what: &'static str) -> impl FnOnce(E) -> PrepareError {
    move |e| PrepareError::new(Place::Host, format!("{what}: {e}"))
}

/// Like [`at`], at `place`: the error was told to be about that place.
fn at_place<E: Display>(place: Place, what: &'static str) -> impl FnOnce(E) -> PrepareError {
    move |e| PrepareError::new(place, format!("{what}: {e}"))
}

/// What the preparation made, which the driver reads when the run ends.
#[derive(Default)]
pub(super) struct State {
    /// The run's directory.
    pub run_dir: Option<PathBuf>,
    /// The run has its record: whatever comes now is an end to store.
    pub recorded: bool,
    /// The socket server's cancellation and task.
    pub serve: Option<(CancellationToken, JoinHandle<()>)>,
    /// Why the preparation failed.
    pub error: Option<PrepareError>,
}

/// What a run gets from the planning repo.
struct FromPlanning {
    role: Role,
    kind: ItemKind,
    key: String,
    run: RunId,
    /// The story's runs, this one included.
    runs: Vec<RunId>,
    /// The clone as a slicer sees it.
    work_seen: String,
    /// Where the planning copy goes.
    plan_host: PathBuf,
}

impl FromPlanning {
    /// The run's brief and, for a story's run, its planning copy, from Loom's clone at `clone`.
    fn read(self, clone: &Path) -> Result<(Brief, Option<PlanCopy>), PrepareError> {
        let repo = loom_plan::read(clone).map_err(at("cannot read the planning repo"))?;
        let item = Place::Item {
            kind: self.kind,
            key: self.key.clone(),
        };
        let brief = at_place(item, "cannot build the brief");
        if self.role == Role::Slicer {
            return loom_plan::brief::for_slicer(&repo, &self.key, &self.work_seen, self.run)
                .map_err(brief)
                .map(|brief| (brief, None));
        }
        let brief = loom_plan::brief::for_story(&repo, &self.key, self.role, self.run, self.runs)
            .map_err(brief)?;
        let copy = plan_copy::build(&repo, self.role, &self.key, &self.plan_host)
            .map_err(at("cannot make the planning copy"))?;
        Ok((brief, Some(copy)))
    }
}

/// What a run's preparation needs, and where it leaves its results.
pub(super) struct Shared {
    pub plan: RunPlan,
    pub config: RunConfig,
    pub settings: Settings,
    pub runs: RunStore,
    pub decider: Arc<dyn Decider>,
    /// Tells the event writer whether the run's record exists.
    pub recorded: watch::Sender<Recorded>,
    pub state: Mutex<State>,
    /// Runs once the run's files are ready, before its record is written.
    pub started: Mutex<Option<StartHook>>,
    /// How to sign in to the kit's repository.
    pub kit_auth: GitAuth,
    /// The runs this process works on.
    pub running: Running,
    /// Who follows the run.
    pub watch: Arc<dyn RunWatch>,
}

impl Shared {
    /// Changes the state; a poisoned lock still holds what was written.
    pub(super) fn note(&self, change: impl FnOnce(&mut State)) {
        change(&mut self.state.lock().unwrap_or_else(PoisonError::into_inner));
    }

    /// Takes the whole state, leaving it empty.
    pub(super) fn take(&self) -> State {
        std::mem::take(&mut *self.state.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Prepares the run named by `ctx` and returns the launch with the run's mounts and variables.
    async fn prepare(&self, ctx: LaunchContext) -> Result<LaunchContext, PrepareError> {
        let run = ctx.run;
        let dir = run_dir(&self.config, run);
        let layout = Layout::new(self.settings.placement, &dir, ctx.workspace.path());
        self.note(|s| s.run_dir = Some(dir.clone()));
        let (brief, mut inputs) = self.assemble(&ctx, &layout).await?;
        if self.plan.role != Role::Slicer {
            install_commit_msg(&ctx.workspace, &self.plan.item.key, run)
                .await
                .map_err(at("cannot install the commit-msg hook"))?;
        }
        let base_commit = ctx
            .workspace
            .git(&["rev-parse", "HEAD"])
            .await
            .map_err(at("cannot read the clone's HEAD"))?;
        self.pin(run, &base_commit).await?;
        let kit = Kit::prepare(&self.config, &self.plan.kit, &self.kit_auth)
            .await
            .map_err(|e| {
                let fault = fault_of::kit(&e, &self.plan.kit_slug);
                PrepareError::new(
                    fault.place,
                    format!("cannot prepare the kit: {}", fault.what),
                )
            })?;
        self.serve(&ctx, &layout, &brief)?;
        inputs.brief = brief;
        let hook = self
            .started
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(hook) = hook {
            hook(run)
                .await
                .map_err(record("the run was not allowed to start"))?;
        }
        // Before its record: an open record of a run that is not in the set is one nobody works on.
        self.watch.begins(run);
        self.running.enter(run);
        self.runs
            .start(&NewRun {
                id: run,
                item: self.plan.item.clone(),
                role: self.plan.role,
                attempt: self.plan.attempt,
                kit_ref: self.plan.kit.version.clone(),
                kit_version: kit.manifest_version().to_owned(),
                branch: self.plan.branch.clone(),
                base_commit,
                inputs,
            })
            .await
            .map_err(record("cannot record the run"))?;
        self.note(|s| s.recorded = true);
        let _ = self.recorded.send(Recorded::Yes);
        let mut launch = ctx;
        launch
            .mounts
            .extend(layout.mounts(self.plan.role != Role::Slicer));
        launch.vars.extend(layout.vars());
        Ok(launch)
    }

    /// Pins the run's base commit in the inspection repository, which its capture is fetched into
    /// later, whatever becomes of the mirror by then.
    async fn pin(&self, run: RunId, base: &str) -> Result<(), PrepareError> {
        let data_dir = &self.config.data_dir;
        let mirror = mirror_path(data_dir, &self.plan.repo_url);
        let pinned = async {
            let repo = inspection(data_dir, &self.plan.repo_slug).await?;
            repo.pin_start(run, &mirror, base).await
        };
        pinned.await.map_err(|e| {
            let fault = faults::inspect(&e, &self.plan.repo_slug);
            PrepareError::new(
                fault.place,
                format!("cannot pin the run's base commit: {}", fault.what),
            )
        })
    }

    /// The brief, the planning copy and, for a slicer, the provisioned clone; returns the brief
    /// and the run's inputs (the brief is filled in by the caller).
    async fn assemble(
        &self,
        ctx: &LaunchContext,
        layout: &Layout,
    ) -> Result<(Brief, RunInputs), PrepareError> {
        let plan = &self.plan;
        let run = ctx.run;
        if plan.role == Role::Slicer {
            loom_run::provision::provision(ctx.workspace.path(), &ctx.kit).map_err(|e| {
                let fault = fault_of::provision(&e, &self.plan.kit_slug);
                PrepareError::new(
                    fault.place,
                    format!("cannot provision the kit: {}", fault.what),
                )
            })?;
        }
        let mut runs = plan.earlier_runs.clone();
        runs.push(run);
        let wanted = FromPlanning {
            role: plan.role,
            kind: plan.item.kind,
            key: plan.item.key.clone(),
            run,
            runs,
            work_seen: layout.work_seen.clone(),
            plan_host: layout.plan_host.clone(),
        };
        // Brief and copy come from one state of the planning repo.
        let (mut brief, copy) = plan
            .planning
            .with(move |clone| wanted.read(clone))
            .await
            .map_err(at("cannot read the planning repo"))??;
        let mut mounts = Vec::new();
        let mut plan_files = Vec::new();
        if let Some(copy) = copy {
            mounts.push((loom_core::kit::PLAN_ROOT.to_owned(), copy.hash));
            plan_files = copy.files;
        }
        brief.plan_root.clone_from(&layout.plan_seen);
        let text = serde_json::to_string_pretty(&brief).map_err(at("cannot write the brief"))?;
        std::fs::write(&layout.brief_host, text).map_err(at("cannot write the brief"))?;
        let dir = layout.brief_host.parent().ok_or_else(|| {
            PrepareError::new(Place::Host, "the brief has no directory".to_owned())
        })?;
        let hash =
            content_hash(dir, &["brief.json".to_owned()]).map_err(at("cannot hash the brief"))?;
        mounts.insert(0, ("/loom/brief.json".to_owned(), hash));
        let inputs = RunInputs {
            prompt: prompt(plan),
            brief: brief.clone(),
            repo: RunRepo {
                url: plan.repo_url.clone(),
                slug: plan.repo_slug.clone(),
                default_branch: plan.default_branch.clone(),
            },
            mounts,
            plan_files,
        };
        Ok((brief, inputs))
    }

    /// Opens the run's socket and serves it on a task of its own.
    fn serve(
        &self,
        ctx: &LaunchContext,
        layout: &Layout,
        brief: &Brief,
    ) -> Result<(), PrepareError> {
        let listener = UnixListener::bind(&layout.socket_host)
            .map_err(at("cannot open the decider socket"))?;
        let socket = RunSocket {
            decider: Arc::clone(&self.decider),
            ctx: DeciderContext {
                project: self.plan.item.project.clone(),
                item: self.plan.item.clone(),
                run: Some(ctx.run),
                brief: Some(brief.clone()),
            },
            store: self.runs.clone(),
            run: ctx.run,
            max_document_bytes: self.settings.max_document_bytes,
        };
        let cancel = CancellationToken::new();
        let task = tokio::spawn(serve_run(listener, socket, cancel.clone()));
        self.note(|s| s.serve = Some((cancel, task)));
        Ok(())
    }

    /// Records why the preparation failed; the run has no record when it failed before it.
    fn fail(&self, error: &PrepareError, run: RunId) {
        tracing::error!(%run, "the run could not be prepared: {error}");
        self.note(|s| s.error = Some(error.clone()));
        self.settle();
    }

    /// Tells the event writer that no record will come, unless one is there already. The driver
    /// calls it when the run is over: a run that failed before its launcher was asked has none.
    pub(super) fn settle(&self) {
        self.recorded.send_if_modified(|r| {
            let pending = *r == Recorded::Pending;
            if pending {
                *r = Recorded::Never;
            }
            pending
        });
    }
}

/// The launcher the runner gets: the real one, after the run is prepared.
pub(super) struct PrepLauncher<L> {
    pub inner: Arc<L>,
    pub shared: Arc<Shared>,
}

impl<L: Launcher + 'static> Launcher for PrepLauncher<L> {
    async fn start(&self, ctx: LaunchContext) -> Result<Box<dyn Session>, LaunchError> {
        let run = ctx.run;
        match self.shared.prepare(ctx).await {
            Ok(launch) => self.inner.start(launch).await,
            Err(error) => {
                self.shared.fail(&error, run);
                Err(match error {
                    PrepareError::Fault(ref fault) => LaunchError::Fault(fault.clone()),
                    // No place to name: the runner tells the run's end as the host's, and the
                    // driver reads the state, not that cause.
                    PrepareError::Record { .. } => LaunchError::Other(error.to_string()),
                })
            }
        }
    }

    fn abort(&self, run: RunId) -> impl Future<Output = Result<(), LaunchError>> + Send {
        self.inner.abort(run)
    }
}
