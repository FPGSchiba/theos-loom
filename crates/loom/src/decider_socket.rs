//! `ask_decider` over a run's Unix socket (spec R-a): Loom's end of it.
//!
//! Each run gets its own socket, so Loom knows the run from the socket and never from the
//! worker's word. The wire is JSON lines: a request `{"ask": AskDecider, "document": "<text>",
//! "builder_check": "<text>"}` (the last two are the shim's, for approvals), a reply
//! `{"reply": DeciderReply}` or `{"error": "<text>"}`, one reply per request, several requests per
//! connection. [`serve_run`] decides each call with the [`Decider`] by its kind and records it in
//! the run's `decider_calls`. An approval is bound to the document's content (decision 0058, spec
//! 10.5): the server hashes the document's bytes itself (sha-256; a hash on the line is ignored),
//! stores hash and bytes, and gives the bytes to [`Decider::approve`]. It never reads the worker's
//! clone. A line it can't read, a decider error, a call after the run was cancelled and a call it
//! can't record each get an error reply, and the server keeps serving (plan, Review Focus 4).

use std::sync::Arc;
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::Duration;

use loom_core::decider::{ApprovalCall, Decider, DeciderContext};
use loom_core::kit::{AskDecider, AskKind, DeciderReply};
use loom_core::run::RunId;
use loom_store::runs::{DeciderCall, RunStore};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

use crate::digest::sha256_hex;

/// What a line may hold besides the document: the ask, the builder-check answer, the framing.
const LINE_SLACK: usize = MAX_ASK_BYTES + 6 * MAX_BUILDER_CHECK_BYTES;

/// The longest request line read for documents of at most `max_document_bytes`; a longer one gets
/// an error reply and is skipped. JSON escapes a byte to at most six (``), so a document at
/// the cap always fits: an honest large document gets the clear "bigger than" error, never
/// "unreadable".
#[must_use]
pub fn max_line(max_document_bytes: u64) -> usize {
    usize::try_from(max_document_bytes)
        .unwrap_or(usize::MAX / 8)
        .saturating_mul(6)
        .saturating_add(LINE_SLACK)
}

/// The most connections of one run served at once; further ones wait to be accepted. The shim opens
/// one per call.
pub const MAX_CONNECTIONS: usize = 16;
/// The most calls one run may make. A refiner asks a few dozen questions at most; past this a worker
/// is stuck or floods Loom, and every call would be a decider's work and a stored row.
pub const MAX_CALLS: i32 = 200;
/// The most bytes the texts of a call (the question, its context, the options) may take together, as
/// JSON. The document of an approval has its own cap.
pub const MAX_ASK_BYTES: usize = 64 * 1024;
/// The most bytes kept of a builder-check answer: it is a claim shown to the decider, never proof.
pub const MAX_BUILDER_CHECK_BYTES: usize = 64 * 1024;
/// How long the server waits after it could not accept a connection (no file descriptor left).
const ACCEPT_PAUSE: Duration = Duration::from_millis(200);

/// How much of an unreadable line is kept in its record.
const KEPT_OF_UNREADABLE: usize = 4096;

/// One request on the socket.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    /// The worker's call.
    pub ask: AskDecider,
    /// The text of the document of an approval, read by the shim from its clone. Loom hashes it;
    /// a worker can claim nothing about it (spec 10.5). A line may carry other fields (such as a
    /// hash): they are ignored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document: Option<String>,
    /// The latest builder-check answer from the dispatch log: the worker's claim.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub builder_check: Option<String>,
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
    /// What the decider is told.
    pub ctx: DeciderContext,
    /// Where the calls are recorded.
    pub store: RunStore,
    /// The run the socket belongs to.
    pub run: RunId,
    /// The most bytes of a document an approval may carry (`[capture] max_document_bytes`).
    pub max_document_bytes: u64,
}

/// A served run: the run itself, the next call's number and the run's cancellation.
struct Served {
    socket: RunSocket,
    seq: AtomicI32,
    cancel: CancellationToken,
    /// Set by the first call past [`MAX_CALLS`].
    used_up: CancellationToken,
    /// The longest line read ([`max_line`] of the socket's cap).
    max_line: usize,
}

