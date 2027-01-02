//! Everything the contract rules read of a pull request, gathered once (spec §5.5).

use std::collections::BTreeSet;

use crate::GateError;
use crate::audit::PlanContext;
use crate::config::{LoomFiles, WeakeningConfig, read_loom_files};
use crate::plan_criteria::{StoryCriterion, criteria_of_story, forbidden_paths, known_criteria};
use crate::ports::{ApprovalLookup, GithubReader, PullRequestFacts, RunLookup, RunRecord};
use crate::repo::{Change, ChangeKind, Checkout, CommitInfo, RepoId};
use crate::tags::{Tag, scan_tags};
use crate::weakening::{RatchetOutcome, count, load_rules, threshold_moved};

/// What the planning repo says about the pull request's component and story.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanFacts {
    /// The id of every criterion of every story and epic of the project.
    pub project_criteria: BTreeSet<String>,
    /// The criteria of the story of the run behind the PR, or why they can't be read (the
    /// planning repo lacks the component, or the story the run record names); `None` for a PR
    /// of Jann's.
    pub story_criteria: Option<Result<Vec<StoryCriterion>, String>>,
    /// The component's `forbidden_paths` globs, or why they can't be read.
    pub forbidden: Result<Vec<String>, String>,
}

/// Everything the contract rules read, gathered by [`build_input`].
#[derive(Debug)]
pub struct ContractInput {
    /// The repository.
    pub repo: RepoId,
    /// The pull request as GitHub has it.
    pub pr: PullRequestFacts,
    /// The full sha of the merge base of the PR's base and head.
    pub merge_base: String,
    /// The paths that differ between the merge base and the head; a rename is a deletion and an
    /// addition.
    pub changes: Vec<Change>,
    /// The commits between the merge base and the head, oldest first, without merge commits
    /// (decision 0041).
    pub commits: Vec<CommitInfo>,
    /// The `.loom/` files of the PR's base (§5.3): a PR is never judged by rules it changes.
    pub base_loom: LoomFiles,
    /// The run behind the PR; `None` for a PR of Jann's.
    pub run: Option<RunRecord>,
    /// What the planning repo says; `None` when the check has no planning repo.
    pub plan: Option<PlanFacts>,
    /// Whether Jann approved the PR's current head.
    pub approved: bool,
    /// R6: every enabled weakening rule of the base counted at the merge base and the head, or
    /// the reasons the rules can't be loaded (a `.loom/weakening/` that doesn't parse).
    pub ratchets: Result<Vec<RatchetOutcome>, Vec<String>>,
    /// R6: every threshold that moved the weaker way, or that can't be judged.
    pub threshold_reasons: Vec<String>,
    /// R5: the changed paths the base protects, then the `<file>#<table>` of every protected
    /// table the PR touches. Empty when `.loom/protected.toml` doesn't parse.
    pub protected_touched: Vec<String>,
    /// R4: every criterion id tagged in the head's tracked files. Only gathered for a PR with a
    /// story the planning repo has; empty otherwise.
    pub head_tag_ids: BTreeSet<String>,
    /// R4: the tags in the files the PR adds or changes, read at the head.
    pub changed_file_tags: Vec<Tag>,
}

/// Builds the input of the contract check of pull request `pr` of `repo`: fetches the PR's head
/// (`pull/<pr>/head`) and its base branch into `checkout`, computes the merge base, reads the
/// `.loom/` files at the base, counts the weakening rules at the merge base and the head (R-w),
/// and asks GitHub, Loom's run records and Jann's approvals. The one place a [`ContractInput`]
/// is made. A `.loom/` file that doesn't parse is a reason for the rule that reads it, not an
/// error.
///
/// # Errors
/// [`GateError`] when GitHub or Loom's records can't answer, or git fails.
pub async fn build_input(
    checkout: &Checkout,
    github: &dyn GithubReader,
    runs: &dyn RunLookup,
    approvals: &dyn ApprovalLookup,
    plan: Option<PlanContext<'_>>,
    repo: &RepoId,
    pr: u64,
) -> Result<ContractInput, GateError> {
    let facts = github.pull_request(repo, pr).await?;
    let pull = format!("+refs/pull/{pr}/head:refs/loom/pull/{pr}/head");
    let base_branch = format!("+refs/heads/{0}:refs/remotes/origin/{0}", facts.base_ref);
    checkout.fetch(&[&pull, &base_branch]).await?;
    let base = checkout.resolve(&facts.base_sha).await?;
    let head = checkout.resolve(&facts.head_sha).await?;
    let merge_base = checkout.merge_base(&base, &head).await?;
    let changes = checkout.changes(&merge_base, &head).await?;
    let commits = checkout.commits(&merge_base, &head).await?;
    let base_loom = read_loom_files(checkout, &base).await?;

    let run = runs.run_for_pr(repo, pr).await?;
    let approved = approvals.approved(repo, pr, &facts.head_sha).await?;
    let plan = plan.map(|plan| plan_facts(&plan, run.as_ref()));

    let (ratchets, threshold_reasons) = match &base_loom.weakening {
        Ok(config) => weakening(checkout, config, &changes, &merge_base, &head).await?,
        Err(error) => (Err(vec![error.to_string()]), Vec::new()),
    };
    let protected_touched =
        protected_touched(checkout, &base_loom, &changes, &merge_base, &head).await?;
    let changed_file_tags = changed_file_tags(checkout, &changes, &head).await?;
    let needs_head_tags = plan
        .as_ref()
        .is_some_and(|p| matches!(&p.story_criteria, Some(Ok(c)) if !c.is_empty()));
    let head_tag_ids = if needs_head_tags {
        head_tag_ids(checkout, &head).await?
    } else {
        BTreeSet::new()
    };

    Ok(ContractInput {
        repo: repo.clone(),
        pr: facts,
        merge_base,
        changes,
        commits,
        base_loom,
        run,
        plan,
        approved,
        ratchets,
        threshold_reasons,
        protected_touched,
        head_tag_ids,
        changed_file_tags,
    })
}

