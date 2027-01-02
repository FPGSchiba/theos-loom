//! `loom serve`: the server, composed of the planning poller and the reconciler, P02's state sync
//! and P06's audit task, all under one cancellation token.
//!
//! The start is ordered so that nothing is touched before the server can work (decision 0043, spec
//! R-b, R-s): the configuration is read, a decider is required (P05 knows no kind, so none is ever
//! found: P11 brings the first), the GitHub App's id and key are checked, and only then are the
//! database, the network and the containers reached. [`assemble`] builds the server from ready
//! parts, which tests do with the stand-in decider; [`Server::run`] runs it until its token is
//! cancelled, and ends all four tasks when one of them ends.
//!
//! Unix only, like the reconciler.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use loom_core::decider::Decider;
use loom_gate::ports::GithubError;
use loom_run::config::RunConfig;
use loom_run::git::GitError;
use loom_run::launcher::Launcher;
use loom_run::prices::PriceBook;
use loom_store::component::ComponentStore;
use loom_store::runs::RunStore;
use loom_store::state::StateStore;
use loom_store::{PgPool, PgRawStreamStore, StoreError};
use thiserror::Error;
use tokio_util::sync::CancellationToken;

use crate::audit_task::{AuditTask, AuditTaskError};
use crate::cli::ServeArgs;
use crate::component_repo::slug_of;
use crate::config::{Config, ConfigError};
use crate::driver::{Capturing, Driver, RepoAuth, RunCapturer, Settings};
use crate::facts::Stores;
use crate::gate_config::GateConfig;
use crate::gate_deps::{DATABASE_URL_VAR, Deps};
use crate::git_auth::{AuthError, GitAuth};
use crate::github::Gh;
use crate::poll::{PollConfig, PollError, Poller, clone_path};
use crate::reconciler::{Reconciler, ReconcilerConfig, ReconcilerError, Sweep};
use crate::state_sync::{StateSync, SyncConfig, SyncError, SystemClock};
use crate::step::{Identity, PlanningRepos, Remote, RunDriver, StepDeps, StepSettings};
use crate::whole_clone::{self, CloneSpec};

/// What `loom serve` says when the configuration has no decider (spec R-b).
pub const NO_DECIDER: &str = "no decider configured: Loom starts no worker without one (P11)";

/// The directory of the state sync's own clone under the data directory.
const SYNC_CLONE: &str = "state-sync";
/// The folder under the data directory that `gh` runs in, its `HOME` (never a clone).
const GH_HOME: &str = "gh";

