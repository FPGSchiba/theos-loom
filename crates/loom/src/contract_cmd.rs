//! `loom contract`: the repo contract's check of one pull request.

use std::io::Write;

use anyhow::{Context, Result};
use loom_gate::contract::{build_input, evaluate, post};

use crate::cli::ContractArgs;
use crate::gate_config::GateConfig;
use crate::gate_deps::Deps;
use crate::gate_target::{MergedStoriesNeed, open, plan_context, read_plan, resolve};

/// Exit code: no rule fails.
pub const OK: u8 = 0;
/// Exit code: at least one rule fails.
pub const FAILED: u8 = 1;

/// Builds the production dependencies from the environment `lookup` answers (R-r, R-v) and runs
/// the check.
///
/// # Errors
/// Anything [`run`] can fail with, and a missing or unusable App configuration; every message
/// names the repository and never the App's key.
pub async fn execute(
    args: &ContractArgs,
    lookup: &dyn Fn(&str) -> Option<String>,
    out: &mut impl Write,
) -> Result<u8> {
    let context = || format!("cannot check pull request {} of {}", args.pr, args.repo);
    let config = GateConfig::resolve(args.plan.clone(), args.data_dir.clone(), lookup)
        .with_context(context)?;
    let deps = Deps::production(&config, lookup)
        .await
        .with_context(context)?;
    run(args, &deps, out).await
}

/// Checks pull request `args.pr` and writes the report to `out`: a table, or JSON with `--json`.
/// Only with `--post` is the report also posted as the check run `loom-contract` (R-f). Returns
/// 0 when no rule fails, 1 when one does.
///
/// # Errors
/// The plan, the clone, GitHub or Loom's records can't be read, the post is refused, or `out`
/// can't be written (exit code 2).
pub async fn run(args: &ContractArgs, deps: &Deps, out: &mut impl Write) -> Result<u8> {
    let plan = read_plan(args.plan.as_deref())?;
    let target = resolve(&args.repo, plan.as_ref())?;
    let (report, head_sha) = async {
        let checkout = open(&target, deps).await?;
        let context =
            plan_context(plan.as_ref(), &target, deps, MergedStoriesNeed::NotNeeded).await?;
        let input = build_input(
            &checkout,
            deps.github.as_ref(),
            deps.runs.as_ref(),
            deps.approvals.as_ref(),
            context,
            &target.repo,
            args.pr,
        )
        .await?;
        anyhow::Ok((evaluate(&input), input.pr.head_sha))
    }
    .await
    .with_context(|| format!("cannot check pull request {} of {}", args.pr, target.repo))?;
    if args.json {
        writeln!(out, "{}", serde_json::to_string_pretty(&report)?)?;
    } else {
        write!(out, "{}", report.table())?;
    }
    if args.post {
        post(deps.poster.as_ref(), &target.repo, &report, &head_sha)
            .await
            .with_context(|| {
                format!("cannot post loom-contract on {} #{}", target.repo, args.pr)
            })?;
    }
    Ok(if report.passed() { OK } else { FAILED })
}
