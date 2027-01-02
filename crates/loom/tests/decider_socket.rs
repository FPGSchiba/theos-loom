//! `ask_decider` over a run's socket: the server (`loom::decider_socket`) against a throwaway
//! PostgreSQL, and the shim `loom kit decider` driven by an `rmcp` client. Unix only (spec R-a).
#![cfg(unix)]
// Test code throughout.
#![cfg(test)]

mod support;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;

use loom::decider_socket::{
    MAX_ASK_BYTES, MAX_BUILDER_CHECK_BYTES, MAX_CALLS, MAX_CONNECTIONS, RunSocket, max_line,
    serve_run,
};
use loom::digest::sha256_hex;
use loom_core::decider::{
    ApprovalCall, BoxFuture, Decider, DeciderContext, DeciderError, IntakeVerdict, SlicingPr,
    SlicingVerdict,
};
use loom_core::kit::{
    AskDecider, AskKind, BRIEF_FORMAT, Brief, DECIDER_TOOL, DecidedBy, DeciderReply, Outcome,
    PLAN_ROOT, Role,
};
use loom_core::run::RunId;
use loom_core::state::{ItemKind, ItemRef};
use loom_run::check::DEFAULT_MAX_DOCUMENT_BYTES;
use loom_run::decider_log::{self, LogEntry};
use loom_run::dispatch::Template;
use loom_run::dispatch::answers::{AnswerEntry, record};
use loom_store::runs::{NewRun, RunInputs, RunRepo, RunStore};
use loom_store::testing::TestDb;
use rmcp::ServiceExt;
use rmcp::model::CallToolRequestParams;
use serde_json::{Value, json};
use support::stand_in::{ANSWER, StandIn};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

type Res<T> = Result<T, Box<dyn std::error::Error>>;

fn story() -> ItemRef {
    ItemRef {
        project: "theos".into(),
        kind: ItemKind::Story,
        key: "ED-1".into(),
        component: "core".into(),
        epic: None,
    }
}

fn brief(run: RunId) -> Brief {
    Brief {
        format: BRIEF_FORMAT,
        role: Role::Refiner,
        run_id: run,
        story_runs: vec![run],
        plan_root: PLAN_ROOT.into(),
        story: None,
        design_path: Some("docs/design.md".into()),
        plan_path: Some("docs/plan.md".into()),
        output_dir: None,
        epic: None,
        decider_tool: DECIDER_TOOL.into(),
    }
}

fn new_run(id: RunId) -> NewRun {
    NewRun {
        id,
        item: story(),
        role: Role::Refiner,
        attempt: 1,
        kit_ref: "v1".into(),
        kit_version: "1".into(),
        branch: "story/ED-1".into(),
        base_commit: "base".into(),
        inputs: RunInputs {
            prompt: String::new(),
            brief: brief(id),
            repo: RunRepo {
                url: "https://example.test/o/r".into(),
                slug: "o/r".into(),
                default_branch: "main".into(),
            },
            mounts: vec![],
            plan_files: Vec::new(),
        },
    }
}

fn question() -> AskDecider {
    AskDecider {
        kind: AskKind::Question,
        question: "Which cache?".into(),
        context: "Two fit.".into(),
        options: vec![],
        recommendation: None,
        reason: None,
        document: None,
    }
}

fn plan_approval() -> AskDecider {
    AskDecider {
        kind: AskKind::Approval,
        document: Some("docs/plan.md".into()),
        ..question()
    }
}

fn git(dir: &Path, args: &[&str]) -> Res<String> {
    let out = Command::new("git").current_dir(dir).args(args).output()?;
    assert!(out.status.success(), "git {args:?}: {out:?}");
    Ok(String::from_utf8(out.stdout)?.trim().to_owned())
}

/// A clone with one commit.
fn clone() -> Res<tempfile::TempDir> {
    let dir = tempfile::tempdir()?;
    git(dir.path(), &["init", "-q"])?;
    git(
        dir.path(),
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.com",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "init",
        ],
    )?;
    Ok(dir)
}

/// A decider that always fails.
struct Failing;

fn failed<'a, T: Send + 'a>() -> BoxFuture<'a, Result<T, DeciderError>> {
    Box::pin(async { Err(DeciderError::Failed("out of ideas".into())) })
}

