//! A scripted fake Claude Code CLI for `loom`'s driver and step tests (spec §5.5). Test tooling,
//! not shipped code. Cargo builds it as the example `fake_worker` (see `crates/loom/Cargo.toml`),
//! next to `fake_gh`; the local launcher runs it as `claude`.
//!
//! - `update` exits 0; `--version` prints `9.9.9 (Fake)`, as P03's fake CLI does.
//! - `hostile <clone> <markers> <borrowed> <secret log>` arms a clone with a hostile worker's
//!   traps (`hostile.rs`) and exits.
//! - `-p …` reads the prompt from stdin and acts by the environment:
//!   - `LOOM_ROLE` is the role: `refiner`, `implementer` or `slicer`. The brief is the file
//!     `LOOM_BRIEF` names.
//!   - `FAKE_CLAUDE_SCRIPT` names a JSON file, the script (see `script.rs`): `fail` makes the run
//!     exit 1 before it does anything, `skip` lists the steps the role leaves out. No script is
//!     the happy path.
//!   - `FAKE_CLAUDE_GH` is the `gh` program the implementer opens its pull request with (the fake
//!     `gh`; the files it reads and writes are named in its own environment, `FAKE_GH_STATE`).
//!   - `FAKE_CLAUDE_REPORT` names a file the run writes what it was given to: its arguments, its
//!     prompt, its `LOOM_*` variables, the files of its planning copy and the steps it did.
//!   - It prints a `stream-json` transcript, in the shapes P03's stream parser reads.
//!
//! The refiner asks the decider through `--mcp-config`'s server `loom`, which is the real
//! `loom kit decider`, as an MCP client. The roles are one module each.

mod git;
mod hostile;
mod implementer;
mod mcp;
mod refiner;
mod report;
mod script;
mod slicer;
mod stream;

use std::io::Read;
use std::process::ExitCode;

use loom_core::kit::{Brief, ENV_BRIEF, ENV_ROLE, Role};

use report::Report;
use script::Script;

/// What a role's routine is given.
pub struct Ctx {
    /// The brief of the run.
    pub brief: Brief,
    /// The script.
    pub script: Script,
    /// The arguments the CLI was started with.
    pub args: Vec<String>,
    /// What the run did; the routine fills it.
    pub report: Report,
}

/// Ends the process with `code` and skips what would run at its exit, where it can. Loom kills the CLI as
/// soon as the transcript says enough (a limit, a failed sign-in), and under coverage an instrumented
/// process writes its profile at its exit: one that is killed meanwhile leaves half a profile, which spoils
/// the whole measurement.
#[cfg(unix)]
fn leave(code: u8) -> ExitCode {
    use std::os::unix::process::CommandExt;
    let mut shell = std::process::Command::new("sh");
    // `exec` comes back only when there is no shell.
    let _ = shell.args(["-c", &format!("exit {code}")]).exec();
    ExitCode::from(code)
}

/// As on Unix, without the haste: no worker runs here.
#[cfg(not(unix))]
fn leave(code: u8) -> ExitCode {
    ExitCode::from(code)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("update") => stream::out("Up to date (fake)\n").map(|()| 0),
        Some("--version") => stream::out("9.9.9 (Fake)\n").map(|()| 0),
        Some("hostile") => arm_only(&args[1..]).map(|()| 0),
        Some("-p") => prompt(args),
        _ => Err(format!("unknown arguments {args:?}")),
    };
    match result {
        Ok(code) => leave(code),
        Err(message) => {
            // Nothing more can be done when stderr is gone.
            let _ = std::io::Write::write_all(
                &mut std::io::stderr().lock(),
                format!("fake_claude: {message}\n").as_bytes(),
            );
            leave(1)
        }
    }
}

/// `hostile <clone> <markers> <borrowed> <secret log>`: arms a clone with the traps of a hostile
/// worker and does nothing else (for a test that runs git in it on purpose).
fn arm_only(args: &[String]) -> Result<(), String> {
    let [work, markers, borrowed, secret_log] = args else {
        return Err(format!("hostile wants 4 arguments, not {args:?}"));
    };
    let traps = script::Hostile {
        markers: markers.into(),
        borrowed: borrowed.into(),
        secret_log: secret_log.into(),
        inside: String::new(),
    };
    hostile::arm(std::path::Path::new(work), &traps)
}

