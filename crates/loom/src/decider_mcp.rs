//! `loom kit decider`: the worker's end of `ask_decider` (spec R-a, R-l).
//!
//! A stdio MCP server (`rmcp`, server name `loom`) with the one tool `ask_decider`, whose input
//! schema is P04's [`AskDecider`]. Each call is forwarded as one JSON line over the run's socket
//! (the wire of [`crate::decider_socket`]) and the reply is returned to the worker. Every call is
//! appended, with its reply or error, to the ask-decider log through
//! [`loom_run::decider_log::append_to`].

use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use loom_core::kit::{AskDecider, DeciderReply};
use loom_run::decider_log::{self, LogEntry};
use rmcp::handler::server::wrapper::{Json, Parameters};
use rmcp::model::{JsonObject, ListToolsResult, PaginatedRequestParams};
use rmcp::service::RequestContext;
use rmcp::transport::stdio;
use rmcp::{ErrorData, RoleServer, ServerHandler, ServiceExt, tool, tool_handler, tool_router};
use thiserror::Error;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;

use crate::decider_socket::{Request, Response};

/// The MCP server's name; the tool is `mcp__loom__ask_decider` to the worker.
pub const SERVER_NAME: &str = "loom";

/// The shim could not serve.
#[derive(Debug, Error)]
pub enum DeciderMcpError {
    /// The MCP session could not start.
    #[error("cannot start the MCP server: {0}")]
    Start(String),
    /// The MCP session ended abnormally.
    #[error("the MCP server stopped: {0}")]
    Stopped(#[from] tokio::task::JoinError),
}

/// Serves `ask_decider` on stdin and stdout until the client closes the session.
///
/// # Errors
/// [`DeciderMcpError`] when the session can't start or ends abnormally.
pub async fn serve(socket: PathBuf, log: PathBuf) -> Result<(), DeciderMcpError> {
    let service = Shim { socket, log }
        .serve(stdio())
        .await
        .map_err(|e| DeciderMcpError::Start(e.to_string()))?;
    service.waiting().await?;
    Ok(())
}

/// The shim: where the run's socket is and where its log goes.
struct Shim {
    socket: PathBuf,
    log: PathBuf,
}

/// P04's input schema of `ask_decider`, the contract's own (`loom_core::kit::schemas`).
fn ask_schema() -> Arc<JsonObject> {
    let schema = loom_core::kit::schemas()
        .into_iter()
        .find(|(name, _)| *name == "ask-decider")
        .map(|(_, schema)| schema.to_value());
    match schema {
        Some(serde_json::Value::Object(map)) => Arc::new(map),
        _ => Arc::default(),
    }
}

#[tool_router]
impl Shim {
    #[tool(
        name = "ask_decider",
        description = "Ask the decider a question (kind: question) or for approval of a document (kind: approval).",
        input_schema = ask_schema()
    )]
    async fn ask_decider(
        &self,
        Parameters(ask): Parameters<AskDecider>,
    ) -> Result<Json<DeciderReply>, String> {
        let result = forward(&self.socket, &ask).await;
        let entry = match &result {
            Ok(reply) => LogEntry::replied(ask, reply.clone()),
            Err(error) => LogEntry::failed(ask, error.clone()),
        }
        .with_head(clone_head(&self.log));
        if let Err(e) = decider_log::append_to(&self.log, &entry) {
            tracing::warn!(
                "cannot append to the ask-decider log {}: {e}",
                self.log.display()
            );
        }
        result.map(Json)
    }
}

// `list_tools` is written out (the macro's own is `async` without an `.await`, which clippy
// flags); the macro fills in `call_tool`, `get_tool` and `get_info`.
#[tool_handler(name = "loom")]
impl ServerHandler for Shim {
    fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> impl Future<Output = Result<ListToolsResult, ErrorData>> + Send + '_ {
        std::future::ready(Ok(ListToolsResult {
            tools: Self::tool_router().list_all(),
            ..ListToolsResult::default()
        }))
    }
}

/// The clone's `HEAD`, read by the git CLI from the git directory the log lives in
/// (`<git dir>/loom/ask-decider.jsonl`, [`loom_run::decider_log`]): `--git-dir` names it outright,
/// so it works in a normal clone and in a linked worktree alike, whatever the shim's own
/// directory. When it cannot be read the entry keeps an empty head and the reason is logged; the
/// verdict then reads the approval as one with no usable head.
fn clone_head(log: &Path) -> String {
    match read_head(log) {
        Ok(head) => head,
        Err(reason) => {
            tracing::warn!("cannot read the clone's HEAD for the ask-decider log: {reason}");
            String::new()
        }
    }
}

fn read_head(log: &Path) -> Result<String, String> {
    let git_dir = log
        .parent()
        .and_then(Path::parent)
        .ok_or_else(|| format!("{} is not inside a git directory", log.display()))?;
    let out = std::process::Command::new("git")
        .arg("--git-dir")
        .arg(git_dir)
        .args(["rev-parse", "HEAD"])
        .output()
        .map_err(|e| format!("cannot start git: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_owned());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// Sends `ask` over the socket at `socket` and reads the reply; every failure is its text.
async fn forward(socket: &Path, ask: &AskDecider) -> Result<DeciderReply, String> {
    let reach =
        |e: std::io::Error| format!("cannot reach the decider at {}: {e}", socket.display());
    let stream = UnixStream::connect(socket).await.map_err(reach)?;
    let (read, mut write) = stream.into_split();
    let request = Request { ask: ask.clone() };
    let mut line = serde_json::to_string(&request).map_err(|e| e.to_string())?;
    line.push('\n');
    write.write_all(line.as_bytes()).await.map_err(reach)?;
    let mut reply = String::new();
    BufReader::new(read)
        .read_line(&mut reply)
        .await
        .map_err(reach)?;
    if reply.is_empty() {
        return Err("the decider closed the connection without a reply".to_owned());
    }
    match serde_json::from_str::<Response>(&reply) {
        Ok(Response::Reply(reply)) => Ok(reply),
        Ok(Response::Error(error)) => Err(error),
        Err(e) => Err(format!("cannot read the decider's reply: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tool_takes_p04s_input_schema() {
        let (_, schema) = loom_core::kit::schemas()
            .into_iter()
            .find(|(name, _)| *name == "ask-decider")
            .expect("the contract has the ask schema");
        assert_eq!(
            serde_json::Value::Object((*ask_schema()).clone()),
            schema.to_value()
        );
        let tools = Shim::tool_router().list_all();
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0].name, "ask_decider");
        assert_eq!(tools[0].input_schema, ask_schema());
        assert_eq!(SERVER_NAME, "loom");
    }
}