impl Decider for Failing {
    fn available(&self) -> BoxFuture<'_, Result<(), DeciderError>> {
        Box::pin(async { Ok(()) })
    }

    fn answer<'a>(
        &'a self,
        _: &'a AskDecider,
        _: &'a DeciderContext,
    ) -> BoxFuture<'a, Result<DeciderReply, DeciderError>> {
        failed()
    }
    fn approve<'a>(
        &'a self,
        _: &'a AskDecider,
        _: &'a DeciderContext,
        _: &'a ApprovalCall<'a>,
    ) -> BoxFuture<'a, Result<DeciderReply, DeciderError>> {
        failed()
    }
    fn review_slicing<'a>(
        &'a self,
        _: &'a SlicingPr,
        _: &'a DeciderContext,
    ) -> BoxFuture<'a, Result<SlicingVerdict, DeciderError>> {
        failed()
    }
    fn intake_epic<'a>(
        &'a self,
        _: &'a ItemRef,
        _: &'a DeciderContext,
    ) -> BoxFuture<'a, Result<IntakeVerdict, DeciderError>> {
        failed()
    }
    fn intake_story<'a>(
        &'a self,
        _: &'a ItemRef,
        _: &'a DeciderContext,
    ) -> BoxFuture<'a, Result<IntakeVerdict, DeciderError>> {
        failed()
    }
}

/// What a [`Recording`] decider was handed on an approval: the document and the builder check.
type Seen = (Vec<u8>, Option<String>);

/// A decider that approves everything and keeps what it was handed.
#[derive(Default)]
struct Recording {
    seen: std::sync::Mutex<Vec<Seen>>,
}

impl Decider for Recording {
    fn available(&self) -> BoxFuture<'_, Result<(), DeciderError>> {
        Box::pin(async { Ok(()) })
    }

    fn answer<'a>(
        &'a self,
        _: &'a AskDecider,
        _: &'a DeciderContext,
    ) -> BoxFuture<'a, Result<DeciderReply, DeciderError>> {
        failed()
    }
    fn approve<'a>(
        &'a self,
        _: &'a AskDecider,
        _: &'a DeciderContext,
        call: &'a ApprovalCall<'a>,
    ) -> BoxFuture<'a, Result<DeciderReply, DeciderError>> {
        if let Ok(mut seen) = self.seen.lock() {
            seen.push((
                call.document.to_vec(),
                call.builder_check.map(str::to_owned),
            ));
        }
        Box::pin(async {
            Ok(DeciderReply {
                outcome: Outcome::Approved,
                answer: "Approved.".into(),
                reasons: vec![],
                decided_by: DecidedBy::StandIn,
            })
        })
    }
    fn review_slicing<'a>(
        &'a self,
        _: &'a SlicingPr,
        _: &'a DeciderContext,
    ) -> BoxFuture<'a, Result<SlicingVerdict, DeciderError>> {
        failed()
    }
    fn intake_epic<'a>(
        &'a self,
        _: &'a ItemRef,
        _: &'a DeciderContext,
    ) -> BoxFuture<'a, Result<IntakeVerdict, DeciderError>> {
        failed()
    }
    fn intake_story<'a>(
        &'a self,
        _: &'a ItemRef,
        _: &'a DeciderContext,
    ) -> BoxFuture<'a, Result<IntakeVerdict, DeciderError>> {
        failed()
    }
}

impl Recording {
    fn seen(&self) -> Vec<Seen> {
        self.seen.lock().map(|s| s.clone()).unwrap_or_default()
    }
}

/// A served run: its socket, its store and the server task.
struct Served {
    db: TestDb,
    store: RunStore,
    run: RunId,
    socket: PathBuf,
    cancel: CancellationToken,
    server: JoinHandle<()>,
    _dir: tempfile::TempDir,
}

/// Serves a run with `decider`; the run is in the store only when `started`.
async fn serve(decider: Arc<dyn Decider>, started: bool) -> Res<Served> {
    let db = TestDb::create().await?;
    let store = RunStore::new(db.pool().clone());
    let run = RunId::new();
    if started {
        store.start(&new_run(run)).await?;
    }
    let dir = tempfile::tempdir()?;
    let socket = dir.path().join("decider.sock");
    let listener = UnixListener::bind(&socket)?;
    let ctx = DeciderContext {
        project: "theos".into(),
        item: story(),
        run: Some(run),
        brief: Some(brief(run)),
    };
    let cancel = CancellationToken::new();
    let run_socket = RunSocket {
        decider,
        ctx,
        store: store.clone(),
        run,
        max_document_bytes: DEFAULT_MAX_DOCUMENT_BYTES,
    };
    let server = tokio::spawn(serve_run(listener, run_socket, cancel.clone()));
    Ok(Served {
        db,
        store,
        run,
        socket,
        cancel,
        server,
        _dir: dir,
    })
}

/// One connection that sends lines and reads the reply lines.
struct Client {
    lines: tokio::io::Lines<BufReader<tokio::net::unix::OwnedReadHalf>>,
    write: tokio::net::unix::OwnedWriteHalf,
}

impl Client {
    async fn connect(socket: &Path) -> Res<Self> {
        let (read, write) = UnixStream::connect(socket).await?.into_split();
        Ok(Self {
            lines: BufReader::new(read).lines(),
            write,
        })
    }