fn var(name: &str) -> Result<String, String> {
    std::env::var(name).map_err(|_| format!("{name} is not set"))
}

/// Plays the run; returns the code to exit with.
fn prompt(args: Vec<String>) -> Result<u8, String> {
    let mut stdin = String::new();
    std::io::stdin()
        .read_to_string(&mut stdin)
        .map_err(|e| format!("stdin: {e}"))?;
    let role: Role = var(ENV_ROLE)?.parse().map_err(|e| format!("{e}"))?;
    let brief_path = var(ENV_BRIEF)?;
    let text = std::fs::read_to_string(&brief_path).map_err(|e| format!("{brief_path}: {e}"))?;
    let brief = Brief::parse(&text).map_err(|e| format!("{brief_path}: {e}"))?;
    let script = Script::load()?;
    stream::init(&brief.run_id.to_string())?;
    script.hang()?;
    if !script.first_lines.is_empty() {
        for line in &script.first_lines {
            stream::line(line)?;
        }
        return Ok(1);
    }
    let mut ctx = Ctx {
        report: Report::new(role, &args, &stdin, &brief),
        brief,
        script,
        args,
    };
    if ctx.script.fail || ctx.script.fails_first(&role.to_string())? {
        ctx.report.write()?;
        stream::say("failing, as scripted")?;
        stream::result(true)?;
        return Ok(1);
    }
    let fails_late = ctx.script.fails_after_first(&role.to_string())?;
    match role {
        Role::Refiner => refiner::run(&mut ctx)?,
        Role::Implementer => implementer::run(&mut ctx)?,
        Role::Slicer => slicer::run(&mut ctx)?,
    }
    if let Some(question) = &ctx.script.asks {
        refiner::one_question(&ctx, question)?;
    }
    if !ctx.script.commit_files.is_empty() {
        let work = std::env::current_dir().map_err(|e| e.to_string())?;
        let mut paths = Vec::new();
        for (path, text) in &ctx.script.commit_files {
            let target = work.join(path);
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            }
            std::fs::write(&target, text).map_err(|e| e.to_string())?;
            paths.push(path.as_str());
        }
        git::commit(&work, &paths, "chore: more than the role asks")?;
    }
    if ctx.script.pushes_first(&role.to_string())? {
        let work = std::env::current_dir().map_err(|e| e.to_string())?;
        git::run(&work, &["push", "-q", "origin", "HEAD"])?;
    }
    if ctx.script.person_pushes_first(&role.to_string())? {
        let work = std::env::current_dir().map_err(|e| e.to_string())?;
        git::person_pushes(&work)?;
    }
    if ctx.script.rewrites_first(&role.to_string())? {
        let work = std::env::current_dir().map_err(|e| e.to_string())?;
        git::amend(&work, "docs: said better")?;
    }
    if ctx.script.breaks_clone_first(&role.to_string())? {
        let work = std::env::current_dir().map_err(|e| e.to_string())?;
        git::run(&work, &["checkout", "-q", "--detach"])?;
    }
    if let Some(folder) = &ctx.script.close_folder {
        std::fs::create_dir_all(format!("{folder}/inner")).map_err(|e| e.to_string())?;
        let closed = std::process::Command::new("chmod")
            .args(["000", folder])
            .status()
            .map_err(|e| e.to_string())?;
        if !closed.success() {
            return Err(format!("chmod {folder}: {closed}"));
        }
    }
    if let Some(traps) = &ctx.script.hostile {
        let work = std::env::current_dir().map_err(|e| e.to_string())?;
        hostile::arm(&work, traps)?;
        ctx.report.step("hostile");
    }
    if !ctx.script.last_lines.is_empty() {
        ctx.report.write()?;
        for line in &ctx.script.last_lines {
            stream::line(line)?;
        }
        return Ok(1);
    }
    if fails_late {
        ctx.report.write()?;
        stream::say("failing after the work, as scripted")?;
        stream::result(true)?;
        return Ok(1);
    }
    ctx.report.write()?;
    stream::result(false)?;
    Ok(0)
}
