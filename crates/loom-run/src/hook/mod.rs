//! The kit's hooks (spec R-i, R-j, R-u, §5.3): what Claude Code's `SessionStart`, `PreToolUse`,
//! `PostToolUse` and `Stop` hooks print in a worker run.
//!
//! [`handle`] reads the hook JSON the CLI sends on stdin and returns the JSON to print. It never
//! panics and never fails outward: in worker mode every failure becomes a denial, a block or a
//! context line carrying the error, so a broken run cannot pass as a silent allow. Without a role
//! (a planning session) every event prints nothing. A new event is one module and one arm of
//! [`handle`].

mod input;
mod output;
mod post_tool_use;
mod pre_tool_use;
mod session_start;
mod stop;

use std::path::{Path, PathBuf};

use loom_core::kit::{Brief, Role};

/// A hook event the kit handles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// A session starts: the kit's overlay and the brief's summary go in as context.
    SessionStart,
    /// A tool is about to run: some calls are denied.
    PreToolUse,
    /// A tool has run: the builder check's answer is recorded.
    PostToolUse,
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

/// What a hook prints when it is in worker mode but cannot work (an unreadable role, stdin or
/// working directory): a denial, a block or a context line carrying `reason`, so the failure never
/// passes as a silent allow.
#[must_use]
pub fn unusable(event: Event, reason: &str) -> HookOutput {
    match event {
        Event::SessionStart => output::context(&format!("Loom workflow kit error: {reason}")),
        Event::PreToolUse => output::deny(reason),
        // A tool that already ran cannot be denied, and the hook never blocks it.
        Event::PostToolUse => HookOutput::empty(),
        Event::Stop => output::block(reason),
    }
}

/// The end-of-run check the Stop hook runs: the failures of the work of `role` in the work tree
/// against its brief (empty when it passes), or why the check could not be made.
pub type EndCheck<'a> = &'a dyn Fn(Role, &Brief, &Path) -> Result<Vec<String>, String>;

/// P04's own end-of-run check ([`crate::check::run`]), which counts the answers in the clone's log.
fn role_check(role: Role, brief: &Brief, work: &Path) -> Result<Vec<String>, String> {
    crate::check::run(role, brief, work, None)
        .map(|report| report.failures.into_iter().map(|f| f.what).collect())
        .map_err(|e| e.to_string())
}

/// Handles one hook call: `stdin` is the hook JSON the CLI sent.
#[must_use]
pub fn handle(event: Event, env: &HookEnv, stdin: &str) -> HookOutput {
    handle_with(event, env, stdin, &role_check)
}

/// [`handle`] with the Stop hook's end-of-run check given: the `loom` binary passes the combined
/// verdict, which needs `loom-gate` and so lives above this crate.
#[must_use]
pub fn handle_with(
    event: Event,
    env: &HookEnv,
    stdin: &str,
    end_check: EndCheck<'_>,
) -> HookOutput {
    let Some(role) = env.role else {
        return HookOutput::empty();
    };
    let input = input::HookInput::parse(stdin);
    let work = input::work_dir(&input, env);
    match event {
        Event::SessionStart => session_start::run(role, env, &input),
        Event::PreToolUse => pre_tool_use::run(role, env, &input, &work),
        Event::PostToolUse => post_tool_use::run(role, env, &input, &work),
        Event::Stop => stop::run(role, env, &input, &work, end_check),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unusable_denies_blocks_or_adds_context_with_the_reason() {
        let deny = unusable(Event::PreToolUse, "why").stdout;
        assert!(deny.contains(r#""permissionDecision":"deny""#) && deny.contains("why"));
        let block = unusable(Event::Stop, "why").stdout;
        assert!(block.contains(r#""decision":"block""#) && block.contains("why"));
        let context = unusable(Event::SessionStart, "why").stdout;
        assert!(context.contains("Loom workflow kit error: why"));
    }
}