    async fn send(&mut self, line: &str) -> Res<Value> {
        self.write.write_all(format!("{line}\n").as_bytes()).await?;
        let reply = self.lines.next_line().await?.ok_or("no reply")?;
        Ok(serde_json::from_str(&reply)?)
    }

    async fn ask(&mut self, ask: &AskDecider) -> Res<Value> {
        self.send(&json!({ "ask": ask }).to_string()).await
    }

    /// An approval line as the shim writes it, plus a hash field the server must ignore.
    async fn approve(&mut self, ask: &AskDecider, document: &str) -> Res<Value> {
        self.send(
            &json!({
                "ask": ask,
                "document": document,
                "builder_check": "Nothing important left.",
                "document_sha256": "00",
            })
            .to_string(),
        )
        .await
    }
}

fn reply_of(value: &Value) -> Res<DeciderReply> {
    Ok(serde_json::from_value(
        value.get("reply").ok_or("no reply")?.clone(),
    )?)
}

fn error_of(value: &Value) -> Res<String> {
    Ok(value
        .get("error")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("no error in {value}"))?
        .to_owned())
}

// AC: TU-05.3
#[tokio::test]
async fn a_question_and_an_approval_are_decided_by_kind_and_recorded() -> Res<()> {
    let served = serve(Arc::new(StandIn::default()), true).await?;
    let mut client = Client::connect(&served.socket).await?;

    let answered = reply_of(&client.ask(&question()).await?)?;
    // A plan before its design is returned: only `approve` knows documents.
    let returned = reply_of(&client.approve(&plan_approval(), "# the plan\n").await?)?;

    assert_eq!(answered.outcome, Outcome::Answered);
    assert_eq!(answered.answer, ANSWER);
    assert_eq!(answered.decided_by, DecidedBy::StandIn);
    assert_eq!(returned.outcome, Outcome::Returned);
    let calls = served.store.calls(served.run).await?;
    assert_eq!(calls.len(), 2);
    assert_eq!((calls[0].seq, calls[1].seq), (1, 2));
    assert_eq!(calls[0].ask, question());
    assert_eq!(calls[0].reply.as_ref(), Some(&answered));
    assert_eq!(calls[1].ask, plan_approval());
    assert_eq!(calls[1].reply.as_ref(), Some(&returned));
    for call in &calls {
        assert_eq!(call.error, None);
        assert_eq!(call.story, "ED-1");
    }
    assert_eq!(calls[0].document_sha256, None);
    assert_eq!(calls[0].document, None);
    served.cancel.cancel();
    served.server.await?;
    served.db.drop_db().await?;
    Ok(())
}

#[tokio::test]
async fn bad_json_gets_an_error_is_recorded_and_the_connection_keeps_serving() -> Res<()> {
    let served = serve(Arc::new(StandIn::default()), true).await?;
    let mut client = Client::connect(&served.socket).await?;

    let bad = client.send("{not json").await?;
    let wrong_shape = client.send(r#"{"ask":{"kind":"question"}}"#).await?;
    let good = client.ask(&question()).await?;

    error_of(&bad)?;
    error_of(&wrong_shape)?;
    assert_eq!(reply_of(&good)?.answer, ANSWER);
    let calls = served.store.calls(served.run).await?;
    assert_eq!(calls.len(), 3);
    assert!(calls[0].error.is_some() && calls[0].reply.is_none());
    assert!(calls[0].ask.context.contains("{not json"), "{:?}", calls[0]);
    assert!(calls[1].error.is_some() && calls[1].reply.is_none());
    assert!(calls[2].reply.is_some());
    served.cancel.cancel();
    served.server.await?;
    served.db.drop_db().await?;
    Ok(())
}

#[tokio::test]
async fn a_decider_error_is_an_error_reply_recorded_and_the_server_keeps_serving() -> Res<()> {
    let served = serve(Arc::new(Failing), true).await?;

    let first = Client::connect(&served.socket)
        .await?
        .ask(&question())
        .await?;
    let second = Client::connect(&served.socket)
        .await?
        .ask(&question())
        .await?;

    assert!(error_of(&first)?.contains("out of ideas"), "{first}");
    assert!(error_of(&second)?.contains("out of ideas"), "{second}");
    let calls = served.store.calls(served.run).await?;
    assert_eq!(calls.len(), 2);
    for call in &calls {
        assert!(call.reply.is_none());
        assert!(
            call.error
                .as_deref()
                .is_some_and(|e| e.contains("out of ideas"))
        );
    }
    served.cancel.cancel();
    served.server.await?;
    served.db.drop_db().await?;
    Ok(())
}

#[tokio::test]
async fn a_call_after_cancel_gets_an_error_and_is_recorded() -> Res<()> {
    let served = serve(Arc::new(StandIn::default()), true).await?;
    let mut client = Client::connect(&served.socket).await?;
    assert!(client.ask(&question()).await?.get("reply").is_some());

    served.cancel.cancel();
    served.server.await?;
    let late = client.ask(&question()).await?;

    assert!(error_of(&late)?.contains("ended"), "{late}");
    assert!(
        UnixStream::connect(&served.socket).await.is_err(),
        "a new connection was accepted after cancel"
    );
    let calls = served.store.calls(served.run).await?;
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[1].seq, 2);
    assert!(calls[1].reply.is_none() && calls[1].error.is_some());
    served.db.drop_db().await?;
    Ok(())
}

