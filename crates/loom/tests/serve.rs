//! `loom serve` and its configuration: the file's every key, the refusals before anything is
//! touched (no decider, no App), and the composition, run with the test stand-in on a throwaway
//! database. Unix only, like the server.
#![cfg(unix)]
// Test code throughout.
#![cfg(test)]

mod common;
#[cfg(target_os = "linux")]
#[path = "../../loom-run/tests/support/private_remote.rs"]
mod private_remote;
mod support;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use common::{BRANCH, TestError, git, posix};
use loom::config::{Config, ConfigError};
use loom::gate_config::GateConfig;
use loom::gate_deps::Deps;
use loom::git_auth::GitAuth;
use loom::github::Gh;
use loom::poll::clone_path;
use loom::poll::{PollConfig, PollError, Poller};
use loom::reconciler::no_sweep;
#[cfg(target_os = "linux")]
use loom::serve::production;
use loom::serve::{
    NO_DECIDER, Ports, ServeError, assemble, cancel_on_signals, decider_of, gate_config,
};
use loom::state_sync::{StateSync, SyncConfig, SyncError, SystemClock};
#[cfg(target_os = "linux")]
use loom_core::component::{ComponentRef, PauseCause};
#[cfg(target_os = "linux")]
use loom_core::state::Actor;
use loom_run::capture::LocalCapturer;
use loom_run::launcher::LocalLauncher;
#[cfg(target_os = "linux")]
use loom_store::component::{ComponentStore, PauseChange, PauseRequest};
use loom_store::state::StateStore;
use loom_store::testing::TestDb;
use support::stand_in::{ANSWER, StandIn};
use tempfile::TempDir;
use tokio_util::sync::CancellationToken;

type Res<T> = Result<T, TestError>;

const APP_ID: &str = "4242";

fn fixture(name: &str, data_dir: &Path, planning: &str) -> Res<String> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/serve")
        .join(name);
    Ok(fs::read_to_string(path)?
        .replace("@DATA_DIR@", &posix(data_dir))
        .replace("@PLANNING_URL@", planning))
}

fn config_of(name: &str) -> Res<Config> {
    Ok(Config::from_toml(&fixture(
        name,
        Path::new("/data"),
        "git@example.com:shop/planning.git",
    )?)?)
}

#[test]
fn the_config_reads_every_key() -> Res<()> {
    let config = config_of("full.toml")?;
    assert_eq!(config.project, "shop");
    assert_eq!(config.data_dir, Path::new("/data"));
    assert_eq!(config.planning.url, "git@example.com:shop/planning.git");
    assert_eq!(config.planning.branch, "trunk");
    assert_eq!(config.poll_interval, Duration::from_secs(120));
    assert_eq!(config.shutdown_grace, Duration::from_secs(45));
    assert_eq!(config.state_sync_interval, Duration::from_secs(90));
    assert_eq!(config.max_runs, 3);
    assert_eq!(config.model.as_deref(), Some("claude-sonnet-4-5"));
    assert_eq!(config.kit.version, "kit-v1.2.0");
    let identity = config.identity.ok_or("no identity")?;
    assert_eq!(identity.email, "loom@example.test");
    assert_eq!(config.caps.refiner.input_tokens, Some(1000));
    assert_eq!(config.caps.refiner.spend_usd, Some(2.5));
    assert_eq!(
        config.caps.refiner.wall_time,
        Some(Duration::from_secs(600))
    );
    assert_eq!(config.caps.implementer.output_tokens, Some(5000));
    assert_eq!(config.caps.slicer.cache_read_tokens, Some(7));
    assert_eq!(config.run.data_dir, Path::new("/data"));
    assert_eq!(config.run.podman, "/usr/bin/podman");
    assert_eq!(config.run.egress_network, "loom-net");
    assert_eq!(config.run.blocked_ranges, ["198.51.100.0/24"]);
    assert_eq!(config.run.credentials, ["EXTRA_TOKEN"]);
    assert!(config.run.keep_run_dirs);
    assert_eq!(
        config.audit.nightly_at,
        time::Time::from_hms(4, 30, 0).map_err(|e| e.to_string())?
    );
    assert_eq!(config.audit.paused_poll, Duration::from_secs(90));
    assert_eq!(config.env.database_url.as_str(), "SHOP_DATABASE_URL");
    assert_eq!(config.env.claude_token.as_str(), "SHOP_CLAUDE_TOKEN");
    assert_eq!(config.env.github_token.as_str(), "SHOP_WORKER_GITHUB_TOKEN");
    assert_eq!(config.env.planning_token.as_str(), "SHOP_PLANNING_TOKEN");
    assert!(config.decider.is_some());
    assert_eq!(config.capture.limits.timeout, Duration::from_secs(90));
    assert_eq!(config.capture.limits.max_bundle_bytes, 2048);
    assert_eq!(config.capture.limits.max_log_bytes, 512);
    assert_eq!(config.capture.max_document_bytes, 256);
    assert_eq!(config.capture.image, "ghcr.io/example/worker:2");
    Ok(())
}

