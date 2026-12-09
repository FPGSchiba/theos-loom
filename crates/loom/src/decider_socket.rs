//! `ask_decider` over a run's Unix socket (spec R-a): Loom's end of it.
//!
//! Each run gets its own socket, so Loom knows the run from the socket and never from the
//! worker's word. The wire is JSON lines: a request `{"ask": AskDecider}`, a reply
//! `{"reply": DeciderReply}` or `{"error": "<text>"}`, one reply per request, several requests per
//! connection. [`serve_run`] decides each call with the [`Decider`] by its kind and records it,
//! with the clone's `HEAD`, in the run's `decider_calls`. A line it can't read, a decider error, a
//! call after the run was cancelled and a call it can't record each get an error reply, and the
//! server keeps serving (plan, Review Focus 4).

use std::ffi::OsStr;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicI32, Ordering};

use loom_core::decider::{Decider, DeciderContext};
use loom_core::kit::{AskDecider, AskKind, DeciderReply};
use loom_core::run::RunId;
use loom_store::runs::{DeciderCall, RunStore};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio_util::sync::CancellationToken;

/// The longest request line read; a longer one gets an error reply and is skipped.
pub const MAX_LINE: usize = 1024 * 1024;

/// How much of an unreadable line is kept in its record.
const KEPT_OF_UNREADABLE: usize = 4096;

/// One request on the socket.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    /// The worker's call.
    pub ask: AskDecider,
}

/// The reply to one request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Response {
    /// The decider's reply.
    Reply(DeciderReply),
    /// Why the call got no reply.
    Error(String),
}

/// What [`serve_run`] serves: one run's decider calls.
pub struct RunSocket {
    /// Who decides.
    pub decider: Arc<dyn Decider>,
    /// What the decider is told; its `work` is the run's clone, whose `HEAD` is recorded.
    pub ctx: DeciderContext,
    /// Where the calls are recorded.
    pub store: RunStore,
    /// The run the socket belongs to.
    pub run: RunId,
}

/// A served run: the run itself, the next call's number and the run's cancellation.
struct Served {
    socket: RunSocket,
    seq: AtomicI32,
    cancel: CancellationToken,
}

/// Serves the calls of one run on `listener` until `cancel` fires.
///
/// Each connection is served on its own task. Once `cancel` fires no new connection is accepted,
/// and a call that still comes on an open connection gets an error reply and is recorded; such a
/// connection is served until its peer closes it.
pub async fn serve_run(listener: UnixListener, socket: RunSocket, cancel: CancellationToken) {
    let served = Arc::new(Served {
        socket,
        seq: AtomicI32::new(1),
        cancel: cancel.clone(),
    });
    loop {
        tokio::select! {
            () = cancel.cancelled() => break,
            accepted = listener.accept() => match accepted {
                Ok((stream, _)) => {
                    tokio::spawn(serve_connection(Arc::clone(&served), stream));
                }
                Err(e) => tracing::warn!(run = %served.socket.run, "cannot accept on the decider socket: {e}"),
            },
        }
    }
}

/// Serves the requests of one connection, one reply line per request line.
async fn serve_connection(served: Arc<Served>, stream: UnixStream) {
    let (read, mut write) = stream.into_split();
    let mut read = BufReader::new(read);
    loop {
        let line = match read_line(&mut read).await {
            Ok(Some(line)) => line,
            Ok(None) => return,
            Err(e) => {
                tracing::warn!(run = %served.socket.run, "cannot read the decider socket: {e}");
                return;
            }
        };
        let response = served.handle(&line).await;
        let mut text = match serde_json::to_string(&response) {
            Ok(text) => text,
            Err(e) => {
                serde_json::json!({ "error": format!("cannot write the reply: {e}") }).to_string()
            }
        };
        text.push('\n');
        if let Err(e) = write.write_all(text.as_bytes()).await {
            tracing::warn!(run = %served.socket.run, "cannot answer on the decider socket: {e}");
            return;
        }
    }
}

/// What came on one line.
#[derive(Debug, PartialEq, Eq)]
enum Line {
    /// A line of at most [`MAX_LINE`] bytes, without its newline.
    Text(String),
    /// A line longer than [`MAX_LINE`]; it was read to its end and dropped.
    TooLong,
}

/// Reads the next line; `None` at the end of the stream.
async fn read_line(read: &mut (impl AsyncBufRead + Unpin)) -> std::io::Result<Option<Line>> {
    let mut buf = Vec::new();
    let limit = u64::try_from(MAX_LINE).unwrap_or(u64::MAX) + 1;
    let n = (&mut *read).take(limit).read_until(b'\n', &mut buf).await?;
    if n == 0 {
        return Ok(None);
    }
    if buf.last() == Some(&b'\n') {
        buf.pop();
        return Ok(Some(Line::Text(String::from_utf8_lossy(&buf).into_owned())));
    }
    if buf.len() <= MAX_LINE {
        // The stream ended without a newline: the last line.
        return Ok(Some(Line::Text(String::from_utf8_lossy(&buf).into_owned())));
    }
    // Skip the rest of the long line.
    let mut rest = Vec::new();
    loop {
        rest.clear();
        let n = (&mut *read)
            .take(limit)
            .read_until(b'\n', &mut rest)
            .await?;
        if n == 0 || rest.last() == Some(&b'\n') {
            return Ok(Some(Line::TooLong));
        }
    }
}

