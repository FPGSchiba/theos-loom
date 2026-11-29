//! The kit's hooks (spec R-i, R-j, R-u, §5.3): what Claude Code's `SessionStart`, `PreToolUse`
//! and `Stop` hooks print in a worker run.
//!
//! [`handle`] reads the hook JSON the CLI sends on stdin and returns the JSON to print. It never
//! panics and never fails outward: in worker mode every failure becomes a denial, a block or a
//! context line carrying the error, so a broken run cannot pass as a silent allow. Without a role
//! (a planning session) every event prints nothing. A new event is one module and one arm of
//! [`handle`].

mod input;
mod output;
mod pre_tool_use;
mod session_start;
mod stop;

use std::path::PathBuf;

use loom_core::kit::Role;

/// A hook event the kit handles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// A session starts: the kit's overlay and the brief's summary go in as context.
    SessionStart,
    /// A tool is about to run: some calls are denied.
    PreToolUse,
    /// The agent wants to stop: the role's end-of-run check decides.
    Stop,
}

/// What a hook knows besides its stdin.
#[derive(Debug, Clone)]
pub struct HookEnv {
    /// The worker's role (`LOOM_ROLE`); `None` outside a worker run.
    pub role: Option<Role>,
    /// The run brief (`LOOM_BRIEF`).
    pub brief: Option<PathBuf>,
    /// The kit's directory (`CLAUDE_PLUGIN_ROOT`).
    pub plugin_root: Option<PathBuf>,
    /// The process's working directory; the hook input's `cwd` takes its place when it has one.
    pub work: PathBuf,
}

/// What a hook prints.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookOutput {
    /// The text for stdout; empty when the hook has no decision.
    pub stdout: String,
}

impl HookOutput {
    fn empty() -> Self {
        Self {
            stdout: String::new(),
        }
    }
}

/// Handles one hook call: `stdin` is the hook JSON the CLI sent.
#[must_use]
pub fn handle(event: Event, env: &HookEnv, stdin: &str) -> HookOutput {
    let Some(role) = env.role else {
        return HookOutput::empty();
    };
    let input = input::HookInput::parse(stdin);
    let work = input::work_dir(&input, env);
    match event {
        Event::SessionStart => session_start::run(role, env, &input),
        Event::PreToolUse => pre_tool_use::run(role, env, &input, &work),
        Event::Stop => stop::run(role, env, &input, &work),
    }
}
