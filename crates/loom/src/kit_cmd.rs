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
        KitCommand::Hook { event } => Ok(hook_cmd(event, stdin, out)),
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

/// The hook: always exit 0, the decision is in the JSON on stdout. In worker mode a failure of
/// the hook itself becomes a denial or block; without a role the hook prints nothing.
fn hook_cmd(event: HookEvent, stdin: &mut impl Read, out: &mut impl Write) -> u8 {
    let event = event_of(event);
    let text = hook_text(event, role_from_env(env::var(ENV_ROLE)), stdin);
    if let Err(e) = write!(out, "{text}") {
        tracing::warn!("cannot write the hook output: {e}");
    }
    OK
}

/// The role in `LOOM_ROLE`: `None` when unset or empty (a planning session), an error text when
/// it is set to something unusable.
fn role_from_env(var: Result<String, env::VarError>) -> Result<Option<Role>, String> {
    match var {
        Ok(value) if value.is_empty() => Ok(None),
        Ok(value) => Role::from_str(&value)
            .map(Some)
            .map_err(|e| format!("{ENV_ROLE}: {e}")),
        Err(env::VarError::NotPresent) => Ok(None),
        Err(e @ env::VarError::NotUnicode(_)) => Err(format!("{ENV_ROLE}: {e}")),
    }
}

/// What the hook prints. Every failure of the hook's own plumbing is a denial or block in worker
/// mode and silence otherwise.
fn hook_text(event: Event, role: Result<Option<Role>, String>, stdin: &mut impl Read) -> String {
    let role = match role {
        Ok(role) => role,
        Err(reason) => return hook::unusable(event, &reason).stdout,
    };
    let fail = |reason: String| {
        tracing::warn!("{reason}");
        if role.is_some() {
            hook::unusable(event, &reason).stdout
        } else {
            String::new()
        }
    };
    let mut input = Vec::new();
    if let Err(e) = stdin.read_to_end(&mut input) {
        return fail(format!("cannot read stdin: {e}"));
    }
    let work = match env::current_dir() {
        Ok(work) => work,
        Err(e) => return fail(format!("cannot read the working directory: {e}")),
    };
    let hook_env = HookEnv {
        role,
        brief: env::var_os(ENV_BRIEF).map(PathBuf::from),
        plugin_root: env::var_os("CLAUDE_PLUGIN_ROOT").map(PathBuf::from),
        work,
    };
    hook::handle(event, &hook_env, &String::from_utf8_lossy(&input)).stdout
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
    loom_core::schema_files::write_schemas(dir, &loom_core::kit::schemas(), ".json")
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;

    use super::*;

    #[test]
    fn role_from_env_tells_unset_from_unusable() {
        let not_present = Err(env::VarError::NotPresent);
        assert_eq!(role_from_env(not_present), Ok(None));
        assert_eq!(role_from_env(Ok(String::new())), Ok(None));
        assert_eq!(role_from_env(Ok("slicer".into())), Ok(Some(Role::Slicer)));
        assert!(role_from_env(Ok("boss".into())).is_err());
        let not_unicode = Err(env::VarError::NotUnicode(OsString::from("x")));
        assert!(role_from_env(not_unicode).is_err());
    }

    #[test]
    fn an_unusable_role_denies_on_every_event() {
        for event in [Event::SessionStart, Event::PreToolUse, Event::Stop] {
            let text = hook_text(event, Err("bad".into()), &mut std::io::empty());
            assert!(text.contains("bad"), "{text}");
        }
    }

    #[test]
    fn a_failing_stdin_denies_in_worker_mode_and_is_silent_without_a_role() {
        struct Broken;
        impl Read for Broken {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                Err(std::io::Error::other("broken"))
            }
        }
        let text = hook_text(Event::PreToolUse, Ok(Some(Role::Refiner)), &mut Broken);
        assert!(
            text.contains("deny") && text.contains("cannot read stdin"),
            "{text}"
        );
        assert_eq!(hook_text(Event::Stop, Ok(None), &mut Broken), "");
    }
}
