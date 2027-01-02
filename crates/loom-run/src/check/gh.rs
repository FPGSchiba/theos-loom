//! The pull request of the checked-out branch, from `gh pr view`.

use std::path::Path;
use std::process::Command;

use serde::Deserialize;

use super::CheckError;

/// The `--json` fields of `gh pr view` that [`PrView`] reads.
pub const PR_JSON_FIELDS: &str = "number,state,title,body,headRefName,headRefOid,baseRefName";

/// What `gh pr view --json number,state,title,body,headRefName,headRefOid,baseRefName` prints.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct PrView {
    /// The number.
    pub number: u64,
    /// `OPEN`, `CLOSED` or `MERGED`.
    pub state: String,
    /// The title.
    pub title: String,
    /// The body.
    pub body: String,
    /// The branch the pull request is from.
    #[serde(rename = "headRefName")]
    pub head_ref_name: String,
    /// The head commit.
    #[serde(rename = "headRefOid")]
    pub head: String,
    /// The base branch.
    #[serde(rename = "baseRefName")]
    pub base: String,
}

/// Runs `gh pr view` in `work`; `None` when the branch has no pull request. The one runner of
/// `gh pr view`: P04's implementer check and the verdict both use it. It blocks on the process.
///
/// # Errors
///
/// [`CheckError::NotRun`] when `gh` does not start; [`CheckError::Gh`] when it fails or its output is
/// not what was asked for.
pub fn pr_view(work: &Path) -> Result<Option<PrView>, CheckError> {
    let out = Command::new("gh")
        .current_dir(work)
        .args(["pr", "view", "--json", PR_JSON_FIELDS])
        .output()
        .map_err(|e| CheckError::NotRun(format!("cannot start gh: {e}")))?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    if !out.status.success() {
        if stderr.contains("no pull requests found") {
            return Ok(None);
        }
        return Err(CheckError::Gh(stderr.trim().to_owned()));
    }
    parse(&String::from_utf8_lossy(&out.stdout)).map(Some)
}

fn parse(json: &str) -> Result<PrView, CheckError> {
    serde_json::from_str(json).map_err(|e| CheckError::Gh(format!("unreadable output: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_json_gh_prints() {
        let json = r#"{"number":7,"state":"OPEN","title":"t","body":"b","headRefName":"phase/x","headRefOid":"abc","baseRefName":"main"}"#;
        assert_eq!(
            parse(json).ok(),
            Some(PrView {
                number: 7,
                state: "OPEN".into(),
                title: "t".into(),
                body: "b".into(),
                head_ref_name: "phase/x".into(),
                head: "abc".into(),
                base: "main".into(),
            })
        );
        assert!(parse("not json").is_err());
    }
}
