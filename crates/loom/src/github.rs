//! Loom's own pull-request operations, through the `gh` CLI (T5): the slicing PR (R-o), the PR
//! state (R-p), the "Loom" section of a PR body (R-n), a failed attempt's PR (R-f).
//!
//! [`Gh`] runs `gh` with `tokio::process`. The token is the value of the environment variable
//! whose *name* [`Gh::new`] got; each call reads it and hands it to the child as `GH_TOKEN`, in
//! the child's environment only (T8): never an argument, never in an error (stderr is scrubbed of
//! it), never in `Debug` output.
//!
//! `gh` never runs in a worker's clone (decision 0058, umbrella §3.2): a clone is the worker's, and
//! `gh` would read its git config and remotes. Every call names its repository (`--repo
//! owner/name`) and its pull request by number or branch, runs in a folder Loom owns
//! ([`Gh::with_home`]), and gets a cleared environment: `PATH`, that folder as `HOME` and
//! `GH_CONFIG_DIR`, and `GH_TOKEN`, nothing else of Loom's.
//!
//! Bodies and comments go in on stdin, never as an argument: Linux takes at most 128 KiB in one, and a
//! body may be longer. The commands work with `gh` 2.46, which Debian trixie has: its `gh pr edit`
//! asks GitHub for the retired classic projects and fails (cli/cli#11983), so a body is edited through
//! the REST API.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Output, Stdio};
use std::sync::Arc;
use std::time::Duration;

use loom_core::decider::BoxFuture;
use loom_run::check::{CheckError, PR_JSON_FIELDS, PrView as PrFacts};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use crate::verdict::BranchPrs;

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
    /// `gh` did not end within its time limit and was killed.
    #[error("`{command}` did not end within {limit:?}")]
    TimedOut {
        /// The command, such as `gh pr view`.
        command: String,
        /// The limit it ran into.
        limit: Duration,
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

/// How long one `gh` call may take: a few requests of its own to GitHub, none of them big.
const LIMIT: Duration = Duration::from_secs(120);

/// How long the question whether a repository answers may take. It is asked after a failure, which may
/// have waited long already.
const QUESTION_LIMIT: Duration = Duration::from_secs(20);

type EnvSource = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// The `gh` CLI with a token.
#[derive(Clone)]
pub struct Gh {
    token_var: String,
    program: OsString,
    env: BTreeMap<String, String>,
    source: EnvSource,
    home: PathBuf,
    limit: Duration,
    question_limit: Duration,
}

impl std::fmt::Debug for Gh {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Gh")
            .field("token_var", &self.token_var)
            .field("program", &self.program)
            .field("home", &self.home)
            .finish_non_exhaustive()
    }
}

impl Gh {
    /// A client that takes its token from the environment variable `token_var` on every call. It
    /// runs `gh` in `<temp dir>/loom-gh` until [`Gh::with_home`] names Loom's own folder.
    #[must_use]
    pub fn new(token_var: impl Into<String>) -> Self {
        Self {
            token_var: token_var.into(),
            program: "gh".into(),
            env: BTreeMap::new(),
            source: Arc::new(|name| std::env::var(name).ok()),
            home: std::env::temp_dir().join("loom-gh"),
            limit: LIMIT,
            question_limit: QUESTION_LIMIT,
        }
    }

    /// Runs `gh` in `home`, a folder Loom owns (made on the first call), which is also its `HOME`
    /// and its `GH_CONFIG_DIR`: never a clone, never the user's own configuration.
    #[must_use]
    pub fn with_home(mut self, home: impl Into<PathBuf>) -> Self {
        self.home = home.into();
        self
    }

    /// Lets one `gh` call take at most `limit` instead of two minutes.
    #[must_use]
    pub fn with_limit(mut self, limit: Duration) -> Self {
        self.limit = limit;
        self
    }

    /// Waits at most `limit` for the answer to [`Gh::reachable`] instead of 20 seconds (tests).
    #[must_use]
    pub fn with_question_limit(mut self, limit: Duration) -> Self {
        self.question_limit = limit;
        self
    }

    /// The folder `gh` runs in.
    #[must_use]
    pub fn home(&self) -> &Path {
        &self.home
    }

    /// Runs this program instead of `gh` from `PATH` (tests: the fake `gh`).
    #[must_use]
    pub fn with_program(mut self, program: impl Into<OsString>) -> Self {
        self.program = program.into();
        self
    }

    /// Sets a variable in every child's environment, after it is cleared (tests: the fake's files).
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

    /// Whether GitHub answers about `repo` (`owner/name`) now: `gh api repos/<repo>`, under a time limit
    /// of its own.
    pub async fn reachable(&self, repo: &str) -> bool {
        let asking = self.clone().with_limit(self.limit.min(self.question_limit));
        let path = format!("repos/{repo}");
        asking.run(&["api", &path, "--silent"]).await.is_ok()
    }

