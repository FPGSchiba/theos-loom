//! A fake `gh` CLI for `loom`'s tests (spec R-f, R-n, R-o, R-p). Test tooling, not shipped code.
//!
//! Cargo builds it as the example `fake_gh` (see `crates/loom/Cargo.toml`); tests start it through
//! `Gh::with_program`. It does nothing but record and serve:
//!
//! - **Call log**: when `FAKE_GH_LOG` names a file, each call appends one JSON line
//!   `{"argv": [..], "cwd": "<dir>", "env_keys": [..], "gh_token": "<value>"|null,
//!   "home": "<dir>"|null, "gh_config_dir": "<dir>"|null, "stdin": "<text>"|null}`. `argv` excludes
//!   the program name; `stdin` is read only when an argument asks for it (`--body-file -`,
//!   `--input -`);
//!   `env_keys` are the sorted names of every variable of its environment (never their values);
//!   `gh_token`, `home` and `gh_config_dir` are the values of `GH_TOKEN`, `HOME` and
//!   `GH_CONFIG_DIR`.
//! - **PR state**: when `FAKE_GH_STATE` names a file, it holds one JSON object that maps a PR
//!   number as a string, a branch name (`pr view story/ED-1`) or `"current"` (the PR of the
//!   checked-out branch) to what
//!   `gh pr view --json number,state,title,body,headRefName,headRefOid,baseRefName` prints. The
//!   `pr view [<number>]` command prints that entry; with no entry it prints
//!   `no pull requests found for branch` to stderr and exits 1.
//! - `pr create` prints `https://github.com/o/r/pull/<n>` with `n` = `FAKE_GH_CREATE_NUMBER`
//!   (default 42), as `gh` does.
//! - Every other command (`api`, `pr comment`, `pr close`, `pr merge`, ...) exits 0 silently.
//! - `pr edit` fails as `gh` 2.46 (Debian trixie's) does since GitHub retired classic projects.
//! - **Remote mode**: when the file `<FAKE_GH_STATE>.remote` exists, pull requests are real:
//!   `pr create`, `pr merge --squash`, `pr close` and
//!   `api --method PATCH repos/<slug>/pulls/<n>` change the state file and a local
//!   bare remote (see `fake_gh_remote.rs`). With `--repo <owner/name>` and `FAKE_GH_REMOTES` set,
//!   the remote is `<FAKE_GH_REMOTES>/<owner>/<name>.git`; without, the `origin` of the directory
//!   the command ran in (the worker's own `gh` in its clone).
//! - When the file `<FAKE_GH_STATE>.fail-views` holds a number `n` > 0, `pr view` counts it down
//!   and fails, as GitHub does for a while. `<FAKE_GH_STATE>.fail-merges` does the same for `pr merge`.
//! - While the file `<FAKE_GH_STATE>.away` exists every command fails, as when GitHub is away.
//! - `FAKE_GH_HANG=1` makes every command wait for ten minutes, as behind a host that never answers.
//! - `FAKE_GH_FAIL=1` makes every command exit 1 after printing `fake gh failure` and the value of
//!   `GH_TOKEN` to stderr (to prove the caller scrubs it).

use std::io::{Read, Write};
use std::process::ExitCode;

#[path = "fake_gh_remote.rs"]
mod remote;