/// Why the server did not start or stopped.
#[derive(Debug, Error)]
pub enum ServeError {
    /// The configuration names no decider that exists (P05 knows none).
    #[error("{NO_DECIDER}")]
    NoDecider,
    /// The configuration file could not be read.
    #[error("cannot read the configuration {}: {source}", path.display())]
    Read {
        /// The file.
        path: PathBuf,
        /// Why.
        source: std::io::Error,
    },
    /// The configuration is not valid.
    #[error(transparent)]
    Config(#[from] ConfigError),
    /// The GitHub App's id or key is missing or unusable (P06's error, spec R-s).
    #[error(transparent)]
    App(#[from] GithubError),
    /// A variable the server needs is not set; only its name is said.
    #[error("the environment variable {0} is not set")]
    MissingEnv(String),
    /// The database could not be reached; the URL, which may hold a password, is not said.
    #[error("cannot connect to the database of {0}")]
    Database(String),
    /// The planning repo's URL names no owner and repository.
    #[error("the planning repo's URL names no owner and repository")]
    PlanningUrl,
    /// The server cannot run on this system.
    #[error("{0}")]
    Unsupported(&'static str),
    /// A store or migration failed.
    #[error(transparent)]
    Store(#[from] StoreError),
    /// The production dependencies could not be built.
    #[error(transparent)]
    Setup(#[from] anyhow::Error),
    /// A file operation failed.
    #[error(transparent)]
    Io(#[from] std::io::Error),
    /// A git command failed.
    #[error(transparent)]
    Git(#[from] GitError),
    /// The host cannot read run data safely: its git is too old for fsck on bundle fetches, or
    /// `prlimit` is missing (spec H2, H5).
    #[error(transparent)]
    HostGit(#[from] crate::inspect::InspectError),
    /// The planning token is missing, or git failed when it was used.
    #[error(transparent)]
    Auth(#[from] AuthError),
    /// The planning repo could not be polled at the start.
    #[error(transparent)]
    Poll(#[from] PollError),
    /// The planning poller and reconciler ended with an error.
    #[error("the reconciler stopped: {0}")]
    Reconciler(#[from] ReconcilerError),
    /// The state sync ended with an error.
    #[error("the state sync stopped: {0}")]
    Sync(#[from] SyncError),
    /// The audit task ended with an error.
    #[error("the audit task stopped: {0}")]
    Audit(#[from] AuditTaskError),
}

/// The things the server reaches outside the process, ready built. Production builds the real
/// ones; tests pass fakes.
pub struct Ports<L> {
    /// The database, migrated.
    pub pool: PgPool,
    /// Loom's `gh` for the component repositories, on the workers' GitHub token.
    pub gh: Gh,
    /// Loom's `gh` for the planning repo, on the planning token.
    pub planning_gh: Gh,
    /// Starts the workers.
    pub launcher: L,
    /// Captures each run's clone once its worker stopped: Podman's in production.
    pub capturer: Arc<dyn RunCapturer>,
    /// How the driver builds a run.
    pub driver_settings: Settings,
    /// The price list for the spend caps, when there is one.
    pub prices: Option<PriceBook>,
    /// What the audit task talks to.
    pub gate: Deps,
    /// What the reconciler sweeps before its first pass.
    pub sweep: Sweep,
    /// How Loom signs in to the planning repo's remote: the poller, the state sync and the
    /// state sync's clone use it.
    pub git_auth: GitAuth,
}

/// The server's four tasks, ready to run.
pub struct Server {
    poller: Arc<Poller>,
    /// The state sync's clone, made by [`Server::run`] when it is not there.
    sync_clone: PathBuf,
    /// Who the sync's commits are by, when the file says.
    identity: Option<Identity>,
    auth: GitAuth,
    reconciler: Reconciler,
    sync: StateSync,
    audit: AuditTask,
}

impl std::fmt::Debug for Server {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Server").finish_non_exhaustive()
    }
}

/// The decider of `config`: none (R-b). No kind exists before P11, so a `[decider]` table is
/// refused like a missing one.
///
/// # Errors
/// [`ServeError::NoDecider`], always.
pub fn decider_of(config: &Config) -> Result<Arc<dyn Decider>, ServeError> {
    if let Some(table) = &config.decider {
        let kind = table.get("kind").and_then(toml::Value::as_str);
        tracing::error!(kind, "the decider kind is unknown: none exists before P11");
    }
    Err(ServeError::NoDecider)
}

/// P06's configuration of the server's gate: the audit task needs the GitHub App, so its id and key
/// file (from the environment) are required (spec R-s).
///
/// # Errors
/// [`ServeError::App`], P06's error, when the App's id or key file is missing or not valid.
pub fn gate_config(
    config: &Config,
    lookup: &dyn Fn(&str) -> Option<String>,
) -> Result<GateConfig, ServeError> {
    Ok(GateConfig::resolve(
        Some(clone_path(&config.data_dir)),
        Some(config.data_dir.clone()),
        lookup,
    )?)
}

/// Runs `loom serve`: reads the file `args` names, refuses to start without a decider or the App,
/// then builds the production server and runs it until Ctrl-C or SIGTERM. Returns exit code 0.
///
/// # Errors
/// [`ServeError`]; the decider and the App are checked before the database or the network is
/// touched.
pub async fn execute(
    args: &ServeArgs,
    lookup: &(dyn Fn(&str) -> Option<String> + Sync),
) -> Result<u8, ServeError> {
    let text = std::fs::read_to_string(&args.config).map_err(|source| ServeError::Read {
        path: args.config.clone(),
        source,
    })?;
    let config = Config::from_toml(&text)?;
    // The decider comes first (decision 0043): a server without one touches nothing. R-s's check of
    // the GitHub App follows it, still before the database or the network.
    let decider = decider_of(&config)?;
    let gate = gate_config(&config, lookup)?;
    let cancel = CancellationToken::new();
    cancel_on_signals(cancel.clone())?;
    Box::pin(production(&config, &gate, decider, lookup, cancel)).await?;
    Ok(0)
}

/// Cancels `cancel` when the process gets SIGINT (Ctrl-C) or SIGTERM. Both handlers are installed
/// when this returns, so a signal sent right after it is not lost.
///
/// # Errors
/// [`ServeError::Io`] when a handler can't be installed.
pub fn cancel_on_signals(cancel: CancellationToken) -> Result<(), ServeError> {
    use tokio::signal::unix::{SignalKind, signal};
    let mut term = signal(SignalKind::terminate())?;
    let mut int = signal(SignalKind::interrupt())?;
    tokio::spawn(async move {
        tokio::select! {
            _ = term.recv() => {}
            _ = int.recv() => {}
        }
        tracing::info!("shutting down");
        cancel.cancel();
    });
    Ok(())
}

/// Reads the variable `name` through `lookup`, or says which one is missing.
fn secret(lookup: &dyn Fn(&str) -> Option<String>, name: &str) -> Result<String, ServeError> {
    lookup(name)
        .filter(|v| !v.is_empty())
        .ok_or_else(|| ServeError::MissingEnv(name.to_owned()))
}

/// Builds the production parts (the database from the variable the file names, Podman, the price
/// list, the App's gate dependencies) and runs the server on them until `cancel`.
///
/// # Errors
/// [`ServeError`] when a variable is missing, the database can't be reached or migrated, the
/// gate's dependencies can't be built, or the server fails.
#[cfg(target_os = "linux")]
pub async fn production(
    config: &Config,
    gate: &GateConfig,
    decider: Arc<dyn Decider>,
    lookup: &(dyn Fn(&str) -> Option<String> + Sync),
    cancel: CancellationToken,
) -> Result<(), ServeError> {
    use loom_run::capture::PodmanCapturer;
    use loom_run::launcher::PodmanLauncher;
    use loom_store::PgPriceListStore;

    // First: a host whose git can't fsck a bundle fetch (H2) never reads run data.
    crate::inspect::check_host().await?;
    // The guard is armed before the first run, not only when the first runner is made.
    loom_run::workspace::guard_runs_root(&config.run);
    let url = secret(lookup, config.env.database_url.as_str())?;
    let claude = secret(lookup, config.env.claude_token.as_str())?;
    let worker = secret(lookup, config.env.github_token.as_str())?;
    // Read with the others, so that a missing one stops the server at its start. The value is
    // kept for the server's life: a rotated token needs a restart.
    let planning = secret(lookup, config.env.planning_token.as_str())?;
    let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(10)
        .connect(&url)
        .await
        .map_err(|_| ServeError::Database(config.env.database_url.as_str().to_owned()))?;
    loom_store::migrate(&pool).await?;
    let launcher = PodmanLauncher::new(&config.run)
        .with_env("CLAUDE_CODE_OAUTH_TOKEN", claude)
        .with_env("GH_TOKEN", worker.clone());
    let prices = match loom_run::prices::refresh(
        &config.run.prices.url,
        &PgPriceListStore::new(pool.clone()),
        &config.run.prices.overrides,
    )
    .await
    {
        Ok(book) => Some(book),
        Err(error) => {
            tracing::warn!(%error, "no price list: a spend cap cannot be checked");
            None
        }
    };
    // The audit task's gate dependencies read the database URL from their own variable.
    let own = config.env.database_url.as_str().to_owned();
    let gate_lookup = |name: &str| lookup(if name == DATABASE_URL_VAR { &own } else { name });
    let gate = Deps {
        // The audit clones the components with the token the runs' clones have.
        git_auth: GitAuth::with_token_var(config.env.github_token.as_str())
            .with_env_source(move |_| Some(worker.clone())),
        ..Deps::production(gate, &gate_lookup).await?
    };
    let sweep = podman_sweep(launcher.clone(), config.run.clone());
    let ports = Ports {
        pool,
        gh: Gh::new(config.env.github_token.as_str()).with_home(config.data_dir.join(GH_HOME)),
        planning_gh: Gh::new(config.env.planning_token.as_str())
            .with_home(config.data_dir.join(GH_HOME)),
        launcher,
        capturer: Arc::new(PodmanCapturer::new(
            &config.run.podman,
            &config.capture.image,
        )),
        driver_settings: Settings {
            max_document_bytes: config.capture.max_document_bytes,
            ..Settings::default()
        },
        prices,
        gate,
        sweep,
        git_auth: GitAuth::with_token_var(config.env.planning_token.as_str())
            .with_env_source(move |_| Some(planning.clone())),
    };
    let server = assemble(config, decider, ports).await?;
    Box::pin(server.run(cancel)).await
}

/// Without Podman the server cannot run workers.
///
/// # Errors
/// [`ServeError::Unsupported`], always.
#[cfg(not(target_os = "linux"))]
pub async fn production(
    _config: &Config,
    _gate: &GateConfig,
    _decider: Arc<dyn Decider>,
    _lookup: &(dyn Fn(&str) -> Option<String> + Sync),
    _cancel: CancellationToken,
) -> Result<(), ServeError> {
    Err(ServeError::Unsupported(
        "loom serve runs its workers in Podman containers and needs Linux",
    ))
}

/// The sweep before the first pass: Podman's leftovers first, so that no container still holds a
/// run's files, then the data directory's.
#[cfg(target_os = "linux")]
fn podman_sweep(launcher: loom_run::launcher::PodmanLauncher, run: RunConfig) -> Sweep {
    let workspace = crate::reconciler::workspace_sweep(run);
    Box::new(move |keep| {
        let launcher = launcher.clone();
        let rest = workspace(keep);
        Box::pin(async move {
            launcher.sweep().await.map_err(|e| e.to_string())?;
            rest.await
        })
    })
}

/// What [`driver_of`] builds the run driver from, besides the configuration.
struct DriverParts<'a, L> {
    pool: &'a PgPool,
    launcher: L,
    capturer: Arc<dyn RunCapturer>,
    settings: Settings,
    prices: Option<PriceBook>,
    /// How to sign in to the planning repo.
    planning_auth: GitAuth,
}

/// The run driver of the steps.
fn driver_of<L: Launcher + 'static>(
    config: &Config,
    decider: Arc<dyn Decider>,
    gh: &Gh,
    component_remote: &Remote,
    parts: DriverParts<'_, L>,
) -> Arc<dyn RunDriver> {
    let mut driver = Driver::new(
        config.run.clone(),
        parts.launcher,
        PgRawStreamStore::new(parts.pool.clone()),
        RunStore::new(parts.pool.clone()),
        decider,
        Arc::new(gh.clone()),
        Capturing::new(
            parts.capturer,
            config.capture.clone(),
            component_remote.clone(),
        ),
    )
    .with_settings(parts.settings)
    .with_git_auth(RepoAuth {
        planning: parts.planning_auth,
        components: GitAuth::with_token_var(config.env.github_token.as_str()),
    });
    if let Some(prices) = parts.prices {
        driver = driver.with_prices(prices);
    }
    Arc::new(driver)
}

/// Builds the server from `config`, the `decider` and the ready `ports`. Nothing is started.
///
/// # Errors
/// [`ServeError::PlanningUrl`] when the planning repo's URL names no owner and repository;
/// [`ServeError::Reconciler`] when the database's clock can't be read.
pub async fn assemble<L>(
    config: &Config,
    decider: Arc<dyn Decider>,
    ports: Ports<L>,
) -> Result<Server, ServeError>
where
    L: Launcher + 'static,
{
    let Ports {
        pool,
        gh,
        planning_gh,
        launcher,
        capturer,
        driver_settings,
        prices,
        gate,
        sweep,
        git_auth,
    } = ports;
    let component_remote = Remote::with_token_var(config.env.github_token.as_str());
    let planning_repo = slug_of(&config.planning.url).ok_or(ServeError::PlanningUrl)?;
    let poller = Arc::new(
        Poller::new(PollConfig {
            project: config.project.clone(),
            remote: config.planning.url.clone(),
            branch: config.planning.branch.clone(),
            clone: clone_path(&config.data_dir),
        })
        .with_auth(git_auth.clone()),
    );
    let driver = driver_of(
        config,
        Arc::clone(&decider),
        &gh,
        &component_remote,
        DriverParts {
            pool: &pool,
            launcher,
            capturer,
            settings: driver_settings,
            prices,
            planning_auth: git_auth.clone(),
        },
    );
    let deps = StepDeps {
        project: config.project.clone(),
        planning_repo,
        poller: Arc::clone(&poller),
        stores: Stores::new(&pool),
        driver,
        gh,
        planning_gh,
        decider,
        repos: Arc::new(PlanningRepos::new(poller.planning())),
        component_remote,
        planning_remote: Remote::with_token_var(config.env.planning_token.as_str()),
        settings: StepSettings {
            kit: config.kit.clone(),
            caps: config.caps,
            model: config.model.clone(),
            identity: config.identity.clone(),
        },
    };
    let reconciler = Reconciler::new(deps, &pool, ReconcilerConfig::of(config), sweep).await?;
    let sync_clone = config.data_dir.join(SYNC_CLONE);
    let sync = StateSync::new(
        StateStore::new(pool.clone()),
        SyncConfig {
            project: config.project.clone(),
            clone: sync_clone.clone(),
            remote: "origin".to_owned(),
            branch: config.planning.branch.clone(),
            interval: config.state_sync_interval,
        },
        Arc::new(SystemClock),
    )
    .with_auth(git_auth.clone())
    .with_components(ComponentStore::new(pool.clone()));
    let audit = AuditTask::new(
        poller.planning(),
        gate,
        ComponentStore::new(pool.clone()),
        StateStore::new(pool),
        Arc::new(SystemClock),
        config.audit,
    );
    Ok(Server {
        poller,
        sync_clone,
        identity: config.identity.clone(),
        auth: git_auth,
        reconciler,
        sync,
        audit,
    })
}

impl Server {
    /// Starts the planning clones, then runs the reconciler (with the poller), the state sync and
    /// the audit task until `cancel` is cancelled. A task that ends on its own, with or without an
    /// error, cancels the others: there is no half-running server. Returns the first error.
    ///
    /// # Errors
    /// [`ServeError`] when the clones can't be made or polled at the start, or a task failed.
    pub async fn run(self, cancel: CancellationToken) -> Result<(), ServeError> {
        let Self {
            poller,
            sync_clone,
            identity,
            auth,
            reconciler,
            sync,
            audit,
        } = self;
        let config = poller.config();
        // The audit task reads the poller's clone and the sync flushes in its own: both exist
        // before either starts.
        poller.poll().await?;
        tokio::select! {
            () = cancel.cancelled() => return Ok(()),
            result = ensure_clone(&sync_clone, &config.remote, &config.branch, identity.as_ref(), &auth) => result?,
        }
        let (reconciled, synced, audited) = tokio::join!(
            ends(&cancel, async { Ok(reconciler.run(cancel.clone()).await?) }),
            ends(&cancel, async { Ok(sync.run(cancel.clone()).await?) }),
            ends(&cancel, async { Ok(audit.run(cancel.clone()).await?) }),
        );
        reconciled.and(synced).and(audited)
    }
}

/// Awaits `task`; whenever it ends, the server stops with it.
async fn ends(
    cancel: &CancellationToken,
    task: impl Future<Output = Result<(), ServeError>>,
) -> Result<(), ServeError> {
    let result = task.await;
    cancel.cancel();
    if let Err(error) = &result {
        // The server returns one error; this keeps the others from being lost.
        tracing::error!(%error, "a task of the server ended with an error");
    }
    result
}

/// Makes `clone` a whole clone of `remote` unless it is one (`whole_clone`); the state sync
/// fetches and pushes through its `origin`, and commits as `identity` (git's own configuration
/// when `None`), set before the clone is put in place.
async fn ensure_clone(
    clone: &Path,
    remote: &str,
    branch: &str,
    identity: Option<&Identity>,
    auth: &GitAuth,
) -> Result<(), ServeError> {
    let config: Vec<(&str, &str)> = identity
        .map(|Identity { name, email }| {
            vec![("user.name", name.as_str()), ("user.email", email.as_str())]
        })
        .unwrap_or_default();
    let spec = CloneSpec {
        remote,
        branch,
        clone,
        options: &[],
        config: &config,
    };
    whole_clone::ensure::<ServeError>(auth, &spec).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_task_that_ends_stops_the_server() {
        let cancel = CancellationToken::new();
        let result = ends(&cancel, async { Err(ServeError::NoDecider) }).await;
        assert!(matches!(result, Err(ServeError::NoDecider)));
        assert!(cancel.is_cancelled());
        let cancel = CancellationToken::new();
        assert!(ends(&cancel, async { Ok(()) }).await.is_ok());
        assert!(cancel.is_cancelled());
    }

    #[test]
    fn a_missing_secret_is_named_without_a_value() {
        let error = secret(&|_| Some(String::new()), "LOOM_X").err();
        assert_eq!(
            error.map(|e| e.to_string()).as_deref(),
            Some("the environment variable LOOM_X is not set")
        );
        assert_eq!(
            secret(&|n| Some(format!("v-{n}")), "A").ok().as_deref(),
            Some("v-A")
        );
    }
}
