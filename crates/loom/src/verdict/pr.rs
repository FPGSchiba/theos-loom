//! The run's open pull request, as the verdict needs it.
//!
//! [`PrView`] is the seam: inside the container [`GhCli`] asks `gh`; Loom's driver passes an
//! adapter of its GitHub client; tests pass a fake.

use std::path::Path;
use std::process::Command;

use loom_core::decider::BoxFuture;
use loom_run::check::CheckError;
use serde::Deserialize;

/// What the verdict reads of a pull request.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PrFacts {
    /// The number.
    pub number: u64,
    /// `OPEN`, `CLOSED` or `MERGED`.
    pub state: String,
    /// The title.
    pub title: String,
    /// The body.
    pub body: String,
    /// The head commit.
    #[serde(rename = "headRefOid")]
    pub head: String,
    /// The base branch.
    #[serde(rename = "baseRefName")]
    pub base: String,
}

/// Finds the pull request of the branch checked out in a work tree.
pub trait PrView: Send + Sync {
    /// The pull request of the branch checked out in `work`; `None` when it has none.
    fn pr<'a>(&'a self, work: &'a Path) -> BoxFuture<'a, Result<Option<PrFacts>, CheckError>>;
}

/// The `gh` CLI, run in the work tree.
#[derive(Debug, Clone, Copy, Default)]
pub struct GhCli;

impl PrView for GhCli {
    fn pr<'a>(&'a self, work: &'a Path) -> BoxFuture<'a, Result<Option<PrFacts>, CheckError>> {
        Box::pin(async move { view(work) })
    }
}

fn view(work: &Path) -> Result<Option<PrFacts>, CheckError> {
    let out = Command::new("gh")
        .current_dir(work)
        .args([
            "pr",
            "view",
            "--json",
            "number,state,title,body,headRefOid,baseRefName",
        ])
        .output()
        .map_err(|e| CheckError::Gh(format!("cannot start gh: {e}")))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        if stderr.contains("no pull requests found") {
            return Ok(None);
        }
        return Err(CheckError::Gh(stderr.trim().to_owned()));
    }
    parse(&String::from_utf8_lossy(&out.stdout)).map(Some)
}

fn parse(json: &str) -> Result<PrFacts, CheckError> {
    serde_json::from_str(json).map_err(|e| CheckError::Gh(format!("unreadable output: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_json_gh_prints() {
        let json = r#"{"number":7,"state":"OPEN","title":"t","body":"b","headRefOid":"abc","baseRefName":"main"}"#;
        let got = parse(json).ok();
        assert_eq!(got.as_ref().map(|p| p.number), Some(7));
        assert_eq!(got.map(|p| p.base), Some("main".to_owned()));
        assert!(parse("not json").is_err());
    }
}
