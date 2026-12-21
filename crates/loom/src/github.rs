//! Loom's own pull-request operations, through the `gh` CLI (T5): the slicing PR (R-o), the PR
//! state (R-p), the "Loom" section of a PR body (R-n), a failed attempt's PR (R-f).
//!
//! [`Gh`] runs `gh` with `tokio::process`. The token is the value of the environment variable
//! whose *name* [`Gh::new`] got; each call reads it and hands it to the child as `GH_TOKEN`, in
//! the child's environment only (T8): never an argument, never in an error (stderr is scrubbed of
//! it), never in `Debug` output.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::Path;
use std::process::{ExitStatus, Stdio};
use std::sync::Arc;

use loom_core::decider::BoxFuture;
use loom_run::check::{CheckError, PR_JSON_FIELDS, PrView as PrFacts};
use tokio::process::Command;

use crate::verdict::PrView;

/// Why a `gh` call did not give what was asked for.
#[derive(Debug, thiserror::Error)]
pub enum GithubError {
    /// The environment variable that names the token is not set (or empty).
    #[error("the token variable `{var}` is not set")]
    MissingToken {
        /// The variable's name.
        var: String,
    },
    /// `gh` could not be started.
    #[error("cannot start `{command}`: {source}")]
    Spawn {
        /// The command, such as `gh pr merge`.
        command: String,
        /// Why it did not start.
        #[source]
        source: std::io::Error,
    },
    /// `gh` ran and failed.
    #[error("`{command}` failed ({status}): {stderr}")]
    Failed {
        /// The command, such as `gh pr merge`.
        command: String,
        /// How it ended.
        status: String,
        /// What it said on stderr, without the token.
        stderr: String,
    },
    /// `gh` succeeded but printed something else than was asked for.
    #[error("`{command}` printed something unreadable: {reason}")]
    Unreadable {
        /// The command, such as `gh pr create`.
        command: String,
        /// What is wrong with the output.
        reason: String,
    },
}

type EnvSource = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// The `gh` CLI with a token.
#[derive(Clone)]
pub struct Gh {
    token_var: String,
    program: OsString,
    env: BTreeMap<String, String>,
    source: EnvSource,
}

impl std::fmt::Debug for Gh {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Gh")
            .field("token_var", &self.token_var)
            .field("program", &self.program)
            .finish_non_exhaustive()
    }
}

impl Gh {
    /// A client that takes its token from the environment variable `token_var` on every call.
    #[must_use]
    pub fn new(token_var: impl Into<String>) -> Self {
        Self {
            token_var: token_var.into(),
            program: "gh".into(),
            env: BTreeMap::new(),
            source: Arc::new(|name| std::env::var(name).ok()),
        }
    }

    /// Runs this program instead of `gh` from `PATH` (tests: the fake `gh`).
    #[must_use]
    pub fn with_program(mut self, program: impl Into<OsString>) -> Self {
        self.program = program.into();
        self
    }

    /// Sets a variable in every child's environment (tests: the fake's files).
    #[must_use]
    pub fn with_env(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.env.insert(name.into(), value.into());
        self
    }

    /// Reads the token variable through `source` instead of the process environment (tests: no
    /// test may set a process variable).
    #[must_use]
    pub fn with_env_source(
        mut self,
        source: impl Fn(&str) -> Option<String> + Send + Sync + 'static,
    ) -> Self {
        self.source = Arc::new(source);
        self
    }

    /// Opens a pull request from `head` into `base` for the repository checked out in `dir`;
    /// returns its number.
    ///
    /// # Errors
    ///
    /// [`GithubError`] when `gh` fails or does not print the new PR's URL.
    pub async fn create(
        &self,
        dir: &Path,
        base: &str,
        head: &str,
        title: &str,
        body: &str,
    ) -> Result<u64, GithubError> {
        let args = [
            "pr", "create", "--base", base, "--head", head, "--title", title, "--body", body,
        ];
        let out = self.run(Some(dir), &args).await?;
        out.trim()
            .lines()
            .last()
            .and_then(|url| url.trim().rsplit('/').next())
            .and_then(|n| n.parse().ok())
            .ok_or_else(|| GithubError::Unreadable {
                command: command_name(&args),
                reason: format!("no pull request URL in {:?}", out.trim()),
            })
    }

    /// The facts of pull request `number` of `repo` (`owner/name`).
    ///
    /// # Errors
    ///
    /// [`GithubError`] when `gh` fails or its JSON is not a pull request.
    pub async fn view(&self, repo: &str, number: u64) -> Result<PrFacts, GithubError> {
        let number = number.to_string();
        let args = [
            "pr",
            "view",
            &number,
            "--repo",
            repo,
            "--json",
            PR_JSON_FIELDS,
        ];
        let out = self.run(None, &args).await?;
        parse(&args, &out)
    }

    /// The pull request whose head is the branch `head` of `repo`; `None` when it has none. When a
    /// branch has had several, the one `gh` names for it: the open one, else the latest.
    ///
    /// # Errors
    ///
    /// [`GithubError`] when `gh` fails (other than that no pull request exists) or its JSON is not
    /// a pull request.
    pub async fn find(&self, repo: &str, head: &str) -> Result<Option<PrFacts>, GithubError> {
        let args = ["pr", "view", head, "--repo", repo, "--json", PR_JSON_FIELDS];
        match self.run(None, &args).await {
            Ok(out) => parse(&args, &out).map(Some),
            Err(GithubError::Failed { stderr, .. })
                if stderr.contains("no pull requests found") =>
            {
                Ok(None)
            }
            Err(e) => Err(e),
        }
    }

