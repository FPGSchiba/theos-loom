//! The command line: clap types only.

use std::path::PathBuf;
use std::str::FromStr;

use clap::{Args, Parser, Subcommand, ValueEnum};
use loom_core::kit::Role;
use loom_core::run::RunId;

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
    /// The workflow kit's commands: hooks, end-of-run checks, keys, provisioning, schemas.
    #[command(subcommand)]
    Kit(KitCommand),
    /// Run the server: the planning poller, the reconciler, the state sync and the audit task.
    /// Unix only; it refuses to start without a decider (P11) or the GitHub App.
    Serve(ServeArgs),
}

/// The arguments of `loom serve`. The secrets are read from the variables the file names.
#[derive(Debug, Clone, Args)]
pub struct ServeArgs {
    /// The configuration file (TOML).
    #[arg(long)]
    pub config: PathBuf,
}

/// The arguments of `loom audit`. The Loom GitHub App comes from `LOOM_GITHUB_APP_ID` and
/// `LOOM_GITHUB_APP_KEY_FILE`; with `--plan`, R4's merged stories come from `LOOM_DATABASE_URL`,
/// which is then required.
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

/// The hook events `loom kit hook` handles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum HookEvent {
    /// A session starts.
    SessionStart,
    /// A tool is about to run.
    PreToolUse,
    /// A tool has run.
    PostToolUse,
    /// The agent wants to stop.
    Stop,
}

/// The `loom kit` subcommands.
#[derive(Debug, Subcommand)]
pub enum KitCommand {
    /// Handle a Claude Code hook: the JSON comes on stdin, the answer goes to stdout; exit 0.
    Hook {
        /// The hook event.
        #[arg(value_enum)]
        event: HookEvent,
    },
    /// Run a role's end-of-run check; exit 0 on a pass, 1 on failures, 2 when it can't be made.
    Check {
        /// The role to check.
        #[arg(long, value_parser = Role::from_str)]
        role: Role,
        /// The run brief (JSON).
        #[arg(long)]
        brief: PathBuf,
        /// The work tree.
        #[arg(long)]
        work: PathBuf,
        /// The number of questions the decider answered (the refiner's decisions section must
        /// list that many); counted in the work tree's ask-decider log when not given.
        #[arg(long)]
        answered: Option<usize>,
    },
    /// Assign keys to the new stories of a planning repo and print `<key> <path>` for each.
    Keys {
        /// The root of the planning repo.
        dir: PathBuf,
        /// Only the new stories of this epic (its path in the repo, as in the brief).
        #[arg(long)]
        epic: Option<String>,
    },
    /// Copy the kit's runtime into a planning copy and print the written paths.
    Provision {
        /// The planning copy.
        dir: PathBuf,
        /// The kit's directory.
        #[arg(long)]
        kit: PathBuf,
    },
    /// Write the JSON schema of the kit's contract types into a directory.
    Schemas {
        /// The directory to write into; it must exist.
        dir: PathBuf,
    },
    /// Serve the `ask_decider` MCP tool on stdio, forwarding each call over the run's socket.
    /// Linux only.
    Decider {
        /// The run's decider socket.
        #[arg(long)]
        socket: PathBuf,
        /// The ask-decider log every call is appended to.
        #[arg(long)]
        log: PathBuf,
        /// The most bytes of a document sent with an approval; a bigger one is an error reply.
        #[arg(long, default_value_t = loom_run::check::DEFAULT_MAX_DOCUMENT_BYTES)]
        max_document_bytes: u64,
    },
    /// Turn the clone in the current directory into data: a git bundle with its `HEAD` and a
    /// snapshot of its work tree, copies of the kit's logs and a manifest. Runs in the sandbox.
    Capture {
        /// The folder to write `run.bundle`, `logs/` and `capture.json` into; it must exist.
        #[arg(long)]
        out: PathBuf,
        /// The base commit: the bundle's prerequisite; it must be an ancestor of `HEAD`.
        #[arg(long)]
        base: String,
        /// The branch `HEAD` must be on.
        #[arg(long)]
        branch: String,
        /// The run's id, for the manifest.
        #[arg(long)]
        run: RunId,
        /// The most each log copied may hold, in bytes.
        #[arg(long, default_value_t = 16 * 1024 * 1024)]
        max_log_bytes: u64,
    },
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

    #[test]
    fn parses_serve_with_its_config() -> TestResult {
        let cli = Cli::try_parse_from(["loom", "serve", "--config", "loom.toml"])?;
        assert!(matches!(cli.command, Some(Command::Serve(_))));
        assert!(Cli::try_parse_from(["loom", "serve"]).is_err());
        Ok(())
    }

    #[test]
    fn parses_the_kit_commands() -> TestResult {
        let hook = Cli::try_parse_from(["loom", "kit", "hook", "pre-tool-use"])?;
        assert!(matches!(
            hook.command,
            Some(Command::Kit(KitCommand::Hook {
                event: HookEvent::PreToolUse
            }))
        ));
        let check = Cli::try_parse_from([
            "loom", "kit", "check", "--role", "refiner", "--brief", "b.json", "--work", "w",
        ])?;
        assert!(matches!(
            check.command,
            Some(Command::Kit(KitCommand::Check {
                role: Role::Refiner,
                ..
            }))
        ));
        let provision = Cli::try_parse_from(["loom", "kit", "provision", "d", "--kit", "k"])?;
        assert!(matches!(
            provision.command,
            Some(Command::Kit(KitCommand::Provision { .. }))
        ));
        assert!(Cli::try_parse_from(["loom", "kit", "keys", "d"]).is_ok());
        assert!(Cli::try_parse_from(["loom", "kit", "keys", "d", "--epic", "e"]).is_ok());
        assert!(Cli::try_parse_from(["loom", "kit", "schemas", "d"]).is_ok());
        let decider = Cli::try_parse_from([
            "loom", "kit", "decider", "--socket", "s.sock", "--log", "l.jsonl",
        ])?;
        assert!(matches!(
            decider.command,
            Some(Command::Kit(KitCommand::Decider { .. }))
        ));
        assert!(Cli::try_parse_from(["loom", "kit", "decider", "--socket", "s"]).is_err());
        assert!(Cli::try_parse_from(["loom", "kit", "hook", "nope"]).is_err());
        assert!(
            Cli::try_parse_from([
                "loom", "kit", "check", "--role", "boss", "--brief", "b", "--work", "w"
            ])
            .is_err()
        );
        Ok(())
    }
}
