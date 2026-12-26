//! `loom kit decider`: the worker's end of `ask_decider` (spec R-a, R-l).
//!
//! A stdio MCP server (`rmcp`, server name `loom`) with the one tool `ask_decider`, whose input
//! schema is P04's [`AskDecider`]. Each call is forwarded as one JSON line over the run's socket
//! (the wire of [`crate::decider_socket`]) and the reply is returned to the worker. Every call is
//! appended, with its reply or error, to the ask-decider log through
//! [`loom_run::decider_log::append_to`].
//!
//! On an approval the shim reads the document from the clone it runs in (capped at
//! `--max-document-bytes`; a missing, oversized or non-UTF-8 document is an error reply, logged)
//! and sends its text on the line, with the latest builder-check answer of the dispatch log. Loom
//! hashes the text itself (spec 10.5); the model's input schema does not change.

use std::future::Future;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use loom_core::kit::{AskDecider, AskKind, DeciderReply};
use loom_run::decider_log::{self, LogEntry};
use loom_run::dispatch::answers::latest_builder_check_at;
use loom_run::jsonl::{self, Capped};
use rmcp::handler::server::wrapper::{Json, Parameters};
use rmcp::model::{JsonObject, ListToolsResult, PaginatedRequestParams};
use rmcp::service::RequestContext;
use rmcp::transport::stdio;
use rmcp::{ErrorData, RoleServer, ServerHandler, ServiceExt, tool, tool_handler, tool_router};
use thiserror::Error;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;

use crate::decider_socket::{Request, Response};
use crate::digest::sha256_hex;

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
pub async fn serve(
    socket: PathBuf,
    log: PathBuf,
    max_document_bytes: u64,
) -> Result<(), DeciderMcpError> {
    let service = Shim {
        socket,
        log,
        max_document_bytes,
    }
    .serve(stdio())
    .await
    .map_err(|e| DeciderMcpError::Start(e.to_string()))?;
    service.waiting().await?;
    Ok(())
}

/// The shim: where the run's socket is, where its log goes and the cap on a document.
struct Shim {
    socket: PathBuf,
    log: PathBuf,
    max_document_bytes: u64,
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
        let request = self.request(&ask);
        let sha256 = request
            .as_ref()
            .ok()
            .and_then(|r| r.document.as_deref())
            .map(|text| sha256_hex(text.as_bytes()));
        let result = match request {
            Ok(request) => forward(&self.socket, &request).await,
            Err(error) => Err(error),
        };
        let entry = match &result {
            Ok(reply) => LogEntry::replied(ask, reply.clone()),
            Err(error) => LogEntry::failed(ask, error.clone()),
        };
        let entry = match sha256 {
            Some(sha256) => entry.with_document_sha256(sha256),
            None => entry,
        };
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

impl Shim {
    /// The socket line for `ask`; an approval carries its document and the latest builder-check
    /// answer. Why there is no line is the error: it is the call's reply to the worker.
    fn request(&self, ask: &AskDecider) -> Result<Request, String> {
        let mut request = Request {
            ask: ask.clone(),
            document: None,
            builder_check: None,
        };
        if ask.kind == AskKind::Approval {
            request.document = Some(self.document(ask)?);
            request.builder_check = self.builder_check();
        }
        Ok(request)
    }

    /// The text of the document the approval names, read from the clone.
    fn document(&self, ask: &AskDecider) -> Result<String, String> {
        let name = ask
            .document
            .as_deref()
            .ok_or("an approval names no document")?;
        let relative = Path::new(name);
        if relative.is_absolute()
            || relative
                .components()
                .any(|c| matches!(c, Component::ParentDir | Component::Prefix(_)))
        {
            return Err(format!(
                "the document {name} is not a path inside the clone"
            ));
        }
        let work = clone_root(&self.log)?;
        let cap = self.max_document_bytes;
        match jsonl::read_capped(&work.join(relative), cap) {
            Ok(Some(Capped::Whole(bytes))) => String::from_utf8(bytes)
                .map_err(|_| format!("the document {name} is not UTF-8 text")),
            Ok(Some(Capped::Cut(_))) => Err(format!(
                "the document {name} is bigger than {cap} bytes, the cap on documents"
            )),
            Ok(None) => Err(format!("the document {name} does not exist in the clone")),
            Err(e) => Err(format!("cannot read the document {name}: {e}")),
        }
    }

    /// The latest builder-check answer of the dispatch log next to the ask-decider log, if any.
    fn builder_check(&self) -> Option<String> {
        let dispatches = self.log.with_file_name("dispatches.jsonl");
        match latest_builder_check_at(&dispatches) {
            Ok(answer) => answer,
            Err(e) => {
                tracing::warn!("cannot read the dispatch log {}: {e}", dispatches.display());
                None
            }
        }
    }
}

/// The clone's root from the ask-decider log, `<clone>/.git/loom/ask-decider.jsonl`.
fn clone_root(log: &Path) -> Result<PathBuf, String> {
    let git_dir = log.parent().and_then(Path::parent);
    match git_dir {
        Some(dir) if dir.file_name().is_some_and(|n| n == ".git") => dir
            .parent()
            .map(Path::to_path_buf)
            .ok_or_else(|| format!("{} has no clone around it", log.display())),
        _ => Err(format!(
            "{} is not inside a clone's .git directory",
            log.display()
        )),
    }
}

/// Sends `request` over the socket at `socket` and reads the reply; every failure is its text.
async fn forward(socket: &Path, request: &Request) -> Result<DeciderReply, String> {
    let reach =
        |e: std::io::Error| format!("cannot reach the decider at {}: {e}", socket.display());
    let stream = UnixStream::connect(socket).await.map_err(reach)?;
    let (read, mut write) = stream.into_split();
    let mut line = serde_json::to_string(request).map_err(|e| e.to_string())?;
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