/// Serves the calls of one run on `listener` until `cancel` fires.
///
/// Each connection is served on its own task, [`MAX_CONNECTIONS`] at once. A run gets [`MAX_CALLS`]
/// calls; a later one gets an error reply, is not recorded and ends its connection, and the first
/// one closes the socket: no connection is accepted any more. Once `cancel` fires no new connection
/// is accepted either, and a call that still comes on an open connection gets an error reply and is
/// recorded; such a connection is served until its peer closes it.
pub async fn serve_run(listener: UnixListener, socket: RunSocket, cancel: CancellationToken) {
    let served = Arc::new(Served {
        max_line: max_line(socket.max_document_bytes),
        socket,
        seq: AtomicI32::new(1),
        cancel: cancel.clone(),
        used_up: CancellationToken::new(),
    });
    let places = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    let connections = async {
        // The semaphore is never closed.
        while let Ok(place) = Arc::clone(&places).acquire_owned().await {
            match listener.accept().await {
                Ok((stream, _)) => {
                    let served = Arc::clone(&served);
                    tokio::spawn(async move {
                        serve_connection(served, stream).await;
                        drop(place);
                    });
                }
                Err(e) => {
                    tracing::warn!(run = %served.socket.run, "cannot accept on the decider socket: {e}");
                    tokio::time::sleep(ACCEPT_PAUSE).await;
                }
            }
        }
    };
    tokio::select! {
        () = cancel.cancelled() => {}
        () = served.used_up.cancelled() => {}
        () = connections => {}
    }
}

/// Serves the requests of one connection, one reply line per request line.
async fn serve_connection(served: Arc<Served>, stream: UnixStream) {
    let (read, mut write) = stream.into_split();
    let mut read = BufReader::new(read);
    loop {
        let line = match read_line(&mut read, served.max_line).await {
            Ok(Some(line)) => line,
            Ok(None) => return,
            Err(e) => {
                tracing::warn!(run = %served.socket.run, "cannot read the decider socket: {e}");
                return;
            }
        };
        let seq = served.seq.fetch_add(1, Ordering::SeqCst);
        let over = !(1..=MAX_CALLS).contains(&seq);
        let response = if over {
            // Each call has a number of its own, so one of them says it.
            if seq == MAX_CALLS + 1 {
                tracing::warn!(run = %served.socket.run, "the run made more than {MAX_CALLS} decider calls; its socket is closed");
                served.used_up.cancel();
            }
            Response::Error(format!(
                "the run has used its {MAX_CALLS} calls: decide with what you have, or end the run"
            ))
        } else {
            served.handle(seq, &line).await
        };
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
        if over {
            return;
        }
    }
}

/// What came on one line.
#[derive(Debug, PartialEq, Eq)]
enum Line {
    /// A line of at most the limit, without its newline.
    Text(String),
    /// A line longer than the limit; it was read to its end and dropped.
    TooLong,
}