    /// Opens a pull request of `repo` (`owner/name`) from the branch `head` into `base`; returns
    /// its number.
    ///
    /// # Errors
    ///
    /// [`GithubError`] when `gh` fails or does not print the new PR's URL.
    pub async fn create(
        &self,
        repo: &str,
        base: &str,
        head: &str,
        title: &str,
        body: &str,
    ) -> Result<u64, GithubError> {
        let args = [
            "pr",
            "create",
            "--repo",
            repo,
            "--base",
            base,
            "--head",
            head,
            "--title",
            title,
            "--body-file",
            "-",
        ];
        let out = self.run_with(&args, Some(body)).await?;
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
        let out = self.run(&args).await?;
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
        match self.run(&args).await {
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
        let out = self.run(&args).await?;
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
        let path = format!("repos/{repo}/pulls/{number}");
        let fields = serde_json::json!({ "body": body }).to_string();
        let args = [
            "api", "--method", "PATCH", &path, "--silent", "--input", "-",
        ];
        self.run_with(&args, Some(&fields)).await.map(drop)
    }

    /// Closes pull request `number` of `repo`, after a `comment` on it that says why (`gh pr close`
    /// takes a comment only as an argument).
    ///
    /// # Errors
    ///
    /// [`GithubError`] when `gh` fails.
    pub async fn close(&self, repo: &str, number: u64, comment: &str) -> Result<(), GithubError> {
        let number = number.to_string();
        let say = ["pr", "comment", &number, "--repo", repo, "--body-file", "-"];
        self.run_with(&say, Some(comment)).await?;
        self.run(&["pr", "close", &number, "--repo", repo])
            .await
            .map(drop)
    }

    /// Squash-merges pull request `number` of `repo`, only while its head is the commit `head`: what
    /// was looked at is what is merged.
    ///
    /// # Errors
    ///
    /// [`GithubError`] when `gh` fails.
    pub async fn merge_squash(
        &self,
        repo: &str,
        number: u64,
        head: &str,
    ) -> Result<(), GithubError> {
        let number = number.to_string();
        let args = [
            "pr",
            "merge",
            &number,
            "--repo",
            repo,
            "--squash",
            "--match-head-commit",
            head,
        ];
        self.run(&args).await.map(drop)
    }

    /// [`Gh::run_with`] without anything on stdin.
    async fn run(&self, args: &[&str]) -> Result<String, GithubError> {
        self.run_with(args, None).await
    }

    /// Runs `gh <args>` in Loom's folder, with a cleared environment, the token and `text` on its
    /// stdin; returns its stdout.
    async fn run_with(&self, args: &[&str], text: Option<&str>) -> Result<String, GithubError> {
        let command = command_name(args);
        let token = (self.source)(&self.token_var)
            .filter(|t| !t.is_empty())
            .ok_or_else(|| GithubError::MissingToken {
                var: self.token_var.clone(),
            })?;
        let spawn = |source| GithubError::Spawn {
            command: command.clone(),
            source,
        };
        let config = self.home.join("config");
        tokio::fs::create_dir_all(&config).await.map_err(spawn)?;
        let mut cmd = Command::new(&self.program);
        cmd.args(args)
            .current_dir(&self.home)
            .env_clear()
            .env("HOME", &self.home)
            .env("GH_CONFIG_DIR", &config)
            .envs(&self.env)
            .env("GH_TOKEN", &token)
            .stdin(if text.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        if let Some(path) = std::env::var_os("PATH") {
            cmd.env("PATH", path);
        }
        // Windows does not start a process without it; Loom's server is Unix only.
        #[cfg(windows)]
        if let Some(root) = std::env::var_os("SYSTEMROOT") {
            cmd.env("SYSTEMROOT", root);
        }
        tracing::debug!(%command, "running gh");
        // On a time-out the call's future goes, and its process with it (`kill_on_drop`).
        let Ok(out) = tokio::time::timeout(self.limit, output(&mut cmd, text)).await else {
            return Err(GithubError::TimedOut {
                command,
                limit: self.limit,
            });
        };
        let out = out.map_err(spawn)?;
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

/// The verdict's client: the pull request of a branch of a repository, by name (`gh pr view
/// <branch> --repo <repo>`), never from the run's clone.
impl BranchPrs for Gh {
    fn of_branch<'a>(
        &'a self,
        repo: &'a str,
        branch: &'a str,
    ) -> BoxFuture<'a, Result<Option<PrFacts>, CheckError>> {
        Box::pin(async move {
            self.find(repo, branch).await.map_err(|error| match error {
                GithubError::MissingToken { .. } | GithubError::Spawn { .. } => {
                    CheckError::NotRun(error.to_string())
                }
                GithubError::Failed { .. }
                | GithubError::TimedOut { .. }
                | GithubError::Unreadable { .. } => CheckError::Gh(error.to_string()),
            })
        })
    }
}

fn parse(args: &[&str], json: &str) -> Result<PrFacts, GithubError> {
    serde_json::from_str(json).map_err(|e| GithubError::Unreadable {
        command: command_name(args),
        reason: e.to_string(),
    })
}

/// Runs `cmd` to its end with `text` on its stdin. Both ends move at once, so that neither waits for
/// the other on a full pipe.
async fn output(cmd: &mut Command, text: Option<&str>) -> std::io::Result<Output> {
    let mut child = cmd.spawn()?;
    let stdin = child.stdin.take();
    let write = async {
        if let (Some(mut stdin), Some(text)) = (stdin, text) {
            // A `gh` that ended without reading it says why on its own.
            let _ = stdin.write_all(text.as_bytes()).await;
        }
    };
    let (out, ()) = tokio::join!(child.wait_with_output(), write);
    out
}

/// `gh pr merge` for the arguments `pr merge 7 ...`, `gh api` for `api --method ...`: the program and
/// its subcommand.
fn command_name(args: &[&str]) -> String {
    let words = if args.first() == Some(&"api") { 1 } else { 2 };
    let sub: Vec<&str> = args.iter().take(words).copied().collect();
    format!("gh {}", sub.join(" "))
}

fn describe(status: ExitStatus) -> String {
    status
        .code()
        .map_or_else(|| "killed by a signal".to_owned(), |c| format!("exit {c}"))
}
