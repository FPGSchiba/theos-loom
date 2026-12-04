//! R5: `.loom/protected.toml` protects the gate, the agent instructions and the policy files.

use std::path::Path;

use crate::audit::{AuditInput, AuditRule};
use crate::config::{PROTECTED_FILE, ProtectedToml};
use crate::ports::BoxFuture;
use crate::report::{CouldNotJudge, Reasons, RuleId, RuleResult};

/// A glob every protected set covers.
struct Required {
    /// The glob, as the contract names it.
    glob: &'static str,
    /// The folder it covers: every file the commit tracks under it must be protected.
    folder: Option<&'static str>,
    /// Paths that must be protected whether the commit tracks them or not, so that a file added
    /// later is covered too.
    samples: &'static [&'static str],
}

/// The globs every protected set covers (`.loom/**`, `CLAUDE.md`, `.github/**`).
const ALWAYS: [Required; 3] = [
    Required {
        glob: ".loom/**",
        folder: Some(".loom/"),
        samples: &[
            ".loom/checks.toml",
            ".loom/protected.toml",
            ".loom/weakening/loom.toml",
            ".loom/weakening/x.yml",
        ],
    },
    Required {
        glob: "CLAUDE.md",
        folder: None,
        samples: &["CLAUDE.md"],
    },
    Required {
        glob: ".github/**",
        folder: Some(".github/"),
        samples: &[".github/workflows/ci.yml", ".github/x"],
    },
];

/// Files that must be protected wherever they are in the repo, by file name.
const POLICY_NAMES: [&str; 9] = [
    "rust-toolchain",
    "rust-toolchain.toml",
    "deny.toml",
    "clippy.toml",
    ".clippy.toml",
    "rustfmt.toml",
    ".rustfmt.toml",
    ".gitleaks.toml",
    ".gitleaksignore",
];

/// R5 Protected paths.
pub struct Protected;

impl AuditRule for Protected {
    fn id(&self) -> RuleId {
        RuleId::R5
    }

    fn check<'a>(&'a self, input: &'a AuditInput<'a>) -> BoxFuture<'a, RuleResult> {
        Box::pin(async move {
            let protected = match &input.loom.protected {
                Ok(protected) => protected,
                Err(error) => return RuleResult::fail(self.id(), vec![error.to_string()]),
            };
            let mut reasons = Reasons::new();
            for required in &ALWAYS {
                reasons.extend(required_reasons(required, &input.files, protected));
            }
            for path in input.files.iter().filter(|p| is_policy_file(p)) {
                if !protected.is_protected(path) {
                    reasons.push(format!(
                        "{PROTECTED_FILE}: `{path}` exists and is not protected"
                    ));
                }
            }
            match workspace_lints(input, protected).await {
                Ok(Some(reason)) => reasons.push(reason),
                Ok(None) => {}
                Err(error) => reasons.could_not_judge(error),
            }
            reasons.into_result(self.id())
        })
    }
}

/// The reasons `protected` falls short of `required`: a sample it leaves out, or a file the
/// commit tracks under the required folder that it leaves out.
fn required_reasons(
    required: &Required,
    files: &[String],
    protected: &ProtectedToml,
) -> Vec<String> {
    let glob = required.glob;
    let mut reasons: Vec<String> = required
        .samples
        .iter()
        .filter(|sample| !protected.is_protected(sample))
        .map(|sample| format!("{PROTECTED_FILE}: `{glob}` is not protected (`{sample}` must be)"))
        .collect();
    if let Some(folder) = required.folder {
        reasons.extend(
            files
                .iter()
                .filter(|path| path.starts_with(folder))
                .filter(|path| !required.samples.contains(&path.as_str()))
                .filter(|path| !protected.is_protected(path))
                .map(|path| {
                    format!("{PROTECTED_FILE}: `{path}` is under `{glob}` and is not protected")
                }),
        );
    }
    reasons
}

/// Whether `path` is one of the policy files of the contract.
fn is_policy_file(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    POLICY_NAMES.contains(&name)
        || path == ".cargo/config.toml"
        || path.ends_with("/.cargo/config.toml")
        || (name.starts_with("eslint.config.") && name.len() > "eslint.config.".len())
        || (name.starts_with("tsconfig")
            && Path::new(name).extension().is_some_and(|e| e == "json"))
}

/// A root `Cargo.toml` with `[workspace.lints]` needs the table, or the whole file, protected:
/// the reason when it is not.
///
/// # Errors
/// `Cargo.toml` could not be read.
async fn workspace_lints(
    input: &AuditInput<'_>,
    protected: &ProtectedToml,
) -> Result<Option<String>, CouldNotJudge> {
    let Some(text) = input.read_text("Cargo.toml").await? else {
        return Ok(None);
    };
    // A Cargo.toml that does not parse has no table to protect.
    let Ok(manifest) = text.parse::<toml::Table>() else {
        return Ok(None);
    };
    let has_lints = manifest
        .get("workspace")
        .and_then(|w| w.get("lints"))
        .is_some();
    let covered = protected.is_protected("Cargo.toml")
        || protected
            .tables()
            .iter()
            .any(|t| t.file == "Cargo.toml" && t.table == "workspace.lints");
    if has_lints && !covered {
        return Ok(Some(format!(
            "{PROTECTED_FILE}: Cargo.toml has `[workspace.lints]` and neither the table (a `[[tables]]` entry for `workspace.lints`) nor the file is protected"
        )));
    }
    Ok(None)
}