impl Served {
    /// Decides and records one line's call; every failure is an error reply.
    async fn handle(&self, line: &Line) -> Response {
        let seq = self.seq.fetch_add(1, Ordering::SeqCst);
        let at = OffsetDateTime::now_utc();
        let ask = match line {
            Line::Text(text) => serde_json::from_str::<Request>(text)
                .map(|request| request.ask)
                .map_err(|e| (unreadable(text), format!("cannot read the call: {e}"))),
            Line::TooLong => Err((
                unreadable(""),
                format!("the call is longer than {MAX_LINE} bytes"),
            )),
        };
        let (ask, head, outcome) = match ask {
            Ok(ask) => {
                let head = self.head().await;
                let outcome = match &head {
                    Ok(_) => self.decide(&ask).await,
                    Err(e) => Err(e.clone()),
                };
                (ask, head.unwrap_or_default(), outcome)
            }
            Err((ask, error)) => (ask, self.head().await.unwrap_or_default(), Err(error)),
        };
        let call = DeciderCall {
            seq,
            ask,
            reply: outcome.as_ref().ok().cloned(),
            error: outcome.as_ref().err().cloned(),
            head,
            at,
        };
        if let Err(e) = self.socket.store.call(self.socket.run, &call).await {
            tracing::warn!(run = %self.socket.run, seq, "cannot record a decider call: {e}");
            return Response::Error(format!("cannot record the call: {e}"));
        }
        match outcome {
            Ok(reply) => Response::Reply(reply),
            Err(error) => Response::Error(error),
        }
    }

    /// The decider's reply by the call's kind, or why there is none.
    async fn decide(&self, ask: &AskDecider) -> Result<DeciderReply, String> {
        if self.cancel.is_cancelled() {
            return Err("the run has ended: the call was not served".to_owned());
        }
        let RunSocket { decider, ctx, .. } = &self.socket;
        let reply = match ask.kind {
            AskKind::Question => decider.answer(ask, ctx).await,
            AskKind::Approval => decider.approve(ask, ctx).await,
        };
        reply.map_err(|e| e.to_string())
    }

    /// The clone's `HEAD` now, by the git CLI (T5).
    async fn head(&self) -> Result<String, String> {
        let work = self
            .socket
            .ctx
            .work
            .as_deref()
            .ok_or_else(|| "the run has no clone to read HEAD from".to_owned())?;
        head_of(work).await
    }
}

/// `git rev-parse HEAD` in `work`.
async fn head_of(work: &Path) -> Result<String, String> {
    let args = [OsStr::new("rev-parse"), OsStr::new("HEAD")];
    loom_run::git::run(Some(work), &args)
        .await
        .map_err(|e| format!("cannot read the clone's HEAD: {e}"))
}

/// The record of a line that holds no readable call: a question whose context keeps the start of
/// the line, so the record shows what came.
fn unreadable(line: &str) -> AskDecider {
    AskDecider {
        kind: AskKind::Question,
        question: "(an unreadable call)".to_owned(),
        context: line.chars().take(KEPT_OF_UNREADABLE).collect(),
        options: Vec::new(),
        recommendation: None,
        reason: None,
        document: None,
    }
}

#[cfg(test)]
mod tests {
    use loom_core::kit::{DecidedBy, Outcome};

    use super::*;

    #[test]
    fn the_wire_shapes_are_the_documented_ones() {
        let reply = DeciderReply {
            outcome: Outcome::Answered,
            answer: "a".into(),
            reasons: vec![],
            decided_by: DecidedBy::StandIn,
        };
        let text = serde_json::to_value(Response::Reply(reply)).expect("serialize");
        assert_eq!(text["reply"]["answer"], "a");
        let text = serde_json::to_value(Response::Error("no".into())).expect("serialize");
        assert_eq!(text, serde_json::json!({"error": "no"}));
        let request: Request = serde_json::from_str(
            r#"{"ask":{"kind":"question","question":"q","context":"c","options":[]}}"#,
        )
        .expect("a request");
        assert_eq!(request.ask.kind, AskKind::Question);
    }

    #[tokio::test]
    async fn lines_are_read_one_by_one_and_a_long_one_is_skipped() {
        let long = "x".repeat(MAX_LINE + 10);
        let input = format!("a\n{long}\nb");
        let mut read = BufReader::new(input.as_bytes());
        let mut lines = Vec::new();
        while let Some(line) = read_line(&mut read).await.expect("read") {
            lines.push(line);
        }
        assert_eq!(
            lines,
            vec![
                Line::Text("a".into()),
                Line::TooLong,
                Line::Text("b".into())
            ]
        );
    }

    #[test]
    fn an_unreadable_line_keeps_its_start() {
        let ask = unreadable(&"y".repeat(KEPT_OF_UNREADABLE * 2));
        assert_eq!(ask.context.len(), KEPT_OF_UNREADABLE);
    }
}
