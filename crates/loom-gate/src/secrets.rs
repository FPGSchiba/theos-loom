//! Runs gitleaks over a commit (R10): a real tool does the scanning (engineering directive 2).
//!
//! The commit is exported with `git archive` into a temporary folder, so exactly what git tracks
//! is scanned; gitleaks reads the repo's own `.gitleaks.toml` and `.gitleaksignore` from there.
//! Its JSON report is parsed with serde, keeping only rule, file and line: the secret itself is
//! never read into a finding, let alone a reason.

use std::path::{Path, PathBuf};
use std::process::Stdio;

use loom_run::git;
use serde::Deserialize;
use thiserror::Error;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use crate::repo::Checkout;

/// How R10 runs gitleaks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecretScan {
    /// The gitleaks executable.
    pub gitleaks: PathBuf,
}

/// One secret gitleaks found; never the secret.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Finding {
    /// The id of gitleaks' rule that matched.
    #[serde(rename = "RuleID")]
    pub rule: String,
    /// The file, repo-relative with `/`.
    #[serde(rename = "File")]
    pub file: String,
    /// The line the match starts on.
    #[serde(rename = "StartLine")]
    pub line: u32,
}

/// The scan did not run or did not finish.
#[derive(Debug, Error)]
pub enum SecretScanError {
    /// A program could not be started.
    #[error("could not run `{program}`: {source}")]
    Spawn {
        /// The program.
        program: String,
        /// The operating system's error.
        #[source]
        source: std::io::Error,
    },
    /// A file or folder of the scan could not be made or read.
    #[error("{what}: {source}")]
    Io {
        /// What was being done.
        what: String,
        /// The error.
        #[source]
        source: std::io::Error,
    },
    /// Git could not export the commit.
    #[error("git archive: {0}")]
    Git(#[from] git::GitError),
    /// `tar` could not unpack the export.
    #[error("tar could not unpack the commit: {0}")]
    Unpack(String),
    /// gitleaks failed for a reason other than finding secrets.
    #[error("gitleaks failed ({status}): {stderr}")]
    Failed {
        /// Its exit status.
        status: String,
        /// What it said.
        stderr: String,
    },
    /// gitleaks wrote a report that is not the JSON list of findings.
    #[error("gitleaks wrote a report that does not parse: {0}")]
    Report(String),
}

impl SecretScan {
    /// Scans with the `gitleaks` found on `PATH`; when there is none, the scan fails with a
    /// reason rather than being skipped.
    #[must_use]
    pub fn from_path() -> Self {
        Self {
            gitleaks: PathBuf::from("gitleaks"),
        }
    }

    /// Scans the tree of `commit`.
    ///
    /// # Errors
    /// [`SecretScanError`] when gitleaks is missing or fails, or the export fails.
    pub async fn scan(
        &self,
        checkout: &Checkout,
        commit: &str,
    ) -> Result<Vec<Finding>, SecretScanError> {
        let scratch = tempfile::tempdir().map_err(io("the temporary folder"))?;
        let tree = scratch.path().join("tree");
        std::fs::create_dir(&tree).map_err(io("the folder for the export"))?;
        export(checkout, commit, &tree).await?;
        let report = scratch.path().join("report.json");
        self.run(&tree, &report).await?;
        let text = std::fs::read_to_string(&report).map_err(io("gitleaks' report"))?;
        parse_report(&text)
    }

    async fn run(&self, tree: &Path, report: &Path) -> Result<(), SecretScanError> {
        let output = Command::new(&self.gitleaks)
            .args(["dir", ".", "--no-banner", "--no-color", "--redact"])
            .args([
                "--exit-code",
                "1",
                "--report-format",
                "json",
                "--report-path",
            ])
            .arg(report)
            // Scanned folder only: no inherited configuration, so the repo's own files decide.
            .env_remove("GITLEAKS_CONFIG")
            .env_remove("GITLEAKS_CONFIG_TOML")
            .current_dir(tree)
            .stdin(Stdio::null())
            .output()
            .await
            .map_err(|source| SecretScanError::Spawn {
                program: self.gitleaks.display().to_string(),
                source,
            })?;
        match output.status.code() {
            // 0: nothing found; 1 (our `--exit-code`): leaks were found and reported.
            Some(0 | 1) => Ok(()),
            _ => Err(SecretScanError::Failed {
                status: output.status.to_string(),
                stderr: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
            }),
        }
    }
}

/// Unpacks `git archive` of `commit` into `into`.
async fn export(checkout: &Checkout, commit: &str, into: &Path) -> Result<(), SecretScanError> {
    let archive = git::run_bytes(
        Some(checkout.path()),
        &["archive".as_ref(), "--format=tar".as_ref(), commit.as_ref()],
    )
    .await?;
    let mut tar = Command::new("tar")
        .arg("-x")
        .arg("-C")
        .arg(into)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|source| SecretScanError::Spawn {
            program: "tar".to_owned(),
            source,
        })?;
    if let Some(mut stdin) = tar.stdin.take() {
        // A write that fails is tar quitting early; its exit status says why.
        let _ = stdin.write_all(&archive).await;
    }
    let output = tar.wait_with_output().await.map_err(io("tar"))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(SecretScanError::Unpack(
            String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        ))
    }
}

/// The findings in gitleaks' JSON report; `./` and `\` are normalised out of the file names.
fn parse_report(text: &str) -> Result<Vec<Finding>, SecretScanError> {
    if text.trim().is_empty() {
        return Ok(Vec::new());
    }
    let mut findings: Vec<Finding> =
        serde_json::from_str(text).map_err(|e| SecretScanError::Report(e.to_string()))?;
    for finding in &mut findings {
        finding.file = finding.file.replace('\\', "/");
        if let Some(rest) = finding.file.strip_prefix("./") {
            finding.file = rest.to_owned();
        }
    }
    Ok(findings)
}

fn io(what: &str) -> impl FnOnce(std::io::Error) -> SecretScanError + '_ {
    move |source| SecretScanError::Io {
        what: what.to_owned(),
        source,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_is_read_without_the_secret() {
        let json = r#"[{"RuleID":"aws-access-token","File":".\\a\\b.txt","StartLine":3,
            "Secret":"REDACTED","Match":"REDACTED"}]"#;
        let findings = parse_report(json).expect("parses");
        assert_eq!(
            findings,
            [Finding {
                rule: "aws-access-token".to_owned(),
                file: "a/b.txt".to_owned(),
                line: 3
            }]
        );
    }

    #[test]
    fn an_empty_report_has_no_findings_and_a_bad_one_is_an_error() {
        assert_eq!(parse_report("").expect("empty"), Vec::new());
        assert_eq!(parse_report("[]").expect("none"), Vec::new());
        assert!(matches!(
            parse_report("{}"),
            Err(SecretScanError::Report(_))
        ));
    }
}
