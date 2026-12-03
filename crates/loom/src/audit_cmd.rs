//! `loom audit`: the repo contract's audit of a repository's default branch.

use std::io::Write;

use anyhow::{Context, Result};
use loom_gate::audit::{build_audit_input, run_audit};
use loom_gate::repo::Checkout;
use loom_gate::report::Report;
use loom_plan::PlanningRepo;

use crate::cli::AuditArgs;
use crate::gate_config::GateConfig;
use crate::gate_deps::Deps;
use crate::gate_target::{
    MergedStoriesNeed, Target, default_branch, open, plan_context, read_plan, resolve,
};

/// Exit code: no rule fails.
pub const OK: u8 = 0;
/// Exit code: at least one rule fails.
pub const FAILED: u8 = 1;

/// Builds the production dependencies from the environment `lookup` answers (R-r, R-v) and runs
/// the audit.
///
/// # Errors
/// Anything [`run`] can fail with, and a missing or unusable App configuration; every message
/// names the repository and never the App's key.
pub async fn execute(
    args: &AuditArgs,
    lookup: &dyn Fn(&str) -> Option<String>,
    out: &mut impl Write,
) -> Result<u8> {
    let context = || format!("cannot audit {}", args.repo);
    let config = GateConfig::resolve(args.plan.clone(), args.data_dir.clone(), lookup)
        .with_context(context)?;
    let deps = Deps::production(&config, lookup)
        .await
        .with_context(context)?;
    run(args, &deps, out).await
}

/// Audits the default branch of the repository `args` names and writes the report to `out`:
/// a table, or JSON with `--json`. Returns 0 when no rule fails, 1 when one does.
///
/// # Errors
/// The plan, the clone or GitHub can't be read, or `out` can't be written (exit code 2).
pub async fn run(args: &AuditArgs, deps: &Deps, out: &mut impl Write) -> Result<u8> {
    let plan = read_plan(args.plan.as_deref())?;
    let target = resolve(&args.repo, plan.as_ref())?;
    let report = audit(plan.as_ref(), &target, deps).await?.report;
    if args.json {
        writeln!(out, "{}", serde_json::to_string_pretty(&report)?)?;
    } else {
        write!(out, "{}", report.table())?;
    }
    Ok(if report.passed() { OK } else { FAILED })
}

/// An audit of a repository's default branch head.
#[derive(Debug, Clone)]
pub struct Audited {
    /// The report.
    pub report: Report,
    /// The commit audited: the default branch head, a full sha.
    pub head: String,
    /// The default branch.
    pub branch: String,
    /// Loom's clone, fetched for the audit.
    pub checkout: Checkout,
}

/// Brings the clone of `target` up to date and audits its default branch head, with the planning
/// repo's context when there is one. Used by `loom audit` and the audit task.
///
/// # Errors
/// The clone or GitHub can't be read, or the merged stories can't be looked up; the message names
/// the repository.
pub async fn audit(plan: Option<&PlanningRepo>, target: &Target, deps: &Deps) -> Result<Audited> {
    async {
        let checkout = open(target, deps).await?;
        let branch = default_branch(target, &checkout).await?;
        let context = plan_context(plan, target, deps, MergedStoriesNeed::Read).await?;
        let input = build_audit_input(
            &checkout,
            &target.repo,
            &branch,
            deps.github.as_ref(),
            deps.app_id,
            context,
            deps.secret_scan.clone(),
        )
        .await?;
        let report = run_audit(&input).await;
        let head = input.commit;
        anyhow::Ok(Audited {
            report,
            head,
            branch,
            checkout,
        })
    }
    .await
    .with_context(|| format!("cannot audit {}", target.repo))
}