    /// The commit a merged pull request `number` of `repo` made on its base branch; `None` while it
    /// is not merged.
    ///
    /// # Errors
    ///
    /// [`GithubError`] when `gh` fails or its JSON is not what was asked for.
    pub async fn merge_commit(
        &self,
        repo: &str,
        number: u64,
    ) -> Result<Option<String>, GithubError> {
        #[derive(serde::Deserialize)]
        struct Commit {
            oid: String,
        }
        #[derive(serde::Deserialize)]
        struct Merged {
            #[serde(rename = "mergeCommit")]
            merge_commit: Option<Commit>,
        }
        let number = number.to_string();
        let args = [
            "pr",
            "view",
            &number,
            "--repo",
            repo,
            "--json",
            "mergeCommit",
        ];
        let out = self.run(None, &args).await?;
        let merged: Merged = serde_json::from_str(&out).map_err(|e| GithubError::Unreadable {
            command: command_name(&args),
            reason: e.to_string(),
        })?;
        Ok(merged.merge_commit.map(|c| c.oid))
    }

    /// Replaces the body of pull request `number` of `repo`.
    ///
    /// # Errors
    ///
    /// [`GithubError`] when `gh` fails.
    pub async fn edit_body(&self, repo: &str, number: u64, body: &str) -> Result<(), GithubError> {
        let number = number.to_string();
        self.run(
            None,
            &["pr", "edit", &number, "--repo", repo, "--body", body],
        )
        .await
        .map(drop)
    }

    /// Closes pull request `number` of `repo` with `comment`.
    ///
    /// # Errors
    ///
    /// [`GithubError`] when `gh` fails.
    pub async fn close(&self, repo: &str, number: u64, comment: &str) -> Result<(), GithubError> {
        let number = number.to_string();
        self.run(
            None,
            &["pr", "close", &number, "--repo", repo, "--comment", comment],
        )
        .await
        .map(drop)
    }

    /// Squash-merges pull request `number` of `repo`.
    ///
    /// # Errors
    ///
    /// [`GithubError`] when `gh` fails.
    pub async fn merge_squash(&self, repo: &str, number: u64) -> Result<(), GithubError> {
        let number = number.to_string();
        self.run(None, &["pr", "merge", &number, "--repo", repo, "--squash"])
            .await
            .map(drop)
    }

    /// Runs `gh <args>` (in `dir`) with the token; returns its stdout.
    async fn run(&self, dir: Option<&Path>, args: &[&str]) -> Result<String, GithubError> {
        let command = command_name(args);
        let token = (self.source)(&self.token_var)
            .filter(|t| !t.is_empty())
            .ok_or_else(|| GithubError::MissingToken {
                var: self.token_var.clone(),
            })?;
        let mut cmd = Command::new(&self.program);
        cmd.args(args)
            .envs(&self.env)
            .env("GH_TOKEN", &token)
            .stdin(Stdio::null())
            .kill_on_drop(true);
        if let Some(dir) = dir {
            cmd.current_dir(dir);
        }
        tracing::debug!(%command, "running gh");
        let out = cmd.output().await.map_err(|source| GithubError::Spawn {
            command: command.clone(),
            source,
        })?;
        if !out.status.success() {
            return Err(GithubError::Failed {
                command,
                status: describe(out.status),
                stderr: String::from_utf8_lossy(&out.stderr)
                    .replace(&token, "***")
                    .trim()
                    .to_owned(),
            });
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }
}

/// The verdict's client: the PR of the branch checked out in `work`, from `gh pr view` there.
impl PrView for Gh {
    fn pr<'a>(&'a self, work: &'a Path) -> BoxFuture<'a, Result<Option<PrFacts>, CheckError>> {
        Box::pin(async move {
            let args = ["pr", "view", "--json", PR_JSON_FIELDS];
            match self.run(Some(work), &args).await {
                Ok(out) => parse(&args, &out)
                    .map(Some)
                    .map_err(|e| CheckError::Gh(e.to_string())),
                Err(GithubError::Failed { stderr, .. })
                    if stderr.contains("no pull requests found") =>
                {
                    Ok(None)
                }
                Err(e) => Err(CheckError::Gh(e.to_string())),
            }
        })
    }
}

fn parse(args: &[&str], json: &str) -> Result<PrFacts, GithubError> {
    serde_json::from_str(json).map_err(|e| GithubError::Unreadable {
        command: command_name(args),
        reason: e.to_string(),
    })
}

/// `gh pr merge` for the arguments `pr merge 7 ...`: the program and its subcommand.
fn command_name(args: &[&str]) -> String {
    let sub: Vec<&str> = args.iter().take(2).copied().collect();
    format!("gh {}", sub.join(" "))
}

fn describe(status: ExitStatus) -> String {
    status
        .code()
        .map_or_else(|| "killed by a signal".to_owned(), |c| format!("exit {c}"))
}
