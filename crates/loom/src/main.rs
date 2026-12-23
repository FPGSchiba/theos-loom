//! `loom`: the server and CLI: the `serve`, `plan`, `kit`, `audit` and `contract` commands.

mod capture_cmd;
mod kit_cmd;
mod plan_cmd;
mod report;

use std::io::{self, Write};
use std::process::ExitCode;

use anyhow::Result;
use clap::{CommandFactory, Parser};
use tracing_subscriber::EnvFilter;

use loom::cli::{Cli, Command, PlanCommand};
use loom::{audit_cmd, contract_cmd};

/// Parses the command line and runs it; a failure to write is reported as exit code 2.
fn main() -> ExitCode {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("warn"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(io::stderr)
        .init();
    exit_code(run(Cli::parse()), &mut io::stderr().lock())
}

/// Maps the result of [`run`] to an exit code; a failure is written to `err` and is exit code 2.
fn exit_code(result: Result<u8>, err: &mut impl Write) -> ExitCode {
    match result {
        Ok(code) => ExitCode::from(code),
        Err(e) => {
            // Nothing sensible is left to do when stderr itself can't be written.
            let _ = writeln!(err, "loom: {e:#}");
            ExitCode::from(plan_cmd::UNREADABLE)
        }
    }
}

/// The process environment, as the commands that need GitHub read it.
fn process_env(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

/// The runtime of the commands that call GitHub.
fn runtime() -> Result<tokio::runtime::Runtime> {
    Ok(tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?)
}

/// `loom serve`.
#[cfg(unix)]
fn serve(args: &loom::cli::ServeArgs) -> Result<u8> {
    Ok(runtime()?.block_on(loom::serve::execute(args, &process_env))?)
}

/// `loom serve` runs workers in Podman containers.
#[cfg(not(unix))]
fn serve(_args: &loom::cli::ServeArgs) -> Result<u8> {
    anyhow::bail!("loom serve needs Linux")
}

fn run(cli: Cli) -> Result<u8> {
    // The standard streams stay unlocked: `kit decider` serves MCP on them from the runtime's own
    // threads, which a lock held here would block.
    let mut out = io::stdout();
    let mut err = io::stderr();
    let code = match cli.command {
        None => {
            Cli::command().write_help(&mut out)?;
            writeln!(out)?;
            plan_cmd::OK
        }
        Some(Command::Plan(PlanCommand::Check { path })) => {
            plan_cmd::check(&path, &mut out, &mut err)?
        }
        Some(Command::Plan(PlanCommand::Schemas { dir })) => {
            plan_cmd::schemas(&dir, &mut out, &mut err)?
        }
        Some(Command::Audit(args)) => {
            runtime()?.block_on(audit_cmd::execute(&args, &process_env, &mut out))?
        }
        Some(Command::Contract(args)) => {
            runtime()?.block_on(contract_cmd::execute(&args, &process_env, &mut out))?
        }
        Some(Command::Serve(args)) => serve(&args)?,
        Some(Command::Kit(command)) => kit_cmd::run(command, &mut io::stdin(), &mut out, &mut err)?,
    };
    out.flush()?;
    Ok(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failure_is_written_to_err_and_exits_2() {
        let mut err = Vec::new();
        let result = Err(anyhow::anyhow!("disk gone"));
        assert_eq!(exit_code(result, &mut err), ExitCode::from(2));
        assert_eq!(
            String::from_utf8_lossy(&err),
            "loom: disk gone
"
        );
    }

    #[test]
    fn a_success_keeps_its_code_and_writes_nothing() {
        let mut err = Vec::new();
        assert_eq!(exit_code(Ok(1), &mut err), ExitCode::from(1));
        assert_eq!(err.len(), 0);
    }
}