/// Reads the next line; `None` at the end of the stream.
async fn read_line(
    read: &mut (impl AsyncBufRead + Unpin),
    max_line: usize,
) -> std::io::Result<Option<Line>> {
    let mut buf = Vec::new();
    let limit = u64::try_from(max_line)
        .unwrap_or(u64::MAX)
        .saturating_add(1);
    let n = (&mut *read).take(limit).read_until(b'\n', &mut buf).await?;
    if n == 0 {
        return Ok(None);
    }
    if buf.last() == Some(&b'\n') {
        buf.pop();
        return Ok(Some(Line::Text(String::from_utf8_lossy(&buf).into_owned())));
    }
    if buf.len() <= max_line {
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
    async fn handle(&self, seq: i32, line: &Line) -> Response {
        let at = OffsetDateTime::now_utc();
        let request = match line {
            Line::Text(text) => serde_json::from_str::<Request>(text)
                .map_err(|e| format!("cannot read the call: {e}"))
                .and_then(bounded)
                .map_err(|why| (unreadable(text), why)),
            Line::TooLong => Err((
                unreadable(""),
                format!("the call is longer than {} bytes", self.max_line),
            )),
        };
        let mut call = DeciderCall {
            seq,
            ask: unreadable(""),
            reply: None,
            error: None,
            story: self.socket.ctx.item.key.clone(),
            document_sha256: None,
            document: None,
            builder_check: None,
            at,
            unanswered: false,
        };
        let outcome = match request {
            Ok(request) => {
                call.ask = request.ask.clone();
                call.builder_check = request.builder_check.clone();
                self.decide(&request, &mut call).await
            }
            Err((ask, error)) => {
                call.ask = ask;
                Err(error)
            }
        };
        call.reply = outcome.as_ref().ok().cloned();
        call.error = outcome.as_ref().err().cloned();
        if let Err(e) = self.socket.store.call(self.socket.run, &call).await {
            tracing::warn!(run = %self.socket.run, seq, "cannot record a decider call: {e}");
            return Response::Error(format!("cannot record the call: {e}"));
        }
        match outcome {
            Ok(reply) => Response::Reply(reply),
            Err(error) => Response::Error(error),
        }
    }

    /// The decider's reply by the call's kind, or why there is none. For an approval it first
    /// takes the document's bytes into `call`, with Loom's own hash of them.
    async fn decide(
        &self,
        request: &Request,
        call: &mut DeciderCall,
    ) -> Result<DeciderReply, String> {
        if self.cancel.is_cancelled() {
            return Err("the run has ended: the call was not served".to_owned());
        }
        let RunSocket { decider, ctx, .. } = &self.socket;
        let ask = &request.ask;
        let reply = match ask.kind {
            AskKind::Question => decider.answer(ask, ctx).await,
            AskKind::Approval => {
                let bytes = self.document_of(request)?;
                call.document_sha256 = Some(sha256_hex(&bytes));
                let approval = ApprovalCall {
                    document: &bytes,
                    builder_check: request.builder_check.as_deref(),
                };
                let reply = decider.approve(ask, ctx, &approval).await;
                call.document = Some(bytes);
                reply
            }
        };
        reply.map_err(|e| e.to_string())
    }

    /// The bytes of the document an approval carries; it is an error to carry none, or more than
    /// the cap.
    fn document_of(&self, request: &Request) -> Result<Vec<u8>, String> {
        let Some(text) = &request.document else {
            return Err("an approval call carries no document".to_owned());
        };
        let cap = self.socket.max_document_bytes;
        if u64::try_from(text.len()).unwrap_or(u64::MAX) > cap {
            return Err(format!(
                "the document is bigger than {cap} bytes, the cap on documents"
            ));
        }
        Ok(text.clone().into_bytes())
    }
}

/// `request` with its texts within their bounds: a call whose ask is too long is refused, as the
/// worker can say it shorter; the builder check is not the worker's text to shorten, so it is cut.
fn bounded(mut request: Request) -> Result<Request, String> {
    let asked = serde_json::to_vec(&request.ask).map_or(usize::MAX, |text| text.len());
    if asked > MAX_ASK_BYTES {
        return Err(format!(
            "the call's question, context and options take {asked} bytes, more than \
             {MAX_ASK_BYTES}: say it shorter"
        ));
    }
    if let Some(answer) = &mut request.builder_check {
        answer.truncate(answer.floor_char_boundary(MAX_BUILDER_CHECK_BYTES));
    }
    Ok(request)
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
            decided_by: DecidedBy::Decider,
        };
        let text = serde_json::to_value(Response::Reply(reply)).expect("serialize");
        assert_eq!(text["reply"]["answer"], "a");
        let text = serde_json::to_value(Response::Error("no".into())).expect("serialize");
        assert_eq!(text, serde_json::json!({"error": "no"}));
        let request: Request = serde_json::from_str(
            r#"{"ask":{"kind":"question","question":"q","context":"c","options":[]},"extra":1}"#,
        )
        .expect("a request");
        assert_eq!(request.ask.kind, AskKind::Question);
        assert_eq!(request.document, None);
    }

    #[tokio::test]
    async fn lines_are_read_one_by_one_and_a_long_one_is_skipped() {
        const MAX: usize = 1024;
        let long = "x".repeat(MAX + 10);
        let input = format!("a\n{long}\nb");
        let mut read = BufReader::new(input.as_bytes());
        let mut lines = Vec::new();
        while let Some(line) = read_line(&mut read, MAX).await.expect("read") {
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
    fn a_line_has_room_for_a_document_of_the_cap_escaped_to_the_worst() {
        let cap = 1024 * 1024;
        // `` per byte is the widest JSON escape of a byte.
        assert!(max_line(cap) >= 6 * 1024 * 1024 + LINE_SLACK);
        assert!(
            max_line(u64::MAX) > 0,
            "a huge cap saturates, it does not wrap"
        );
    }

    #[test]
    fn an_unreadable_line_keeps_its_start() {
        let ask = unreadable(&"y".repeat(KEPT_OF_UNREADABLE * 2));
        assert_eq!(ask.context.len(), KEPT_OF_UNREADABLE);
    }
}