#[tokio::test]
async fn a_call_that_cannot_be_recorded_gets_an_error_and_the_server_keeps_serving() -> Res<()> {
    // The run is not in the store, so recording its calls fails.
    let served = serve(Arc::new(StandIn::default()), false).await?;

    let first = Client::connect(&served.socket)
        .await?
        .ask(&question())
        .await?;
    let second = Client::connect(&served.socket)
        .await?
        .ask(&question())
        .await?;

    assert!(error_of(&first)?.contains("record"), "{first}");
    assert!(error_of(&second)?.contains("record"), "{second}");
    served.cancel.cancel();
    served.server.await?;
    served.db.drop_db().await?;
    Ok(())
}

// AC: TU-05.3
#[tokio::test]
async fn the_server_hashes_the_document_itself_stores_the_bytes_and_hands_them_on() -> Res<()> {
    let recording = Arc::new(Recording::default());
    let served = serve(recording.clone(), true).await?;
    let mut client = Client::connect(&served.socket).await?;
    let document = "# the plan\nline two\n";

    // The line carries a hash field (`00`); it is ignored.
    let reply = reply_of(&client.approve(&plan_approval(), document).await?)?;

    assert_eq!(reply.outcome, Outcome::Approved);
    let calls = served.store.calls(served.run).await?;
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0].document_sha256.as_deref(),
        Some(sha256_hex(document.as_bytes()).as_str())
    );
    assert_eq!(calls[0].document.as_deref(), Some(document.as_bytes()));
    assert_eq!(
        calls[0].builder_check.as_deref(),
        Some("Nothing important left.")
    );
    assert_eq!(calls[0].story, "ED-1");
    assert_eq!(
        recording.seen(),
        vec![(
            document.as_bytes().to_vec(),
            Some("Nothing important left.".to_owned())
        )]
    );
    served.cancel.cancel();
    served.server.await?;
    served.db.drop_db().await?;
    Ok(())
}

#[tokio::test]
async fn an_approval_without_a_document_or_over_the_cap_is_an_error_and_is_recorded() -> Res<()> {
    let recording = Arc::new(Recording::default());
    let served = serve(recording.clone(), true).await?;
    let mut client = Client::connect(&served.socket).await?;
    // A control character escapes to six bytes: the line is the widest it can be, and the error
    // is still the clear one about the document, not about an unreadable line.
    let big = "\u{1}".repeat(usize::try_from(DEFAULT_MAX_DOCUMENT_BYTES)? + 1);

    let none = client.ask(&plan_approval()).await?;
    let over = client.approve(&plan_approval(), &big).await?;

    assert!(error_of(&none)?.contains("no document"), "{none}");
    assert!(error_of(&over)?.contains("bigger than"), "{over}");
    assert_eq!(recording.seen(), vec![]);
    let calls = served.store.calls(served.run).await?;
    assert_eq!(calls.len(), 2);
    assert!(calls.iter().all(|c| c.error.is_some() && c.reply.is_none()));
    assert!(calls.iter().all(|c| c.document.is_none()));
    served.cancel.cancel();
    served.server.await?;
    served.db.drop_db().await?;
    Ok(())
}

