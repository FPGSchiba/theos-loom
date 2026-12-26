//! The decider as the CLI reaches it: the MCP server `loom` of `--mcp-config`, started as a child
//! process, spoken to over its stdio with `rmcp`'s client. In a run it is the real
//! `loom kit decider`.

use loom_core::kit::{AskDecider, DeciderReply};
use rmcp::ServiceExt;
use rmcp::model::CallToolRequestParams;
use rmcp::service::{RoleClient, RunningService};
use serde_json::Value;
use tokio::process::{Child, Command};

/// A connected `ask_decider` server.
pub struct Decider {
    client: RunningService<RoleClient, ()>,
    child: Child,
}

/// `${NAME}` in `text`, replaced by the variable's value (nothing when unset).
fn expand(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("${") {
        let Some(end) = rest[start..].find('}') else {
            break;
        };
        out.push_str(&rest[..start]);
        out.push_str(&std::env::var(&rest[start + 2..start + end]).unwrap_or_default());
        rest = &rest[start + end + 1..];
    }
    out.push_str(rest);
    out
}

/// The `--mcp-config` argument of the CLI's arguments.
fn config_of(args: &[String]) -> Result<Value, String> {
    let text = args
        .iter()
        .position(|a| a == "--mcp-config")
        .and_then(|i| args.get(i + 1))
        .ok_or("no --mcp-config argument")?;
    serde_json::from_str(text).map_err(|e| format!("--mcp-config: {e}"))
}

impl Decider {
    /// Starts the server `loom` of the `--mcp-config` in `args` and connects to it.
    pub async fn connect(args: &[String]) -> Result<Self, String> {
        let config = config_of(args)?;
        let server = &config["mcpServers"]["loom"];
        let program = server["command"]
            .as_str()
            .ok_or("the MCP server `loom` has no command")?;
        let server_args: Vec<String> = server["args"]
            .as_array()
            .map(|a| a.iter().filter_map(Value::as_str).map(expand).collect())
            .unwrap_or_default();
        let mut child = Command::new(program)
            .args(&server_args)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .map_err(|e| format!("cannot start {program}: {e}"))?;
        let stdout = child.stdout.take().ok_or("no stdout")?;
        let stdin = child.stdin.take().ok_or("no stdin")?;
        let client = ()
            .serve((stdout, stdin))
            .await
            .map_err(|e| format!("cannot connect to {program}: {e}"))?;
        Ok(Self { client, child })
    }

    /// Calls `ask_decider` and returns the decider's reply.
    pub async fn ask(&self, ask: &AskDecider) -> Result<DeciderReply, String> {
        let Value::Object(arguments) = serde_json::to_value(ask).map_err(|e| e.to_string())? else {
            return Err("an ask is an object".to_owned());
        };
        let result = self
            .client
            .call_tool(CallToolRequestParams::new("ask_decider").with_arguments(arguments))
            .await
            .map_err(|e| format!("ask_decider: {e}"))?;
        if result.is_error == Some(true) {
            return Err(format!("ask_decider failed: {result:?}"));
        }
        let reply = result
            .structured_content
            .ok_or("ask_decider gave no reply")?;
        serde_json::from_value(reply).map_err(|e| format!("ask_decider reply: {e}"))
    }

    /// Ends the session and waits for the server to end.
    pub async fn close(mut self) -> Result<(), String> {
        self.client.cancel().await.map_err(|e| e.to_string())?;
        self.child.wait().await.map(drop).map_err(|e| e.to_string())
    }
}
