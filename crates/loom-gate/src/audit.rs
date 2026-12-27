//! The audit: the rule trait, the input every rule reads, and the run over the registered rules.
//!
//! The audit reads the default branch head and the repository's GitHub settings
//! (`docs/repo-contract.md`). [`build_audit_input`] is the one place an [`AuditInput`] is made;
//! the rules themselves live in [`crate::rules::audit`], registered in `AUDIT_RULES`.

use std::collections::BTreeSet;

use crate::config::{LoomFiles, read_loom_files};
use crate::ports::{BoxFuture, GithubFacts, GithubReader};
use crate::repo::{Checkout, RepoId};
use crate::report::{CouldNotJudge, Report, RuleId, RuleResult};
use crate::{GateError, secrets};

pub use crate::rules::audit::AUDIT_RULES;
pub use secrets::SecretScan;

/// The planning repo and the component, for the rules that read stories (R4, R7).
#[derive(Debug, Clone)]
pub struct PlanContext<'a> {
    /// The planning repo, read.
    pub repo: &'a loom_plan::PlanningRepo,
    /// The component's id.
    pub component: String,
    /// The keys of the component's stories whose state is `merged`.
    pub merged_stories: BTreeSet<String>,
}

/// Everything the audit rules read, gathered once.
#[derive(Debug)]
pub struct AuditInput<'a> {
    /// The clone.
    pub checkout: &'a Checkout,
    /// The default branch head, a full sha.
    pub commit: String,
    /// Every file the commit tracks.
    pub files: Vec<String>,
    /// The `.loom/` files of the commit.
    pub loom: LoomFiles,
    /// What GitHub says: settings, protection and the check runs on the commit.
    pub github: GithubFacts,
    /// The Loom GitHub App's id.
    pub app_id: u64,
    /// The planning repo, when the audit has one.
    pub plan: Option<PlanContext<'a>>,
    /// How R10 runs gitleaks.
    pub secret_scan: SecretScan,
}

impl AuditInput<'_> {
    /// Whether the commit tracks the file `path`.
    #[must_use]
    pub fn has_file(&self, path: &str) -> bool {
        self.files.iter().any(|f| f == path)
    }

    /// The text of the tracked file `path` (bad UTF-8 is replaced); `None` when there is none.
    ///
    /// # Errors
    /// [`CouldNotJudge`] with the message of the git failure: the rule can't judge the file.
    pub async fn read_text(&self, path: &str) -> Result<Option<String>, CouldNotJudge> {
        self.checkout
            .read(&self.commit, path)
            .await
            .map(|bytes| bytes.map(|b| String::from_utf8_lossy(&b).into_owned()))
            .map_err(|e| CouldNotJudge(format!("could not read `{path}`: {e}")))
    }
}

/// One audit rule. Rules only read the input.
pub trait AuditRule: Send + Sync {
    /// The rule.
    fn id(&self) -> RuleId;

    /// Judges the input.
    fn check<'a>(&'a self, input: &'a AuditInput<'a>) -> BoxFuture<'a, RuleResult>;
}

/// Runs every registered rule and gathers the results in rule order.
pub async fn run_audit(input: &AuditInput<'_>) -> Report {
    let mut results = Vec::with_capacity(AUDIT_RULES.len());
    for rule in AUDIT_RULES {
        results.push(rule.check(input).await);
    }
    Report::new(results)
}

/// Builds the input of an audit of `branch` of `repo`: resolves the branch head in `checkout`,
/// lists its files, reads its `.loom/` files and asks `github` for the repository's facts on that
/// commit. Used by `loom audit` and by the nightly audit task.
///
/// # Errors
/// [`GateError`] when the branch doesn't resolve, git fails or GitHub can't answer.
pub async fn build_audit_input<'a>(
    checkout: &'a Checkout,
    repo: &RepoId,
    branch: &str,
    github: &dyn GithubReader,
    app_id: u64,
    plan: Option<PlanContext<'a>>,
    secret_scan: SecretScan,
) -> Result<AuditInput<'a>, GateError> {
    // The branch, never a tag of its name.
    let commit = checkout.resolve(&format!("refs/heads/{branch}")).await?;
    let files = checkout.files(&commit).await?;
    let loom = read_loom_files(checkout, &commit).await?;
    let github = github.repo_facts(repo, branch, &commit).await?;
    Ok(AuditInput {
        checkout,
        commit,
        files,
        loom,
        github,
        app_id,
        plan,
        secret_scan,
    })
}