#[test]
fn the_smallest_config_has_defaults() -> Res<()> {
    let config = config_of("no-decider.toml")?;
    assert_eq!(config.poll_interval, Duration::from_secs(60));
    assert_eq!(config.max_runs, 1);
    assert_eq!(config.planning.branch, "main");
    assert_eq!(config.audit, loom::audit_task::AuditConfig::default());
    assert_eq!(config.env.database_url.as_str(), "LOOM_DATABASE_URL");
    assert!(config.decider.is_none());
    assert!(config.identity.is_none());
    // R-ab and R-ad: the capture's caps, and the worker image.
    assert_eq!(
        config.capture.limits,
        loom_run::capture::CaptureLimits::default()
    );
    assert_eq!(config.capture.limits.timeout, Duration::from_secs(120));
    assert_eq!(config.capture.limits.max_bundle_bytes, 1024 * 1024 * 1024);
    assert_eq!(config.capture.limits.max_log_bytes, 16 * 1024 * 1024);
    assert_eq!(config.capture.max_document_bytes, 1024 * 1024);
    assert_eq!(config.capture.image, config.run.image);
    Ok(())
}

#[test]
fn an_unknown_key_is_an_error_with_its_line() -> Res<()> {
    let text = fixture("unknown-key.toml", Path::new("/d"), "u/p")?;
    let error = Config::from_toml(&text).err().ok_or("it parsed")?;
    let message = error.to_string();
    assert!(message.contains("unknown field `unknown_key`"), "{message}");
    assert!(message.contains("line 3"), "{message}");
    // Unknown keys of the sections are errors as well.
    for (from, to) in [
        ("[planning]", "[planning]\nbranches = 1"),
        ("[kit]", "[kit]\nextra = 1"),
        ("[run]", "[run]\nextra = 1"),
        ("[run]", "[audit]\nextra = 1\n\n[run]"),
        ("[run]", "[env]\nextra = \"X\"\n\n[run]"),
        ("[run]", "[caps.refiner]\nextra = 1\n\n[run]"),
        ("[run]", "[capture]\nextra = 1\n\n[run]"),
    ] {
        let text = fixture("no-decider.toml", Path::new("/d"), "u/p")?.replace(from, to);
        assert!(Config::from_toml(&text).is_err(), "{to}");
    }
    Ok(())
}

