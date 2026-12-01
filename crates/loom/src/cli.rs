//! The command line: clap types only.

use std::path::PathBuf;
use std::str::FromStr;

use clap::{Parser, Subcommand, ValueEnum};
use loom_core::kit::Role;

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
    /// The workflow kit's commands: hooks, end-of-run checks, keys, provisioning, schemas.
    #[command(subcommand)]
    Kit(KitCommand),
}

/// The hook events `loom kit hook` handles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum HookEvent {
    /// A session starts.
    SessionStart,
    /// A tool is about to run.
    PreToolUse,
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