/// The shim `loom kit decider` as a child process, its stdio the client's transport.
fn shim(socket: &Path, log: &Path, max_document_bytes: u64) -> Res<tokio::process::Child> {
    Ok(tokio::process::Command::new(env!("CARGO_BIN_EXE_loom"))
        .args(["kit", "decider", "--socket"])
        .arg(socket)
        .arg("--log")
        .arg(log)
        .arg("--max-document-bytes")
        .arg(max_document_bytes.to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()?)
}

/// P04's input schema of `ask_decider`.
fn ask_schema() -> Res<Value> {
    let (_, schema) = loom_core::kit::schemas()
        .into_iter()
        .find(|(name, _)| *name == "ask-decider")
        .ok_or("no ask-decider schema")?;
    Ok(schema.to_value())
}

async fn call_shim(
    socket: &Path,
    log: &Path,
    ask: &AskDecider,
) -> Res<(Vec<rmcp::model::Tool>, rmcp::model::CallToolResult)> {
    call_shim_capped(socket, log, ask, DEFAULT_MAX_DOCUMENT_BYTES).await
}

async fn call_shim_capped(
    socket: &Path,
    log: &Path,
    ask: &AskDecider,
    max_document_bytes: u64,
) -> Res<(Vec<rmcp::model::Tool>, rmcp::model::CallToolResult)> {
    let mut child = shim(socket, log, max_document_bytes)?;
    let stdout = child.stdout.take().ok_or("no stdout")?;
    let stdin = child.stdin.take().ok_or("no stdin")?;
    let client = ().serve((stdout, stdin)).await?;
    let tools = client.list_all_tools().await?;
    let Value::Object(arguments) = serde_json::to_value(ask)? else {
        return Err("an ask is an object".into());
    };
    let result = client
        .call_tool(CallToolRequestParams::new("ask_decider").with_arguments(arguments))
        .await?;
    client.cancel().await?;
    // The shim ends by itself once the client closes the session (and so writes its coverage
    // profile in full, which a kill would cut short).
    let status = tokio::time::timeout(std::time::Duration::from_secs(10), child.wait()).await??;
    assert!(status.success(), "the shim ended with {status}");
    Ok((tools, result))
}

// AC: TU-05.3
#[tokio::test]
async fn the_shim_lists_ask_decider_forwards_a_call_and_logs_it() -> Res<()> {
    let served = serve(Arc::new(StandIn::default()), true).await?;
    let work = clone()?;
    let log = work.path().join(".git/loom/ask-decider.jsonl");

    let (tools, result) = call_shim(&served.socket, &log, &question()).await?;

    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0].name, "ask_decider");
    assert_eq!(
        Value::Object((*tools[0].input_schema).clone()),
        ask_schema()?
    );
    assert_ne!(result.is_error, Some(true), "{result:?}");
    let reply: DeciderReply =
        serde_json::from_value(result.structured_content.ok_or("no structured content")?)?;
    assert_eq!(reply.outcome, Outcome::Answered);
    assert_eq!(reply.answer, ANSWER);
    let logged = decider_log::read(work.path())?;
    assert_eq!(logged, vec![LogEntry::replied(question(), reply.clone())]);
    let calls = served.store.calls(served.run).await?;
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].reply.as_ref(), Some(&reply));
    served.cancel.cancel();
    served.server.await?;
    served.db.drop_db().await?;
    Ok(())
}

#[tokio::test]
async fn the_shim_returns_and_logs_an_error_when_the_socket_is_gone() -> Res<()> {
    let work = clone()?;
    let log = work.path().join(".git/loom/ask-decider.jsonl");
    let gone = work.path().join("no.sock");

    let (_, result) = call_shim(&gone, &log, &question()).await?;

    assert_eq!(result.is_error, Some(true), "{result:?}");
    let entries = decider_log::read(work.path())?;
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].ask, question());
    assert!(entries[0].reply.is_none());
    assert!(entries[0].error.is_some());
    Ok(())
}

// AC: TU-05.3
#[tokio::test]
async fn the_shim_sends_the_documents_bytes_and_the_latest_builder_check() -> Res<()> {
    let recording = Arc::new(Recording::default());
    let served = serve(recording.clone(), true).await?;
    let work = clone()?;
    let document = "# the plan\n\nSteps.\n";
    std::fs::create_dir_all(work.path().join("docs"))?;
    std::fs::write(work.path().join("docs/plan.md"), document)?;
    for answer in ["First check.", "Nothing important left."] {
        let entry = AnswerEntry::now(Role::Refiner, Template::BuilderCheck, answer.into())?;
        record(work.path(), &entry)?;
    }
    let log = work.path().join(".git/loom/ask-decider.jsonl");

    let (_, result) = call_shim(&served.socket, &log, &plan_approval()).await?;

    assert_ne!(result.is_error, Some(true), "{result:?}");
    assert_eq!(
        recording.seen(),
        vec![(
            document.as_bytes().to_vec(),
            Some("Nothing important left.".to_owned())
        )]
    );
    let calls = served.store.calls(served.run).await?;
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0].document_sha256.as_deref(),
        Some(sha256_hex(document.as_bytes()).as_str())
    );
    let logged = decider_log::read(work.path())?;
    assert_eq!(
        logged[0].document_sha256.as_deref(),
        calls[0].document_sha256.as_deref()
    );
    served.cancel.cancel();
    served.server.await?;
    served.db.drop_db().await?;
    Ok(())
}

