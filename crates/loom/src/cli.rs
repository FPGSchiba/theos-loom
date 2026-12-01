//! The command line: clap types only.

use std::path::PathBuf;

use clap::{Args, Parser, Subcommand};

/// Loom: the server and CLI.
#[derive(Debug, Parser)]
#[command(name = "loom", version, about)]
pub struct Cli {
    /// What to do; without one, the help is printed.
    #[command(subcommand)]
    pub command: Option<Command>,
}

/// The top-level subcommands.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Work with a planning repo.
    #[command(subcommand)]
    Plan(PlanCommand),
    /// Audit the default branch of a repository against the repo contract; exit 0 when no rule
    /// fails, 1 when one does, 2 when the repository, the plan or GitHub can't be read.
    Audit(AuditArgs),
    /// Check a pull request against the repo contract; exit codes as for `audit`.
    Contract(ContractArgs),
}

/// The arguments of `loom audit`. The Loom GitHub App comes from `LOOM_GITHUB_APP_ID` and
/// `LOOM_GITHUB_APP_KEY_FILE`; the stories R4 reads come from `LOOM_DATABASE_URL` when it is set.
#[derive(Debug, Clone, Args)]
pub struct AuditArgs {
    /// A component id when `--plan` is given, else `owner/name`.
    pub repo: String,
    /// The planning repo: the component's repository, branch and stories come from it.
    #[arg(long)]
    pub plan: Option<PathBuf>,
    /// Where Loom keeps its clones (env `LOOM_DATA_DIR`; default `.loom-data`).
    #[arg(long)]
    pub data_dir: Option<PathBuf>,
    /// Print the report as JSON.
    #[arg(long)]
    pub json: bool,
}

/// The arguments of `loom contract`; the environment is as for `loom audit`.
#[derive(Debug, Clone, Args)]
pub struct ContractArgs {
    /// A component id when `--plan` is given, else `owner/name`.
    pub repo: String,
    /// The pull request's number.
    pub pr: u64,
    /// The planning repo: the component's repository, stories and forbidden paths come from it.
    #[arg(long)]
    pub plan: Option<PathBuf>,
    /// Where Loom keeps its clones (env `LOOM_DATA_DIR`; default `.loom-data`).
    #[arg(long)]
    pub data_dir: Option<PathBuf>,
    /// Print the report as JSON.
    #[arg(long)]
    pub json: bool,
    /// Also post the report as the check run `loom-contract` (without this flag nothing is posted).
    #[arg(long)]
    pub post: bool,
}

/// The `loom plan` subcommands.
#[derive(Debug, Subcommand)]
pub enum PlanCommand {
    /// Check a planning repo; exit 0 without errors, 1 with errors, 2 when it can't be read.
    Check {
        /// The root of the planning repo.
        path: PathBuf,
    },
    /// Write the JSON schema of every front-matter type into a directory.
    Schemas {
        /// The directory to write into; it must exist.
        dir: PathBuf,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn parses_plan_check_and_no_subcommand() -> TestResult {
        let cli = Cli::try_parse_from(["loom", "plan", "check", "repo"])?;
        assert!(matches!(
            cli.command,
            Some(Command::Plan(PlanCommand::Check { .. }))
        ));
        assert!(Cli::try_parse_from(["loom"])?.command.is_none());
        assert!(Cli::try_parse_from(["loom", "plan", "check"]).is_err());
        Ok(())
    }
}