#[test]
fn bad_values_are_errors() -> Res<()> {
    let base = fixture("no-decider.toml", Path::new("/d"), "u/p")?;
    let run_data_dir = base.replace("[run]", "[run]\ndata_dir = \"/elsewhere\"");
    assert_eq!(
        Config::from_toml(&run_data_dir).err(),
        Some(ConfigError::RunDataDir)
    );
    for bad in ["25:00", "0430", "ab:cd"] {
        let text = base.replace(
            "[run]",
            &format!("[audit]\nnightly_at = \"{bad}\"\n\n[run]"),
        );
        let message = Config::from_toml(&text)
            .err()
            .ok_or("it parsed")?
            .to_string();
        assert!(message.contains("nightly_at"), "{message}");
    }
    let no_image = base.replace("image = \"ghcr.io/example/worker:1\"", "");
    let message = Config::from_toml(&no_image).err().ok_or("it parsed")?;
    assert!(message.to_string().contains("[run]"), "{message}");
    assert!(Config::from_toml("project =").is_err());
    // A document cap over the data cap of Loom's git could never be read.
    let over = format!(
        "max_document_bytes = {}",
        loom::inspect::BUNDLE_DATA_BYTES + 1
    );
    for bad in [
        "timeout_secs = 0",
        "max_bundle_bytes = 0",
        "image = \"\"",
        over.as_str(),
    ] {
        let text = base.replace("[run]", &format!("[capture]\n{bad}\n\n[run]"));
        let message = Config::from_toml(&text)
            .err()
            .ok_or("it parsed")?
            .to_string();
        assert!(message.contains("capture."), "{bad}: {message}");
    }
    // Git, Podman and `gh` each run in a folder of their own: a relative path would be another one
    // for each of them.
    for bad in ["data", "./data", "../loom"] {
        let text = fixture("no-decider.toml", Path::new(bad), "u/p")?;
        let error = Config::from_toml(&text).err().ok_or("it parsed")?;
        assert!(
            matches!(&error, ConfigError::Invalid { message, .. } if message.contains("data_dir")),
            "{error}"
        );
    }
    // A zero would never let a run start, or panic the loop's timer.
    for key in ["poll_interval_secs", "max_runs"] {
        let text = base.replace(
            "project = \"shop\"",
            &format!("project = \"shop\"\n{key} = 0"),
        );
        let error = Config::from_toml(&text).err().ok_or("it parsed")?;
        assert!(
            matches!(&error, ConfigError::Invalid { message, .. } if message.contains(key)),
            "{error}"
        );
    }
    Ok(())
}

// TU-02.3: the mirror is committed at most once a minute, whatever a file says (P02 R-m).
#[test]
fn the_state_sync_interval_is_a_minute_and_never_less() -> Res<()> {
    let base = fixture("no-decider.toml", Path::new("/d"), "u/p")?;
    let config = Config::from_toml(&base)?;
    assert_eq!(config.state_sync_interval, Duration::from_mins(1));
    let with = |secs: u64| {
        let line = format!(
            "project = \"shop\"
state_sync_interval_secs = {secs}"
        );
        Config::from_toml(&base.replace("project = \"shop\"", &line))
    };
    let error = with(59).err().ok_or("59 seconds parsed")?.to_string();
    assert!(
        error.contains("state_sync_interval_secs") && error.contains("60"),
        "{error}"
    );
    assert_eq!(with(60)?.state_sync_interval, Duration::from_mins(1));
    Ok(())
}

#[test]
fn a_secret_is_never_in_debug_or_an_error() -> Res<()> {
    // The file holds names. A value written where a name belongs is refused without being said.
    let base = fixture("no-decider.toml", Path::new("/d"), "u/p")?;
    let secret = "postgres://loom:hunter2-secret@db.example/loom";
    let text = base.replace(
        "[run]",
        &format!("[env]\ndatabase_url = \"{secret}\"\n\n[run]"),
    );
    let error = Config::from_toml(&text).err().ok_or("it parsed")?;
    for shown in [error.to_string(), format!("{error:?}")] {
        assert!(!shown.contains("hunter2"), "{shown}");
        assert!(!shown.contains(secret), "{shown}");
        assert!(shown.contains("names, never values"), "{shown}");
    }
    // A config holds the names only, and shows them.
    let config = config_of("full.toml")?;
    let debug = format!("{config:?}");
    assert!(debug.contains("SHOP_DATABASE_URL"), "{debug}");
    assert!(!debug.contains("postgres://"), "{debug}");
    Ok(())
}

// AC: TU-05.1
#[test]
fn no_decider_is_refused_with_its_message() -> Res<()> {
    for name in ["no-decider.toml", "decider-kind.toml", "full.toml"] {
        let config = config_of(name)?;
        let error = decider_of(&config).err().ok_or("a decider was built")?;
        assert!(matches!(error, ServeError::NoDecider), "{name}");
        assert_eq!(
            error.to_string(),
            "no decider configured: Loom starts no worker without one (P11)"
        );
        assert_eq!(error.to_string(), NO_DECIDER);
    }
    Ok(())
}