// AC: TU-05.3
#[tokio::test]
async fn a_missing_or_oversized_document_gets_an_error_reply_and_is_logged() -> Res<()> {
    let recording = Arc::new(Recording::default());
    let served = serve(recording.clone(), true).await?;
    let work = clone()?;
    std::fs::create_dir_all(work.path().join("docs"))?;
    let log = work.path().join(".git/loom/ask-decider.jsonl");

    let (_, missing) = call_shim(&served.socket, &log, &plan_approval()).await?;
    std::fs::write(work.path().join("docs/plan.md"), "twelve bytes")?;
    let (_, over) = call_shim_capped(&served.socket, &log, &plan_approval(), 8).await?;

    assert_eq!(missing.is_error, Some(true), "{missing:?}");
    assert_eq!(over.is_error, Some(true), "{over:?}");
    let logged = decider_log::read(work.path())?;
    assert_eq!(logged.len(), 2);
    assert!(
        logged[0]
            .error
            .as_deref()
            .is_some_and(|e| e.contains("does not exist")),
        "{:?}",
        logged[0]
    );
    assert!(
        logged[1]
            .error
            .as_deref()
            .is_some_and(|e| e.contains("bigger than 8 bytes")),
        "{:?}",
        logged[1]
    );
    // Neither reached the server.
    assert_eq!(recording.seen(), vec![]);
    assert_eq!(served.store.calls(served.run).await?.len(), 0);
    served.cancel.cancel();
    served.server.await?;
    served.db.drop_db().await?;
    Ok(())
}

#[tokio::test]
async fn an_approval_from_a_log_outside_a_clone_is_an_error() -> Res<()> {
    let dir = tempfile::tempdir()?;
    let log = dir.path().join("loom").join("ask-decider.jsonl");
    let gone = dir.path().join("no.sock");

    let (_, result) = call_shim(&gone, &log, &plan_approval()).await?;

    assert_eq!(result.is_error, Some(true), "{result:?}");
    let text = std::fs::read_to_string(&log)?;
    let entry: LogEntry = serde_json::from_str(text.trim())?;
    assert!(
        entry
            .error
            .as_deref()
            .is_some_and(|e| e.contains("not inside a clone")),
        "{entry:?}"
    );
    Ok(())
}

#[tokio::test]
async fn a_line_that_is_too_long_gets_an_error_is_recorded_and_the_next_is_served() -> Res<()> {
    let served = serve(Arc::new(StandIn::default()), true).await?;
    let mut client = Client::connect(&served.socket).await?;

    let long = client
        .send(&"x".repeat(max_line(DEFAULT_MAX_DOCUMENT_BYTES) + 1))
        .await?;
    let good = client.ask(&question()).await?;

    assert!(error_of(&long)?.contains("longer than"), "{long}");
    assert_eq!(reply_of(&good)?.answer, ANSWER);
    let calls = served.store.calls(served.run).await?;
    assert_eq!(calls.len(), 2);
    assert!(calls[0].reply.is_none() && calls[0].error.is_some());
    served.cancel.cancel();
    served.server.await?;
    served.db.drop_db().await?;
    Ok(())
}

/// A socket whose server answers each connection with `answer` (nothing when empty) and closes.
fn answering(dir: &Path, answer: &'static str) -> Res<PathBuf> {
    let socket = dir.join("odd.sock");
    let listener = UnixListener::bind(&socket)?;
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let (read, mut write) = stream.into_split();
            let mut line = String::new();
            let _ = BufReader::new(read).read_line(&mut line).await;
            let _ = write.write_all(answer.as_bytes()).await;
        }
    });
    Ok(socket)
}

#[tokio::test]
async fn the_shim_returns_an_error_for_no_reply_and_for_a_reply_it_cannot_read() -> Res<()> {
    let work = clone()?;
    let log = work.path().join(".git/loom/ask-decider.jsonl");
    let dir = tempfile::tempdir()?;
    let silent_dir = tempfile::tempdir()?;
    let garbled = answering(dir.path(), "nonsense\n")?;
    let silent = answering(silent_dir.path(), "")?;

    let (_, unreadable) = call_shim(&garbled, &log, &question()).await?;
    let (_, closed) = call_shim(&silent, &log, &question()).await?;

    assert_eq!(unreadable.is_error, Some(true), "{unreadable:?}");
    assert_eq!(closed.is_error, Some(true), "{closed:?}");
    let errors: Vec<String> = decider_log::read(work.path())?
        .into_iter()
        .filter_map(|entry| entry.error)
        .collect();
    assert_eq!(errors.len(), 2, "{errors:?}");
    assert!(
        errors[0].contains("cannot read the decider's reply"),
        "{errors:?}"
    );
    assert!(errors[1].contains("without a reply"), "{errors:?}");
    Ok(())
}

