//! A stub `ask_decider` MCP server for the live kit test (`tests/kit_live.rs`). Test tooling, not
//! shipped code. It speaks MCP over stdio, offers the one tool `ask_decider` (input schema:
//! `loom_core::kit::AskDecider`), appends every call as a JSON line to the file named by
//! `STUB_DECIDER_LOG`, and answers with the fixed reply of `tests/support/decider_reply.rs`.

#[path = "../tests/support/decider_reply.rs"]
mod decider_reply;

use std::fs::{self, OpenOptions};
use std::future::Future;
use std::io::Write;
use std::path::PathBuf;

use loom_core::kit::{AskDecider, DeciderReply};
use rmcp::handler::server::wrapper::{Json, Parameters};
use rmcp::model::{ListToolsResult, PaginatedRequestParams};
use rmcp::service::RequestContext;
use rmcp::transport::stdio;
use rmcp::{ErrorData, RoleServer, ServerHandler, ServiceExt, tool, tool_handler, tool_router};

/// The server: remembers where to log.
struct Stub {
    log: PathBuf,
}

impl Stub {
    /// Appends `ask` as one JSON line; a log that cannot be written must not stop the answer.
    fn record(&self, ask: &AskDecider) {
        let Ok(mut line) = serde_json::to_string(ask) else {
            return;
        };
        line.push('\n');
        if let Some(parent) = self.log.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&self.log) {
            let _ = file.write_all(line.as_bytes());
        }
    }
}

#[tool_router]
impl Stub {
    #[tool(
        name = "ask_decider",
        description = "Ask the decider a question (kind: question) or for approval of a document (kind: approval)."
    )]
    fn ask_decider(&self, Parameters(ask): Parameters<AskDecider>) -> Json<DeciderReply> {
        self.record(&ask);
        Json(decider_reply::reply(&ask))
    }
}

// `list_tools` is written out (the macro's own is `async` without an `.await`, which clippy
// flags); the macro fills in `call_tool`, `get_tool` and `get_info`.
#[tool_handler]
impl ServerHandler for Stub {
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

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let log = std::env::var_os("STUB_DECIDER_LOG").ok_or("STUB_DECIDER_LOG is not set")?;
    let service = Stub {
        log: PathBuf::from(log),
    }
    .serve(stdio())
    .await?;
    service.waiting().await?;
    Ok(())
}
