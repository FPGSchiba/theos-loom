//! The production dependencies of `loom audit` and `loom contract`: the App client from the
//! environment and R4's merged stories from the state store, or an error that says why not.

use std::path::{Path, PathBuf};

use clap::Parser;
use loom::cli::{Cli, Command};
use loom::gate_config::GateConfig;
use loom::gate_deps::{DATABASE_URL_VAR, Deps, PgMergedStories};
use loom::{audit_cmd, contract_cmd};
use loom_store::testing::TestDb;
use tempfile::TempDir;

type Res<T> = Result<T, Box<dyn std::error::Error>>;

const APP_ID: u64 = 4242;
/// A database URL that can't be used (it fails at once, where a refused connection is retried).
const NOWHERE: &str = "postgres://loom:secret-password@127.0.0.1:no-port/none";

/// The throwaway test key of `loom-gate`'s App tests as a `.pem` file in a temporary folder.
fn key_file() -> Res<(TempDir, PathBuf)> {
    let body = include_str!("../../loom-gate/tests/fixtures/github/test-app-key.b64");
    let armour = "RSA PRIVATE KEY";
    let pem = format!(
        "-----BEGIN {armour}-----\n{}\n-----END {armour}-----\n",
        body.trim()
    );
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("app.pem");
    std::fs::write(&path, pem)?;
    Ok((dir, path))
}

/// The environment of a configured App, with `database` as [`DATABASE_URL_VAR`].
fn env(key: &Path, database: Option<&str>) -> impl Fn(&str) -> Option<String> {
    let key = key.to_string_lossy().into_owned();
    let database = database.map(str::to_owned);
    move |name: &str| match name {
        "LOOM_GITHUB_APP_ID" => Some(APP_ID.to_string()),
        "LOOM_GITHUB_APP_KEY_FILE" => Some(key.clone()),
        DATABASE_URL_VAR => database.clone(),
        _ => None,
    }
}

async fn production(key: &Path, database: Option<&str>) -> anyhow::Result<Deps> {
    let lookup = env(key, database);
    let config = GateConfig::resolve(None, Some("clones".into()), &lookup)?;
    Deps::production(&config, &lookup).await
}

// AC: TU-06.2
#[tokio::test]
async fn production_reads_merged_stories_from_the_state_store() -> Res<()> {
    let db = TestDb::create().await?;
    let (_dir, key) = key_file()?;
    let url = std::env::var("LOOM_TEST_DATABASE_URL")?;
    let url = format!(
        "{}/{}",
        url.rsplit_once('/').ok_or("no database")?.0,
        db.name()
    );
    let deps = production(&key, Some(&url)).await?;
    assert_eq!(deps.app_id, APP_ID);
    assert_eq!(deps.data_dir, Path::new("clones"));
    assert_eq!(deps.clone_url, None);
    assert!(deps.merged.merged("p", "core").await?.is_empty());
    db.drop_db().await?;
    Ok(())
}

// AC: TU-06.2
#[tokio::test]
async fn production_without_a_state_store_fails_r4s_lookup() -> Res<()> {
    let (_dir, key) = key_file()?;
    for database in [None, Some("")] {
        let deps = production(&key, database).await?;
        let error = deps.merged.merged("p", "core").await.err();
        let message = error.ok_or("expected an error")?.to_string();
        assert!(message.contains(DATABASE_URL_VAR), "{message}");
    }
    Ok(())
}

// AC: TU-06.2
#[tokio::test]
async fn an_unreachable_state_store_is_named_without_its_url() -> Res<()> {
    let message = PgMergedStories::connect(NOWHERE)
        .await
        .err()
        .ok_or("expected an error")?
        .to_string();
    assert!(message.contains(DATABASE_URL_VAR), "{message}");
    assert!(!message.contains("secret-password"), "{message}");
    Ok(())
}

// AC: TU-06.2
#[tokio::test]
async fn audit_with_an_unreachable_state_store_names_the_repo() -> Res<()> {
    let (_dir, key) = key_file()?;
    let Some(Command::Audit(args)) = Cli::try_parse_from(["loom", "audit", "acme/pass"])?.command
    else {
        return Err("not an audit".into());
    };
    let result = audit_cmd::execute(&args, &env(&key, Some(NOWHERE)), &mut Vec::new()).await;
    let message = format!("{:#}", result.err().ok_or("expected an error")?);
    assert!(message.contains("cannot audit acme/pass"), "{message}");
    assert!(!message.contains("secret-password"), "{message}");
    Ok(())
}

// AC: TU-06.3
#[tokio::test]
async fn contract_with_an_unreachable_state_store_names_the_pr() -> Res<()> {
    let (_dir, key) = key_file()?;
    let command = ["loom", "contract", "acme/pass", "3"];
    let Some(Command::Contract(args)) = Cli::try_parse_from(command)?.command else {
        return Err("not a contract".into());
    };
    let result = contract_cmd::execute(&args, &env(&key, Some(NOWHERE)), &mut Vec::new()).await;
    let message = format!("{:#}", result.err().ok_or("expected an error")?);
    assert!(
        message.contains("cannot check pull request 3 of acme/pass"),
        "{message}"
    );
    assert!(!message.contains("secret-password"), "{message}");
    Ok(())
}