// AC: TU-05.3
#[tokio::test]
async fn a_document_the_shim_cannot_send_is_an_error_reply_each_with_its_reason() -> Res<()> {
    let served = serve(Arc::new(Recording::default()), true).await?;
    let work = clone()?;
    std::fs::create_dir_all(work.path().join("docs/folder.md"))?;
    std::fs::write(work.path().join("docs/binary.md"), [0xff, 0xfe, 0x00])?;
    // A dispatch log that cannot be read: its answer is only a claim, so the call goes on.
    std::fs::create_dir_all(work.path().join(".git/loom/dispatches.jsonl"))?;
    let log = work.path().join(".git/loom/ask-decider.jsonl");
    let ask_for = |document: Option<&str>| AskDecider {
        document: document.map(str::to_owned),
        ..plan_approval()
    };

    let mut reasons = Vec::new();
    for document in [
        None,
        Some("../outside.md"),
        Some("/etc/passwd"),
        Some("docs/folder.md"),
        Some("docs/binary.md"),
    ] {
        let (_, result) = call_shim(&served.socket, &log, &ask_for(document)).await?;
        assert_eq!(result.is_error, Some(true), "{document:?}: {result:?}");
    }
    for entry in decider_log::read(work.path())? {
        reasons.push(entry.error.unwrap_or_default());
    }

    assert_eq!(reasons.len(), 5, "{reasons:?}");
    for (reason, wanted) in reasons.iter().zip([
        "names no document",
        "not a path inside the clone",
        "not a path inside the clone",
        "cannot read the document",
        "not UTF-8",
    ]) {
        assert!(reason.contains(wanted), "{reason} lacks {wanted}");
    }
    assert_eq!(served.store.calls(served.run).await?.len(), 0);
    served.cancel.cancel();
    served.server.await?;
    served.db.drop_db().await?;
    Ok(())
}

// AC: TU-05.3
#[tokio::test]
async fn a_document_of_exactly_the_cap_fits_the_line_even_when_every_byte_escapes() -> Res<()> {
    let recording = Arc::new(Recording::default());
    let served = serve(recording.clone(), true).await?;
    let mut client = Client::connect(&served.socket).await?;
    let document = "\u{1}".repeat(usize::try_from(DEFAULT_MAX_DOCUMENT_BYTES)?);

    let reply = reply_of(&client.approve(&plan_approval(), &document).await?)?;

    assert_eq!(reply.outcome, Outcome::Approved);
    assert_eq!(recording.seen().len(), 1);
    assert_eq!(
        served.store.calls(served.run).await?[0]
            .document_sha256
            .as_deref(),
        Some(sha256_hex(document.as_bytes()).as_str())
    );
    served.cancel.cancel();
    served.server.await?;
    served.db.drop_db().await?;
    Ok(())
}

// D3: a worker can't make the decider and the store work without end, nor grow the records.
#[tokio::test]
async fn a_call_with_too_long_texts_is_refused_and_a_long_builder_check_is_cut() -> Res<()> {
    let served = serve(Arc::new(Recording::default()), true).await?;
    let mut client = Client::connect(&served.socket).await?;
    let long = AskDecider {
        context: "x".repeat(MAX_ASK_BYTES),
        ..question()
    };
    let reply = client.ask(&long).await?;
    assert!(error_of(&reply)?.contains("say it shorter"), "{reply}");

    let check = "\u{e4}".repeat(MAX_BUILDER_CHECK_BYTES);
    let reply = client
        .send(&json!({"ask": plan_approval(), "document": "p", "builder_check": check}).to_string())
        .await?;
    reply_of(&reply)?;

    let calls = served.store.calls(served.run).await?;
    assert_eq!(calls.len(), 2);
    assert!(calls[0].ask.context.len() <= 4096 && calls[0].error.is_some());
    let kept = calls[1].builder_check.as_ref().ok_or("no builder check")?;
    assert_eq!(kept.len(), MAX_BUILDER_CHECK_BYTES);
    served.cancel.cancel();
    served.server.await?;
    served.db.drop_db().await?;
    Ok(())
}