/// Runs `loom serve --config <fixture>` with a database that does not exist and no App.
fn serve(name: &str) -> Res<(std::process::Output, TempDir)> {
    let tmp = tempfile::tempdir()?;
    let data = tmp.path().join("data");
    let file = tmp.path().join("loom.toml");
    fs::write(
        &file,
        fixture(name, &data, "git@example.com:shop/planning.git")?,
    )?;
    let output = Command::new(env!("CARGO_BIN_EXE_loom"))
        .args(["serve", "--config"])
        .arg(&file)
        // A connection attempt would fail with a message of its own, or hang.
        .env("LOOM_DATABASE_URL", "postgres://loom:pw@127.0.0.1:1/none")
        .env_remove("LOOM_GITHUB_APP_ID")
        .env_remove("LOOM_GITHUB_APP_KEY_FILE")
        .output()?;
    assert!(!data.exists(), "the data directory was touched");
    Ok((output, tmp))
}

// AC: TU-05.1
#[test]
fn serve_without_a_decider_exits_before_touching_anything() -> Res<()> {
    for name in ["no-decider.toml", "decider-kind.toml"] {
        let (output, _tmp) = serve(name)?;
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(output.status.code(), Some(2), "{name}: {stderr}");
        assert!(
            stderr.contains("no decider configured: Loom starts no worker without one (P11)"),
            "{name}: {stderr}"
        );
        assert!(!stderr.contains("database"), "{name}: {stderr}");
        assert!(output.stdout.is_empty(), "{name}");
    }
    Ok(())
}

#[test]
fn serve_with_a_bad_file_says_so() -> Res<()> {
    let (output, _tmp) = serve("unknown-key.toml")?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "{stderr}");
    assert!(stderr.contains("unknown field `unknown_key`"), "{stderr}");
    let missing = Command::new(env!("CARGO_BIN_EXE_loom"))
        .args(["serve", "--config", "/no/such/loom.toml"])
        .output()?;
    let stderr = String::from_utf8_lossy(&missing.stderr);
    assert!(stderr.contains("cannot read the configuration"), "{stderr}");
    Ok(())
}

#[test]
fn serve_needs_the_config_flag() -> Res<()> {
    let output = Command::new(env!("CARGO_BIN_EXE_loom"))
        .arg("serve")
        .output()?;
    assert_eq!(output.status.code(), Some(2));
    Ok(())
}

#[test]
fn without_the_apps_id_and_key_the_server_stops_with_p06s_error() -> Res<()> {
    let config = config_of("no-decider.toml")?;
    let message = |lookup: &dyn Fn(&str) -> Option<String>| {
        gate_config(&config, lookup)
            .err()
            .map(|e| e.to_string())
            .ok_or("it resolved")
    };
    let missing = message(&|_| None)?;
    assert!(missing.contains("LOOM_GITHUB_APP_ID"), "{missing}");
    let no_key = message(&|n| (n == "LOOM_GITHUB_APP_ID").then(|| APP_ID.to_owned()))?;
    assert!(no_key.contains("LOOM_GITHUB_APP_KEY_FILE"), "{no_key}");
    let found = gate_config(&config, &|n| match n {
        "LOOM_GITHUB_APP_ID" => Some(APP_ID.to_owned()),
        "LOOM_GITHUB_APP_KEY_FILE" => Some("key.pem".to_owned()),
        _ => None,
    })?;
    assert_eq!(found.data_dir, config.data_dir);
    assert_eq!(found.plan, Some(clone_path(&config.data_dir)));
    Ok(())
}

/// The throwaway test key of `loom-gate`'s App tests as a `.pem` file.
fn key_file() -> Res<(TempDir, PathBuf)> {
    let body = include_str!("../../loom-gate/tests/fixtures/github/test-app-key.b64");
    let armour = "RSA PRIVATE KEY";
    let pem = format!(
        "-----BEGIN {armour}-----\n{}\n-----END {armour}-----\n",
        body.trim()
    );
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("app.pem");
    fs::write(&path, pem)?;
    Ok((dir, path))
}