use serde_json::{Value, json};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let stdin = given(&args);
    record(&args, stdin.as_deref());
    if std::env::var("FAKE_GH_HANG").is_ok_and(|v| v == "1") {
        std::thread::sleep(std::time::Duration::from_secs(600));
    }
    if std::env::var("FAKE_GH_FAIL").is_ok_and(|v| v == "1") {
        let token = std::env::var("GH_TOKEN").unwrap_or_default();
        return fail(&format!("fake gh failure {token}"));
    }
    if std::env::var("FAKE_GH_STATE").is_ok_and(|s| std::fs::exists(s + ".away").unwrap_or(false)) {
        return fail("error connecting to api.github.com");
    }
    if args.get(1).is_some_and(|a| a == "view") && one_fails("fail-views") {
        return fail("HTTP 502: Bad Gateway");
    }
    if args.get(1).is_some_and(|a| a == "merge") && one_fails("fail-merges") {
        return fail("Pull request is not mergeable: required check missing");
    }
    if args.get(1).is_some_and(|a| a == "edit") {
        return fail(
            "GraphQL: Projects (classic) is being deprecated in favor of the new Projects \
             experience (repository.pullRequest.projectCards)",
        );
    }
    if let Some(done) = remote::handle(&args, stdin.as_deref()) {
        return match done {
            Ok(Some(printed)) => out(&printed),
            Ok(None) => ExitCode::SUCCESS,
            Err(message) => remote::failed(&message),
        };
    }
    match (
        args.first().map(String::as_str),
        args.get(1).map(String::as_str),
    ) {
        (Some("pr"), Some("view")) => view(&args),
        (Some("pr"), Some("create")) => {
            let n = std::env::var("FAKE_GH_CREATE_NUMBER").unwrap_or_else(|_| "42".into());
            out(&format!("https://github.com/o/r/pull/{n}"))
        }
        _ => ExitCode::SUCCESS,
    }
}

/// Whether this command is one of those the test wants to fail, as the file `what` beside the state says;
/// counts it.
fn one_fails(what: &str) -> bool {
    let Ok(state) = std::env::var("FAKE_GH_STATE") else {
        return false;
    };
    let path = format!("{state}.{what}");
    let left: u32 = std::fs::read_to_string(&path)
        .ok()
        .and_then(|t| t.trim().parse().ok())
        .unwrap_or(0);
    left > 0 && std::fs::write(&path, (left - 1).to_string()).is_ok()
}

/// What came on stdin, when an argument says that something does.
fn given(args: &[String]) -> Option<String> {
    let asked = args
        .windows(2)
        .any(|w| ["--body-file", "--input"].contains(&w[0].as_str()) && w[1] == "-");
    let mut text = String::new();
    (asked && std::io::stdin().read_to_string(&mut text).is_ok()).then_some(text)
}

fn record(args: &[String], stdin: Option<&str>) {
    let Ok(path) = std::env::var("FAKE_GH_LOG") else {
        return;
    };
    // Under coverage the fake is an instrumented binary: LLVM's profile runtime sets
    // `__LLVM_PROFILE_RT_*` in this process itself before `main`, so it is no variable the caller
    // passed. Every other key is recorded as received.
    let mut keys: Vec<String> = std::env::vars_os()
        .map(|(k, _)| k.to_string_lossy().into_owned())
        .filter(|k| !k.starts_with("__LLVM_PROFILE_RT_"))
        .collect();
    keys.sort();
    let line = json!({
        "argv": args,
        "cwd": std::env::current_dir().map(|d| d.display().to_string()).unwrap_or_default(),
        "env_keys": keys,
        "gh_token": std::env::var("GH_TOKEN").ok(),
        "home": std::env::var("HOME").ok(),
        "gh_config_dir": std::env::var("GH_CONFIG_DIR").ok(),
        "stdin": stdin,
    });
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        // One write per line: `writeln!` would write the JSON piece by piece, and two calls at the
        // same time would mix their lines. Nothing more can be done when the log is gone.
        let _ = file.write_all(format!("{line}\n").as_bytes());
    }
}

fn out(text: &str) -> ExitCode {
    let mut stdout = std::io::stdout().lock();
    // Nothing more can be done when stdout is gone.
    let _ = writeln!(stdout, "{text}");
    ExitCode::SUCCESS
}

fn fail(message: &str) -> ExitCode {
    // Nothing more can be done when stderr is gone.
    let _ = writeln!(std::io::stderr().lock(), "{message}");
    ExitCode::from(1)
}

fn view(args: &[String]) -> ExitCode {
    let key = args
        .get(2)
        .filter(|a| !a.starts_with('-'))
        .map_or("current", String::as_str);
    let state: Value = std::env::var("FAKE_GH_STATE")
        .ok()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Value::Null);
    match state.get(key) {
        Some(pr) => out(&pr.to_string()),
        None => fail("no pull requests found for branch"),
    }
}