/// What the server logged, as text.
#[derive(Clone, Default)]
struct Logged(Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for Logged {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .map_err(|e| std::io::Error::other(e.to_string()))?
            .extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Logged {
    fn text(&self) -> Res<String> {
        let bytes = self.0.lock().map_err(|e| e.to_string())?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }
}

#[tokio::test]
async fn a_run_has_a_bounded_number_of_calls_and_connections() -> Res<()> {
    let logged = Logged::default();
    let writer = logged.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(move || writer.clone())
        .finish();
    let _log = tracing::subscriber::set_default(subscriber);
    let served = serve(Arc::new(StandIn::default()), true).await?;
    // Every place is taken by a connection that says nothing; the next is served when one leaves.
    let mut idle = Vec::new();
    for _ in 0..MAX_CONNECTIONS {
        idle.push(Client::connect(&served.socket).await?);
    }
    let mut client = Client::connect(&served.socket).await?;
    let ask = json!({"ask": question()}).to_string();
    let waiting = tokio::time::timeout(std::time::Duration::from_millis(300), client.send(&ask));
    assert!(
        waiting.await.is_err(),
        "a connection over the bound is served"
    );
    idle.pop();
    // The call that waited was sent already: this reads its reply, then sends the rest.
    for _ in 1..MAX_CALLS {
        reply_of(&client.send(&ask).await?)?;
    }
    client
        .lines
        .next_line()
        .await?
        .ok_or("no reply to the first call")?;
    let over = client.send(&ask).await?;
    assert!(error_of(&over)?.contains("calls"), "{over}");
    assert!(client.send(&ask).await.is_err(), "the connection has ended");
    // A worker that floods Loom is told once per connection it still has, and opens no other: the
    // socket is closed. Loom's log says it once.
    for mut open in idle.drain(..) {
        assert!(error_of(&open.send(&ask).await?)?.contains("calls"));
    }
    let mut refused = false;
    for _ in 0..100 {
        refused = UnixStream::connect(&served.socket).await.is_err();
        if refused {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(refused, "the socket still takes connections");
    let text = logged.text()?;
    assert_eq!(text.matches("decider calls").count(), 1, "{text}");
    let calls = served.store.calls(served.run).await?;
    assert_eq!(calls.len(), usize::try_from(MAX_CALLS)?);
    served.cancel.cancel();
    served.server.await?;
    served.db.drop_db().await?;
    Ok(())
}

// A worker that hangs up before its answer has still asked: the call is on record, and the next
// connection is served.
// AC: TU-05.3
#[tokio::test]
async fn a_worker_that_hangs_up_before_the_reply_is_recorded_and_stops_nothing() -> Res<()> {
    let served = serve(Arc::new(StandIn::default()), true).await?;
    let mut gone = Client::connect(&served.socket).await?;
    let line = format!("{}\n", json!({ "ask": question() }));
    gone.write.write_all(line.as_bytes()).await?;
    drop(gone);
    let mut calls = Vec::new();
    for _ in 0..200 {
        calls = served.store.calls(served.run).await?;
        if !calls.is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert_eq!(calls.len(), 1);
    assert!(calls[0].reply.is_some(), "{calls:?}");

    let mut next = Client::connect(&served.socket).await?;
    assert_eq!(reply_of(&next.ask(&question()).await?)?.answer, ANSWER);
    served.cancel.cancel();
    served.server.await?;
    served.db.drop_db().await?;
    Ok(())
}

// AC: TU-05.3
#[tokio::test]
async fn the_shim_passes_the_decider_s_failure_on_to_the_worker() -> Res<()> {
    let served = serve(Arc::new(Failing), true).await?;
    let work = clone()?;
    let log = work.path().join(".git/loom/ask-decider.jsonl");

    let (_, result) = call_shim(&served.socket, &log, &question()).await?;

    assert_eq!(result.is_error, Some(true), "{result:?}");
    let said = serde_json::to_string(&result.content)?;
    assert!(said.contains("out of ideas"), "{said}");
    let logged = decider_log::read(work.path())?;
    assert!(
        logged[0]
            .error
            .as_deref()
            .is_some_and(|e| e.contains("out of ideas")),
        "{logged:?}"
    );
    served.cancel.cancel();
    served.server.await?;
    served.db.drop_db().await?;
    Ok(())
}

// The logs are notes beside the call: ones that can be neither read nor written do not keep the
// document from its decider, who is told of no builder check.
// AC: TU-05.3
#[tokio::test]
async fn logs_that_cannot_be_used_do_not_keep_an_approval_from_the_decider() -> Res<()> {
    let recording = Arc::new(Recording::default());
    let served = serve(recording.clone(), true).await?;
    let work = clone()?;
    std::fs::create_dir_all(work.path().join("docs"))?;
    std::fs::write(work.path().join("docs/plan.md"), "# the plan\n")?;
    let log = work.path().join(".git/loom/ask-decider.jsonl");
    // A folder where each file is expected.
    std::fs::create_dir_all(&log)?;
    std::fs::create_dir_all(log.with_file_name("dispatches.jsonl"))?;

    let (_, result) = call_shim(&served.socket, &log, &plan_approval()).await?;

    assert_ne!(result.is_error, Some(true), "{result:?}");
    assert_eq!(recording.seen(), vec![(b"# the plan\n".to_vec(), None)]);
    assert_eq!(served.store.calls(served.run).await?.len(), 1);
    served.cancel.cancel();
    served.server.await?;
    served.db.drop_db().await?;
    Ok(())
}