/// A bare planning remote seeded with the fixture planning repo, on `main`.
fn planning_remote(tmp: &Path) -> Res<PathBuf> {
    fn copy(from: &Path, to: &Path) -> std::io::Result<()> {
        fs::create_dir_all(to)?;
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            let target = to.join(entry.file_name());
            if entry.file_type()?.is_dir() {
                copy(&entry.path(), &target)?;
            } else {
                fs::copy(entry.path(), target)?;
            }
        }
        Ok(())
    }
    let seed = tmp.join("seed");
    copy(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/planning"),
        &seed,
    )?;
    git(&seed, &["init", "-q", "-b", BRANCH])?;
    git(&seed, &["config", "user.name", "seed"])?;
    git(&seed, &["config", "user.email", "seed@example.test"])?;
    git(&seed, &["config", "commit.gpgsign", "false"])?;
    git(&seed, &["add", "-A"])?;
    git(&seed, &["commit", "-q", "-m", "chore: the fixture"])?;
    let remote = tmp.join("remote.git");
    fs::create_dir_all(&remote)?;
    git(&remote, &["init", "-q", "--bare", "-b", BRANCH])?;
    git(
        &seed,
        &["push", "-q", &posix(&remote), &format!("HEAD:{BRANCH}")],
    )?;
    Ok(remote)
}

/// Whether the remote's `main` has files under `_state/`: the state sync has flushed.
fn state_pushed(remote: &Path) -> bool {
    git(remote, &["ls-tree", "-r", "--name-only", BRANCH])
        .is_ok_and(|files| files.lines().any(|f| f.starts_with("_state/")))
}

