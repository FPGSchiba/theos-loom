//! The transcript on stdout: `stream-json` lines in the shapes P03's parser reads.

use std::io::Write;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::{Value, json};

/// The run's id, which every id of the transcript carries: two runs share no message id or session.
static RUN: OnceLock<String> = OnceLock::new();
/// How many messages the transcript has so far.
static MESSAGES: AtomicUsize = AtomicUsize::new(0);

fn run_id() -> &'static str {
    RUN.get().map_or("unknown", String::as_str)
}

/// A message id of this run's transcript, new each time.
fn message_id() -> String {
    format!(
        "msg_{}_{}",
        run_id(),
        MESSAGES.fetch_add(1, Ordering::SeqCst)
    )
}

/// Writes `text` to stdout and flushes it.
pub fn out(text: &str) -> Result<(), String> {
    let mut stdout = std::io::stdout().lock();
    stdout
        .write_all(text.as_bytes())
        .and_then(|()| stdout.flush())
        .map_err(|e| format!("stdout: {e}"))
}

/// A line of the transcript as the script has it.
pub fn line(value: &Value) -> Result<(), String> {
    out(&format!("{value}\n"))
}

/// The `system`/`init` line of run `run`.
pub fn init(run: &str) -> Result<(), String> {
    // A second call keeps the first run id: one process is one run.
    let _ = RUN.set(run.to_owned());
    line(&json!({
        "type": "system", "subtype": "init", "session_id": format!("session-{run}"), "model": "fake",
        "claude_code_version": "9.9.9"
    }))
}

/// An assistant message of text, with a little usage.
pub fn say(text: &str) -> Result<(), String> {
    line(&json!({"type": "assistant", "message": {
        "id": message_id(), "model": "fake",
        "usage": {"input_tokens": 3, "output_tokens": 2},
        "content": [{"type": "text", "text": text}]
    }}))
}

/// A tool use and its result: what a step did.
pub fn tool(name: &str, input: &Value, output: &str) -> Result<(), String> {
    let tool_id = format!("toolu_{}_{}", run_id(), MESSAGES.load(Ordering::SeqCst));
    line(&json!({"type": "assistant", "message": {
        "id": message_id(), "model": "fake",
        "usage": {"input_tokens": 3, "output_tokens": 2},
        "content": [{"type": "tool_use", "id": &tool_id, "name": name, "input": input}]
    }}))?;
    line(&json!({"type": "user", "message": {
        "role": "user",
        "content": [{"type": "tool_result", "tool_use_id": &tool_id, "content": output}]
    }}))
}

/// The `result` line that ends the run.
pub fn result(is_error: bool) -> Result<(), String> {
    line(&json!({
        "type": "result", "subtype": if is_error { "error_during_execution" } else { "success" },
        "is_error": is_error, "result": "done", "total_cost_usd": 0.0
    }))
}
