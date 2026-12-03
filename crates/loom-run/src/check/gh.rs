//! The pull request of the checked-out branch, from `gh pr view`.

use std::path::Path;
use std::process::Command;

use serde::Deserialize;

use super::CheckError;

/// What `gh pr view --json state,headRefName` prints.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrView {
    /// `OPEN`, `CLOSED` or `MERGED`.
    pub state: String,
    /// The branch the pull request is from.
    pub head_ref_name: String,
}

/// Runs `gh pr view` in `work`; `None` when the branch has no pull request.
pub(super) fn pr_view(work: &Path) -> Result<Option<PrView>, CheckError> {
    let out = Command::new("gh")
        .current_dir(work)
        .args(["pr", "view", "--json", "state,headRefName"])
        .output()
        .map_err(|e| CheckError::Gh(format!("cannot start gh: {e}")))?;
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
        let got = parse(r#"{"headRefName":"phase/x","state":"OPEN"}"#);
        assert_eq!(
            got.ok(),
            Some(PrView {
                state: "OPEN".into(),
                head_ref_name: "phase/x".into()
            })
        );
        assert!(parse("not json").is_err());
    }
}