/// The planning repo's facts for the PR of `run` (none: Jann's).
fn plan_facts(plan: &PlanContext<'_>, run: Option<&RunRecord>) -> PlanFacts {
    let component = plan.repo.components.iter().find(|c| c.id == plan.component);
    let story_criteria = run.map(|run| {
        let component = component.ok_or_else(|| {
            format!(
                "the component `{}` of the story {} is not in the planning repo",
                plan.component, run.story
            )
        })?;
        criteria_of_story(component, &run.story).ok_or_else(|| {
            format!(
                "the run record names the story {} (runs {}), which the planning repo does not have",
                run.story,
                run.runs_text()
            )
        })
    });
    PlanFacts {
        project_criteria: known_criteria(plan.repo),
        story_criteria,
        forbidden: forbidden_paths(plan.repo, &plan.component).map(|(_, globs)| globs.to_vec()),
    }
}

/// R6's counts and threshold reasons under the base's weakening `config`.
async fn weakening(
    checkout: &Checkout,
    config: &WeakeningConfig,
    changes: &[Change],
    merge_base: &str,
    head: &str,
) -> Result<(Result<Vec<RatchetOutcome>, Vec<String>>, Vec<String>), GateError> {
    let ratchets = match load_rules(config) {
        Ok(rules) => Ok(count(checkout, &rules, changes, merge_base, head).await?),
        Err(reasons) => Err(reasons),
    };
    let mut reasons = Vec::new();
    for threshold in &config.loom.threshold {
        let before = checkout.read(merge_base, &threshold.file).await?;
        let after = checkout.read(head, &threshold.file).await?;
        match threshold_moved(before.as_deref(), after.as_deref(), threshold) {
            Ok(None) => {}
            Ok(Some(reason)) | Err(reason) => reasons.push(reason),
        }
    }
    Ok((ratchets, reasons))
}

/// The changed paths the base protects, then the protected tables the PR touches.
async fn protected_touched(
    checkout: &Checkout,
    base_loom: &LoomFiles,
    changes: &[Change],
    merge_base: &str,
    head: &str,
) -> Result<Vec<String>, GateError> {
    let Ok(protected) = &base_loom.protected else {
        return Ok(Vec::new());
    };
    let mut touched: Vec<String> = changes
        .iter()
        .filter(|c| protected.is_protected(&c.path))
        .map(|c| c.path.clone())
        .collect();
    touched.extend(protected.touched_tables(checkout, merge_base, head).await?);
    Ok(touched)
}

/// The tags of the files the PR adds or changes, at the head.
async fn changed_file_tags(
    checkout: &Checkout,
    changes: &[Change],
    head: &str,
) -> Result<Vec<Tag>, GateError> {
    let mut tags = Vec::new();
    for change in changes.iter().filter(|c| c.kind != ChangeKind::Deleted) {
        if let Some(bytes) = scanned(checkout, head, &change.path).await? {
            tags.extend(scan_tags(&change.path, &bytes));
        }
    }
    Ok(tags)
}

/// Every criterion id tagged in the tracked files of `head`.
///
/// A file over [`crate::repo::MAX_READ_BYTES`] is not scanned (it is no test file anyone
/// writes); its tags don't count, so a criterion tagged only there is reported untagged.
///
/// # Errors
/// [`GateError`] when git fails.
pub async fn head_tag_ids(checkout: &Checkout, head: &str) -> Result<BTreeSet<String>, GateError> {
    let mut ids = BTreeSet::new();
    for path in checkout.files(head).await? {
        if let Some(bytes) = scanned(checkout, head, &path).await? {
            ids.extend(scan_tags(&path, &bytes).into_iter().flat_map(|t| t.ids));
        }
    }
    Ok(ids)
}

/// The bytes of `path` at `head` for a tag scan; `None` when there is no such file or it is over
/// the read cap (then it is skipped, never read whole).
async fn scanned(
    checkout: &Checkout,
    head: &str,
    path: &str,
) -> Result<Option<Vec<u8>>, GateError> {
    match checkout.read(head, path).await {
        Err(GateError::FileTooLarge { size, cap, .. }) => {
            tracing::info!(
                path,
                size,
                cap,
                "a file over the read cap is not scanned for tags"
            );
            Ok(None)
        }
        other => other,
    }
}