async fn until(what: &str, mut done: impl AsyncFnMut() -> bool) -> Res<()> {
    for _ in 0..600 {
        if done().await {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err(format!("timed out waiting for {what}").into())
}

#[tokio::test]
async fn the_composition_runs_all_four_tasks_and_stops_on_cancel() -> Res<()> {
    let tmp = tempfile::tempdir()?;
    let remote = planning_remote(tmp.path())?;
    let data = tmp.path().join("data");
    let text = fixture("full.toml", &data, &posix(&remote))?
        .replace("branch = \"trunk\"", "branch = \"main\"")
        .replace("shutdown_grace_secs = 45", "shutdown_grace_secs = 2");
    let config = Config::from_toml(&text)?;
    let db = TestDb::create().await?;
    let (_key_dir, key) = key_file()?;
    let key = key.to_string_lossy().into_owned();
    let lookup = move |name: &str| match name {
        "LOOM_GITHUB_APP_ID" => Some(APP_ID.to_owned()),
        "LOOM_GITHUB_APP_KEY_FILE" => Some(key.clone()),
        _ => None,
    };
    let gate = Deps::production(
        &GateConfig::resolve(Some(clone_path(&data)), Some(data.clone()), &lookup)?,
        &lookup,
    )
    .await?;
    let ports = Ports {
        pool: db.pool().clone(),
        gh: Gh::new("LOOM_TEST_UNUSED_TOKEN"),
        planning_gh: Gh::new("LOOM_TEST_UNUSED_TOKEN"),
        launcher: LocalLauncher::new("true"),
        capturer: Arc::new(LocalCapturer::new(env!("CARGO_BIN_EXE_loom"))),
        driver_settings: loom::driver::Settings {
            loom_program: env!("CARGO_BIN_EXE_loom").to_owned(),
            placement: loom::driver::Placement::Host,
            max_document_bytes: loom_run::check::DEFAULT_MAX_DOCUMENT_BYTES,
        },
        prices: None,
        gate,
        sweep: no_sweep(),
        // The planning token authenticates every planning-repo call (a local path ignores it).
        git_auth: GitAuth::with_token_var("SHOP_PLANNING_TOKEN")
            .with_env_source(|_| Some("planning-token".to_owned())),
    };
    let _ = ANSWER;
    let server = assemble(&config, Arc::new(StandIn::default()), ports).await?;
    let cancel = CancellationToken::new();
    let task = tokio::spawn(server.run(cancel.clone()));

    // The poller and the reconciler: the clone is made, and the first pass takes in the epic.
    let states = StateStore::new(db.pool().clone());
    until("the reconciler to take items in", async || {
        states
            .snapshot("shop")
            .await
            .is_ok_and(|items| !items.is_empty())
    })
    .await?;
    assert!(clone_path(&data).join(".git").exists());
    // The state sync, in a clone of its own: it flushes the new states to the planning repo.
    until("the state sync to push", async || state_pushed(&remote)).await?;
    assert!(data.join("state-sync/.git").exists());
    // The audit task read the plan at its start and still runs: a task that ended would have
    // stopped the others (see `ends`), and the server is still up.
    assert!(!task.is_finished());

    cancel.cancel();
    let ended = tokio::time::timeout(Duration::from_secs(30), task).await??;
    ended?;
    db.drop_db().await?;
    Ok(())
}

#[tokio::test]
async fn a_planning_url_without_owner_and_repo_is_refused_at_assembly() -> Res<()> {
    let tmp = tempfile::tempdir()?;
    let text = fixture("no-decider.toml", tmp.path(), "planning")?;
    let config = Config::from_toml(&text)?;
    let db = TestDb::create().await?;
    let (_key_dir, key) = key_file()?;
    let key = key.to_string_lossy().into_owned();
    let lookup = move |name: &str| match name {
        "LOOM_GITHUB_APP_ID" => Some(APP_ID.to_owned()),
        "LOOM_GITHUB_APP_KEY_FILE" => Some(key.clone()),
        _ => None,
    };
    let gate = Deps::production(
        &GateConfig::resolve(None, Some(tmp.path().to_owned()), &lookup)?,
        &lookup,
    )
    .await?;
    let ports = Ports {
        pool: db.pool().clone(),
        gh: Gh::new("LOOM_TEST_UNUSED_TOKEN"),
        planning_gh: Gh::new("LOOM_TEST_UNUSED_TOKEN"),
        launcher: LocalLauncher::new("true"),
        capturer: Arc::new(LocalCapturer::new(env!("CARGO_BIN_EXE_loom"))),
        driver_settings: loom::driver::Settings::default(),
        prices: None,
        gate,
        sweep: no_sweep(),
        git_auth: GitAuth::ambient(),
    };
    let error = assemble(&config, Arc::new(StandIn::default()), ports)
        .await
        .err()
        .ok_or("it assembled")?;
    assert!(matches!(error, ServeError::PlanningUrl), "{error}");
    db.drop_db().await?;
    Ok(())
}

#[tokio::test]
async fn sigterm_and_sigint_cancel_the_server() -> Res<()> {
    for signal in ["-TERM", "-INT"] {
        let cancel = CancellationToken::new();
        cancel_on_signals(cancel.clone())?;
        let status = Command::new("kill")
            .args([signal, &std::process::id().to_string()])
            .status()?;
        assert!(status.success());
        tokio::time::timeout(Duration::from_secs(10), cancel.cancelled()).await?;
    }
    Ok(())
}

/// `production` stops at its start with exactly `message`.
#[cfg(target_os = "linux")]
async fn refuses(
    config: &Config,
    gate: &GateConfig,
    lookup: &(dyn Fn(&str) -> Option<String> + Sync),
    message: &str,
) -> Res<()> {
    let error = production(
        config,
        gate,
        Arc::new(StandIn::default()),
        lookup,
        CancellationToken::new(),
    )
    .await
    .err()
    .ok_or("it ran")?;
    assert_eq!(error.to_string(), message);
    Ok(())
}

/// The variables of `full.toml` and of the App, for a production server on the database `db`.
#[cfg(target_os = "linux")]
fn variables(
    db: &TestDb,
    key: &Path,
    worker_token: &'static str,
) -> Res<impl Fn(&str) -> Option<String> + Sync + use<>> {
    let base = std::env::var("LOOM_TEST_DATABASE_URL")?;
    let url = format!(
        "{}/{}",
        base.rsplit_once('/').ok_or("no database")?.0,
        db.name()
    );
    let key = key.to_string_lossy().into_owned();
    Ok(move |name: &str| match name {
        "SHOP_DATABASE_URL" => Some(url.clone()),
        "SHOP_CLAUDE_TOKEN" => Some("claude-token".to_owned()),
        "SHOP_WORKER_GITHUB_TOKEN" => Some(worker_token.to_owned()),
        "SHOP_PLANNING_TOKEN" => Some("planning-token".to_owned()),
        "LOOM_GITHUB_APP_ID" => Some(APP_ID.to_owned()),
        "LOOM_GITHUB_APP_KEY_FILE" => Some(key.clone()),
        _ => None,
    })
}

/// The production path on a throwaway database, a planning remote on disk, and a `podman` that
/// does nothing: it migrates, builds the gate and the launcher, sweeps, runs and stops on cancel.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn production_builds_its_parts_from_the_named_variables_and_runs() -> Res<()> {
    let tmp = tempfile::tempdir()?;
    let remote = planning_remote(tmp.path())?;
    let data = tmp.path().join("data");
    let text = fixture("full.toml", &data, &posix(&remote))?
        .replace("branch = \"trunk\"", "branch = \"main\"")
        .replace("shutdown_grace_secs = 45", "shutdown_grace_secs = 2")
        .replace("/usr/bin/podman", "/usr/bin/true")
        // A price list that cannot be fetched: the server goes on without one.
        .replace(
            "[run]",
            "[run]
prices = { url = \"http://127.0.0.1:1/prices.json\" }",
        );
    let config = Config::from_toml(&text)?;
    let db = TestDb::create().await?;
    let (_key_dir, key) = key_file()?;
    let lookup = variables(&db, &key, "worker-token")?;
    let gate = gate_config(&config, &lookup)?;
    // A missing variable is named, and only its name; a token is read at the start, so a missing
    // one stops the server there.
    for var in [
        "SHOP_CLAUDE_TOKEN",
        "SHOP_WORKER_GITHUB_TOKEN",
        "SHOP_PLANNING_TOKEN",
    ] {
        let without = |name: &str| (name != var).then(|| lookup(name)).flatten();
        let message = format!("the environment variable {var} is not set");
        refuses(&config, &gate, &without, &message).await?;
    }
    // An unreachable database is named by its variable, not its URL.
    let nowhere = |name: &str| match name {
        "SHOP_DATABASE_URL" => Some("postgres://loom:hunter2@127.0.0.1:1/none".to_owned()),
        other => lookup(other),
    };
    let message = "cannot connect to the database of SHOP_DATABASE_URL";
    refuses(&config, &gate, &nowhere, message).await?;

    let cancel = CancellationToken::new();
    let states = StateStore::new(db.pool().clone());
    let stopper = async {
        let taken = until("the production server to take items in", async || {
            states
                .snapshot("shop")
                .await
                .is_ok_and(|items| !items.is_empty())
        })
        .await;
        cancel.cancel();
        taken
    };
    let (ran, taken) = tokio::join!(
        production(
            &config,
            &gate,
            Arc::new(StandIn::default()),
            &lookup,
            cancel.clone()
        ),
        stopper
    );
    ran?;
    taken?;
    db.drop_db().await?;
    Ok(())
}

// The audit of a private component signs in with the workers' token that production was given: with
// the machine's own credentials, which a server does not have, it would never get a clone.
// AC: TU-06.4
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
async fn production_audits_a_private_component_with_the_workers_token() -> Res<()> {
    let tmp = tempfile::tempdir()?;
    // The component's repository, behind a server that wants the token.
    let served = tmp.path().join("served");
    let component = served.join("shop/web.git");
    fs::create_dir_all(&component)?;
    git(&component, &["init", "-q", "--bare", "-b", BRANCH])?;
    let remote = planning_remote(tmp.path())?;
    git(
        &remote,
        &[
            "push",
            "-q",
            &posix(&component),
            &format!("{BRANCH}:{BRANCH}"),
        ],
    )?;
    let url = format!("{}/shop/web.git", private_remote::serve(served)?);
    assert!(
        GitAuth::ambient().tip(None, &url, BRANCH).await.is_err(),
        "the repository is not private"
    );
    let tip = private_remote::token().tip(None, &url, BRANCH).await?;
    assert!(tip.is_some());
    let seed = tmp.path().join("seed");
    let toml = seed.join("components/web/component.toml");
    let text = fs::read_to_string(&toml)?;
    let named = text.replace("git@example.com:shop/web.git", &url);
    assert_ne!(named, text);
    fs::write(&toml, named)?;
    git(
        &seed,
        &["commit", "-q", "-am", "chore: a private repository"],
    )?;
    git(
        &seed,
        &["push", "-q", &posix(&remote), &format!("HEAD:{BRANCH}")],
    )?;

    let data = tmp.path().join("data");
    let text = fixture("full.toml", &data, &posix(&remote))?
        .replace("branch = \"trunk\"", "branch = \"main\"")
        .replace("shutdown_grace_secs = 45", "shutdown_grace_secs = 2")
        .replace("paused_poll_secs = 90", "paused_poll_secs = 1")
        .replace("/usr/bin/podman", "/usr/bin/true")
        .replace(
            "[run]",
            "[run]\nprices = { url = \"http://127.0.0.1:1/prices.json\" }",
        );
    let config = Config::from_toml(&text)?;
    let db = TestDb::create().await?;
    // Paused for drift: no worker starts, and the audit asks for the component's head at once.
    ComponentStore::new(db.pool().clone())
        .change(&PauseRequest {
            component: ComponentRef {
                project: "shop".into(),
                component: "web".into(),
            },
            change: PauseChange::Pause(PauseCause::Drift {
                rules: ["R2".to_owned()].into(),
            }),
            actor: Actor::Loom,
            idempotency_key: "drift".into(),
        })
        .await?;
    let (_key_dir, key) = key_file()?;
    let lookup = variables(&db, &key, private_remote::TOKEN)?;
    let gate = gate_config(&config, &lookup)?;
    let cancel = CancellationToken::new();
    let clone = data.join("clones/web/HEAD");
    let stopper = async {
        let cloned = until("the audit's clone", async || clone.is_file()).await;
        cancel.cancel();
        cloned
    };
    let decider = Arc::new(StandIn::default());
    let (ran, cloned) = tokio::join!(
        production(&config, &gate, decider, &lookup, cancel.clone()),
        stopper
    );
    ran?;
    cloned?;
    db.drop_db().await?;
    Ok(())
}

/// A git auth whose token variable is not set.
fn no_token() -> GitAuth {
    GitAuth::with_token_var("SHOP_PLANNING_TOKEN").with_env_source(|_| None)
}

#[tokio::test]
async fn the_poller_and_the_state_sync_sign_in_with_the_planning_token() -> Res<()> {
    let tmp = tempfile::tempdir()?;
    let remote = planning_remote(tmp.path())?;
    let poller = Poller::new(PollConfig {
        project: "shop".into(),
        remote: posix(&remote),
        branch: BRANCH.into(),
        clone: tmp.path().join("poll"),
    })
    .with_auth(no_token());
    let error = poller.poll().await.err().ok_or("it polled")?;
    assert!(
        matches!(&error, PollError::MissingToken { var } if var == "SHOP_PLANNING_TOKEN"),
        "{error}"
    );
    assert!(
        !tmp.path().join("poll").exists(),
        "git was reached without the token"
    );

    let db = TestDb::create().await?;
    let sync = StateSync::new(
        StateStore::new(db.pool().clone()),
        SyncConfig {
            project: "shop".into(),
            clone: tmp.path().join("sync"),
            remote: "origin".into(),
            branch: BRANCH.into(),
            interval: Duration::from_secs(1),
        },
        Arc::new(SystemClock),
    )
    .with_auth(no_token());
    fs::create_dir_all(tmp.path().join("sync"))?;
    let error = sync.flush().await.err().ok_or("it flushed")?;
    assert!(
        matches!(&error, SyncError::MissingToken { var } if var == "SHOP_PLANNING_TOKEN"),
        "{error}"
    );
    db.drop_db().await?;
    Ok(())
}
