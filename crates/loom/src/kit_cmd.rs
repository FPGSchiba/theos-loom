//! `loom kit …`: run the kit's library code and map the result to an exit code.

use std::env;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::str::FromStr;

use anyhow::{Context, Result};
use loom::verdict::{self, Evidence, GhCli, Report};
use loom_core::kit::{Brief, ENV_BRIEF, ENV_ROLE, Role};
use loom_run::hook::{self, Event, HookEnv};

use crate::capture_cmd::{self, CaptureArgs};
use crate::plan_cmd::{FINDINGS, OK, UNREADABLE};
use loom::cli::{HookEvent, KitCommand};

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
        KitCommand::Check {
            role,
            brief,
            work,
            answered,
        } => check(role, &brief, &work, answered, out, err),
        KitCommand::Keys { dir, epic } => keys(&dir, epic.as_deref(), out, err),
        KitCommand::Provision { dir, kit } => provision(&dir, &kit, out, err),
        KitCommand::Schemas { dir } => schemas(&dir, out, err),
        KitCommand::Decider {
            socket,
            log,
            max_document_bytes,
        } => decider(socket, log, max_document_bytes, err),
        KitCommand::Capture {
            out: dir,
            base,
            branch,
            run,
            max_log_bytes,
        } => {
            let args = CaptureArgs {
                out: dir,
                base,
                branch,
                run,
                max_log_bytes,
            };
            capture_cmd::run(&args, out, err)
        }
    }
}

/// `loom kit decider`: serves MCP on the process's own stdin and stdout (not on `out`) until the
/// client ends the session.
#[cfg(unix)]
fn decider(
    socket: PathBuf,
    log: PathBuf,
    max_document_bytes: u64,
    err: &mut impl Write,
) -> Result<u8> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    match runtime.block_on(loom::decider_mcp::serve(socket, log, max_document_bytes)) {
        Ok(()) => Ok(OK),
        Err(e) => {
            writeln!(err, "loom: {e}")?;
            Ok(UNREADABLE)
        }
    }
}

/// `loom kit decider` needs a Unix socket: elsewhere it only says so.
#[cfg(not(unix))]
fn decider(
    _socket: PathBuf,
    _log: PathBuf,
    _max_document_bytes: u64,
    err: &mut impl Write,
) -> Result<u8> {
    writeln!(err, "loom: loom kit decider runs on Linux only")?;
    Ok(UNREADABLE)
}

fn event_of(event: HookEvent) -> Event {
    match event {
        HookEvent::SessionStart => Event::SessionStart,
        HookEvent::PreToolUse => Event::PreToolUse,
        HookEvent::PostToolUse => Event::PostToolUse,
        HookEvent::Stop => Event::Stop,
    }
}

/// The hook: always exit 0, the decision is in the JSON on stdout. In worker mode a failure of
/// the hook itself becomes a denial or block; without a role the hook prints nothing.
fn hook_cmd(event: HookEvent, stdin: &mut impl Read, out: &mut impl Write) -> u8 {
    let event = event_of(event);
    let text = hook_text(
        event,
        role_from_env(env::var(ENV_ROLE)),
        env::current_dir(),
        stdin,
    );
    emit(out, &text)
}

