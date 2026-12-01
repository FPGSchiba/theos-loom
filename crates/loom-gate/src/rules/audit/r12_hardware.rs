//! R12: a `wgpu` repo has a scheduled GPU entry, a software-renderer check and a `gpu_` test.

use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;

use crate::audit::{AuditInput, AuditRule};
use crate::config::{CHECKS_FILE, CheckRole};
use crate::ports::BoxFuture;
use crate::report::{RuleId, RuleResult};

/// A Rust function whose name has a `gpu_` segment: at the start of the name or after `_`. `None`
/// when the pattern does not compile, which matches nothing (the tests would fail).
static GPU_FN: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\bfn\s+(?:\w*_)?gpu_").ok());

/// R12 Hardware-bound tests.
pub struct HardwareBound;

impl AuditRule for HardwareBound {
    fn id(&self) -> RuleId {
        RuleId::R12
    }

    fn check<'a>(&'a self, input: &'a AuditInput<'a>) -> BoxFuture<'a, RuleResult> {
        Box::pin(async move {
            match has_wgpu(input).await {
                Ok(false) => return RuleResult::not_applicable(self.id(), "no `wgpu`"),
                Ok(true) => {}
                Err(reason) => return RuleResult::fail(self.id(), vec![reason]),
            }
            let mut reasons = Vec::new();
            match &input.loom.checks {
                Ok(checks) => {
                    if !checks.scheduled.iter().any(|s| s.hardware == "gpu") {
                        reasons.push(format!(
                            "{CHECKS_FILE}: the repo uses `wgpu` but has no `[[scheduled]]` entry with `hardware = \"gpu\"`"
                        ));
                    }
                    let software = checks
                        .check
                        .iter()
                        .any(|c| c.roles.contains(&CheckRole::SoftwareRenderer));
                    if !software {
                        reasons.push(format!(
                            "{CHECKS_FILE}: the repo uses `wgpu` but no declared check has `roles = [\"software-renderer\"]`"
                        ));
                    }
                }
                Err(error) => reasons.push(format!(
                    "the repo uses `wgpu`, and its checks cannot be read: {error}"
                )),
            }
            match has_gpu_test(input).await {
                Ok(true) => {}
                Ok(false) => reasons.push(
                    "the repo uses `wgpu` but no Rust function has a `gpu_` segment in its name"
                        .to_owned(),
                ),
                Err(reason) => reasons.push(reason),
            }
            RuleResult::fail(self.id(), reasons)
        })
    }
}

/// Whether `Cargo.lock` has a package named `wgpu`.
async fn has_wgpu(input: &AuditInput<'_>) -> Result<bool, String> {
    let Some(text) = input.read_text("Cargo.lock").await? else {
        return Ok(false);
    };
    let lock: toml::Table = text
        .parse()
        .map_err(|e| format!("Cargo.lock does not parse: {e}"))?;
    Ok(lock
        .get("package")
        .and_then(|p| p.as_array())
        .is_some_and(|packages| {
            packages
                .iter()
                .any(|p| p.get("name").and_then(|n| n.as_str()) == Some("wgpu"))
        }))
}

/// Whether a tracked Rust file defines a function with a `gpu_` segment in its name.
async fn has_gpu_test(input: &AuditInput<'_>) -> Result<bool, String> {
    for path in input
        .files
        .iter()
        .filter(|f| Path::new(f).extension().is_some_and(|e| e == "rs"))
    {
        if let Some(text) = input.read_text(path).await?
            && GPU_FN.as_ref().is_some_and(|re| re.is_match(&text))
        {
            return Ok(true);
        }
    }
    Ok(false)
}
