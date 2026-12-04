//! The report as the check run `loom-contract`, and its posting through the App.

use super::summary::cap_summary;
use crate::ports::{CheckPoster, CheckRunPost, GithubError};
use crate::repo::RepoId;
use crate::report::{Report, Verdict};

/// The check run's name, one of the Loom checks the branch protection requires.
pub const CHECK_NAME: &str = "loom-contract";

/// The check run of `report` on the commit `head_sha`: `success` when no rule failed, titled
/// "N of M rules pass" (a rule that does not apply counts as passing), the report as summary,
/// capped below GitHub's limit ([`cap_summary`]).
#[must_use]
pub fn to_check_run(report: &Report, head_sha: &str) -> CheckRunPost {
    let total = report.results.len();
    let passing = report
        .results
        .iter()
        .filter(|r| r.verdict != Verdict::Fail)
        .count();
    CheckRunPost {
        name: CHECK_NAME.to_owned(),
        head_sha: head_sha.to_owned(),
        success: report.passed(),
        title: format!("{passing} of {total} rules pass"),
        summary: cap_summary(&report.markdown()),
    }
}

/// Posts `report` as the check run `loom-contract` on `head_sha` of `repo`.
///
/// # Errors
/// [`GithubError`] when GitHub refuses it.
pub async fn post(
    poster: &dyn CheckPoster,
    repo: &RepoId,
    report: &Report,
    head_sha: &str,
) -> Result<(), GithubError> {
    let check = to_check_run(report, head_sha);
    tracing::info!(%repo, head_sha, success = check.success, title = %check.title, "posting loom-contract");
    poster.post(repo, &check).await
}