/// Writes the hook's output; a failure to write is logged and the hook still exits 0.
fn emit(out: &mut impl Write, text: &str) -> u8 {
    if let Err(e) = write!(out, "{text}").and_then(|()| out.flush()) {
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
fn hook_text(
    event: Event,
    role: Result<Option<Role>, String>,
    cwd: std::io::Result<PathBuf>,
    stdin: &mut impl Read,
) -> String {
    // The whole input is read first, also when the role alone decides: a hook that exits without
    // reading would leave its writer (Claude Code) with a broken pipe.
    let mut input = Vec::new();
    let read = stdin.read_to_end(&mut input);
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
    if let Err(e) = read {
        return fail(format!("cannot read stdin: {e}"));
    }
    let work = match cwd {
        Ok(work) => work,
        Err(e) => return fail(format!("cannot read the working directory: {e}")),
    };
    let hook_env = HookEnv {
        role,
        brief: env::var_os(ENV_BRIEF).map(PathBuf::from),
        plugin_root: env::var_os("CLAUDE_PLUGIN_ROOT").map(PathBuf::from),
        work,
    };
    hook::handle_with(
        event,
        &hook_env,
        &String::from_utf8_lossy(&input),
        &end_check,
    )
    .stdout
}

fn check(
    role: Role,
    brief: &Path,
    work: &Path,
    answered: Option<usize>,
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
    match verdict_of(role, &brief, work, answered) {
        Ok(report) => print_report(&report, out),
        Err(e) => {
            writeln!(err, "loom: {e}")?;
            Ok(UNREADABLE)
        }
    }
}

/// The verdict of the run in the clone `work`: the decider's evidence is the clone's ask-decider
/// log, `answered` replacing its count of answered questions, and the pull request comes from `gh`.
fn verdict_of(
    role: Role,
    brief: &Brief,
    work: &Path,
    answered: Option<usize>,
) -> Result<Report, String> {
    // Only the refiner's verdict reads the decider's evidence: a corrupt log cannot fail the
    // others.
    let mut evidence = if role == Role::Refiner {
        Evidence::from_log(work).map_err(|e| e.to_string())?
    } else {
        Evidence::default()
    };
    if let Some(count) = answered {
        evidence.answered = count;
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("cannot start a runtime: {e}"))?;
    runtime
        .block_on(verdict::verdict(role, brief, work, &evidence, &GhCli))
        .map_err(|e| e.to_string())
}

/// The Stop hook's end-of-run check: the failures of [`verdict_of`].
fn end_check(role: Role, brief: &Brief, work: &Path) -> Result<Vec<String>, String> {
    verdict_of(role, brief, work, None)
        .map(|report| report.failures.into_iter().map(|f| f.what).collect())
}

/// Prints the verdict's failures and notes; the exit code is `FINDINGS` when there are failures.
fn print_report(report: &Report, out: &mut impl Write) -> Result<u8> {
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

fn read_brief(path: &Path) -> Result<Brief> {
    let text = fs::read_to_string(path)
        .with_context(|| format!("cannot read the brief {}", path.display()))?;
    Brief::parse(&text).with_context(|| format!("invalid brief {}", path.display()))
}

fn keys(dir: &Path, epic: Option<&str>, out: &mut impl Write, err: &mut impl Write) -> Result<u8> {
    match loom_plan::keys::assign(dir, epic) {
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

    use loom::verdict::{Check, Finding};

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
            let text = hook_text(
                event,
                Err("bad".into()),
                Ok(PathBuf::new()),
                &mut std::io::empty(),
            );
            assert!(text.contains("bad"), "{text}");
        }
    }

    // AC: TU-04.4
    #[test]
    fn an_unusable_role_still_reads_the_whole_input() {
        let mut input = std::io::Cursor::new(b"{\"hook_event_name\":\"Stop\"}".to_vec());
        let text = hook_text(
            Event::Stop,
            Err("bad".into()),
            Ok(PathBuf::new()),
            &mut input,
        );
        assert!(text.contains("bad"), "{text}");
        assert_eq!(
            usize::try_from(input.position()),
            Ok(input.get_ref().len()),
            "the hook left input unread"
        );
    }

    #[test]
    fn a_failing_stdin_denies_in_worker_mode_and_is_silent_without_a_role() {
        struct Broken;
        impl Read for Broken {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                Err(std::io::Error::other("broken"))
            }
        }
        let cwd = || Ok(PathBuf::new());
        let text = hook_text(
            Event::PreToolUse,
            Ok(Some(Role::Refiner)),
            cwd(),
            &mut Broken,
        );
        assert!(
            text.contains("deny") && text.contains("cannot read stdin"),
            "{text}"
        );
        assert_eq!(hook_text(Event::Stop, Ok(None), cwd(), &mut Broken), "");
    }

    #[test]
    fn a_missing_working_directory_denies_in_worker_mode_and_is_silent_without_a_role() {
        let lost = || Err(std::io::Error::other("gone"));
        let text = hook_text(
            Event::Stop,
            Ok(Some(Role::Refiner)),
            lost(),
            &mut std::io::empty(),
        );
        assert!(text.contains("cannot read the working directory"), "{text}");
        assert_eq!(
            hook_text(Event::Stop, Ok(None), lost(), &mut std::io::empty()),
            ""
        );
    }

    #[test]
    fn a_hook_output_that_cannot_be_written_still_exits_0() {
        struct Full;
        impl Write for Full {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Err(std::io::Error::other("full"))
            }
        }
        assert_eq!(emit(&mut Full, "{}"), OK);
    }

    #[test]
    fn a_report_prints_failures_and_notes_and_exits_by_the_failures() {
        let mut passing = Vec::new();
        let report = Report {
            failures: Vec::new(),
            notes: vec!["two reviews".to_owned()],
        };
        assert_eq!(print_report(&report, &mut passing).ok(), Some(OK));
        assert_eq!(
            String::from_utf8_lossy(&passing),
            "note: two reviews
"
        );
        let mut failing = Vec::new();
        let report = Report {
            failures: vec![Finding {
                check: Check::Role,
                what: "no plan".to_owned(),
            }],
            notes: Vec::new(),
        };
        assert_eq!(print_report(&report, &mut failing).ok(), Some(FINDINGS));
        assert_eq!(
            String::from_utf8_lossy(&failing),
            "fail: no plan
"
        );
    }
}
