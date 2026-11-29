//! `loom kit …`: run the kit's library code and map the result to an exit code.

use std::env;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::str::FromStr;

use anyhow::{Context, Result};
use loom_core::kit::{Brief, ENV_BRIEF, ENV_ROLE, Role};
use loom_run::hook::{self, Event, HookEnv};

use crate::cli::{HookEvent, KitCommand};
use crate::plan_cmd::{FINDINGS, OK, UNREADABLE};

/// Runs one `loom kit` subcommand; `stdin` is read by `hook` only.
///
/// # Errors
/// Fails when stdin, `out` or `err` can't be used.
pub fn run(
    command: KitCommand,
    stdin: &mut impl Read,
    out: &mut impl Write,
    err: &mut impl Write,
) -> Result<u8> {
    match command {
        KitCommand::Hook { event } => hook_cmd(event, stdin, out),
        KitCommand::Check { role, brief, work } => check(role, &brief, &work, out, err),
        KitCommand::Keys { dir } => keys(&dir, out, err),
        KitCommand::Provision { dir, kit } => provision(&dir, &kit, out, err),
        KitCommand::Schemas { dir } => schemas(&dir, out, err),
    }
}

fn event_of(event: HookEvent) -> Event {
    match event {
        HookEvent::SessionStart => Event::SessionStart,
        HookEvent::PreToolUse => Event::PreToolUse,
        HookEvent::Stop => Event::Stop,
    }
}

/// The hook: always exit 0, the decision is in the JSON on stdout.
fn hook_cmd(event: HookEvent, stdin: &mut impl Read, out: &mut impl Write) -> Result<u8> {
    let mut input = Vec::new();
    stdin.read_to_end(&mut input).context("cannot read stdin")?;
    let input = String::from_utf8_lossy(&input);
    let role = match env::var(ENV_ROLE) {
        Ok(value) if !value.is_empty() => match Role::from_str(&value) {
            Ok(role) => Some(role),
            Err(e) => {
                // A worker run with a role we can't read must not pass as a planning session.
                write!(out, "{}", unknown_role(event, &format!("{ENV_ROLE}: {e}")))?;
                return Ok(OK);
            }
        },
        _ => None,
    };
    let hook_env = HookEnv {
        role,
        brief: env::var_os(ENV_BRIEF).map(PathBuf::from),
        plugin_root: env::var_os("CLAUDE_PLUGIN_ROOT").map(PathBuf::from),
        work: env::current_dir().context("cannot read the working directory")?,
    };
    write!(
        out,
        "{}",
        hook::handle(event_of(event), &hook_env, &input).stdout
    )?;
    Ok(OK)
}

/// The deny, block or context line for a role that names no role.
fn unknown_role(event: HookEvent, reason: &str) -> String {
    let value = match event {
        HookEvent::PreToolUse => serde_json::json!({"hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "permissionDecision": "deny",
            "permissionDecisionReason": reason,
        }}),
        HookEvent::Stop => serde_json::json!({"decision": "block", "reason": reason}),
        HookEvent::SessionStart => serde_json::json!({"hookSpecificOutput": {
            "hookEventName": "SessionStart",
            "additionalContext": format!("Loom workflow kit error: {reason}"),
        }}),
    };
    value.to_string()
}

fn check(
    role: Role,
    brief: &Path,
    work: &Path,
    out: &mut impl Write,
    err: &mut impl Write,
) -> Result<u8> {
    let brief = match read_brief(brief) {
        Ok(brief) => brief,
        Err(e) => {
            writeln!(err, "loom: {e:#}")?;
            return Ok(UNREADABLE);
        }
    };
    match loom_run::check::run(role, &brief, work) {
        Ok(report) => {
            for failure in &report.failures {
                writeln!(out, "fail: {}", failure.what)?;
            }
            for note in &report.notes {
                writeln!(out, "note: {note}")?;
            }
            Ok(if report.failures.is_empty() {
                OK
            } else {
                FINDINGS
            })
        }
        Err(e) => {
            writeln!(err, "loom: {e}")?;
            Ok(UNREADABLE)
        }
    }
}

fn read_brief(path: &Path) -> Result<Brief> {
    let text = fs::read_to_string(path)
        .with_context(|| format!("cannot read the brief {}", path.display()))?;
    serde_json::from_str(&text).with_context(|| format!("invalid brief {}", path.display()))
}

fn keys(dir: &Path, out: &mut impl Write, err: &mut impl Write) -> Result<u8> {
    match loom_plan::keys::assign(dir) {
        Ok(assigned) => {
            for a in assigned {
                writeln!(out, "{} {}", a.key, a.path)?;
            }
            Ok(OK)
        }
        Err(e) => {
            writeln!(err, "loom: {e}")?;
            Ok(UNREADABLE)
        }
    }
}

fn provision(dir: &Path, kit: &Path, out: &mut impl Write, err: &mut impl Write) -> Result<u8> {
    match loom_run::provision::provision(dir, kit) {
        Ok(paths) => {
            for path in paths {
                writeln!(out, "{}", path.display())?;
            }
            Ok(OK)
        }
        Err(e) => {
            writeln!(err, "loom: {e}")?;
            Ok(UNREADABLE)
        }
    }
}

fn schemas(dir: &Path, out: &mut impl Write, err: &mut impl Write) -> Result<u8> {
    match write_schemas(dir) {
        Ok(paths) => {
            for path in paths {
                writeln!(out, "{}", path.display())?;
            }
            Ok(OK)
        }
        Err(e) => {
            writeln!(err, "loom: cannot write schemas to {}: {e}", dir.display())?;
            Ok(UNREADABLE)
        }
    }
}

/// Writes `<name>.json` for every schema of the kit's contract into `dir`.
fn write_schemas(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut written = Vec::new();
    for (name, schema) in loom_core::kit::schemas() {
        let mut text = serde_json::to_string_pretty(&schema).map_err(std::io::Error::other)?;
        text.push('\n');
        let path = dir.join(format!("{name}.json"));
        fs::write(&path, text)?;
        written.push(path);
    }
    Ok(written)
}
