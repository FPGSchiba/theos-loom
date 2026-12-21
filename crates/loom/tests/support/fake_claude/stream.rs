//! The transcript on stdout: `stream-json` lines in the shapes P03's parser reads.

use std::io::Write;

use serde_json::{Value, json};

/// Writes `text` to stdout and flushes it.
pub fn out(text: &str) -> Result<(), String> {
    let mut stdout = std::io::stdout().lock();
    stdout
        .write_all(text.as_bytes())
        .and_then(|()| stdout.flush())
        .map_err(|e| format!("stdout: {e}"))
}

fn line(value: &Value) -> Result<(), String> {
    out(&format!("{value}\n"))
}

/// The `system`/`init` line.
pub fn init() -> Result<(), String> {
    line(&json!({
        "type": "system", "subtype": "init", "session_id": "fake-session", "model": "fake",
        "claude_code_version": "9.9.9"
    }))
}

/// An assistant message of text, with a little usage.
pub fn say(text: &str) -> Result<(), String> {
    line(&json!({"type": "assistant", "message": {
        "id": "msg_fake", "model": "fake",
        "usage": {"input_tokens": 3, "output_tokens": 2},
        "content": [{"type": "text", "text": text}]
    }}))
}

/// A tool use and its result: what a step did.
pub fn tool(name: &str, input: &Value, output: &str) -> Result<(), String> {
    line(&json!({"type": "assistant", "message": {
        "id": "msg_fake", "model": "fake",
        "usage": {"input_tokens": 3, "output_tokens": 2},
        "content": [{"type": "tool_use", "id": "toolu_fake", "name": name, "input": input}]
    }}))?;
    line(&json!({"type": "user", "message": {
        "role": "user",
        "content": [{"type": "tool_result", "tool_use_id": "toolu_fake", "content": output}]
    }}))
}

/// The `result` line that ends the run.
pub fn result(is_error: bool) -> Result<(), String> {
    line(&json!({
        "type": "result", "subtype": if is_error { "error_during_execution" } else { "success" },
        "is_error": is_error, "result": "done", "total_cost_usd": 0.0
    }))
}
