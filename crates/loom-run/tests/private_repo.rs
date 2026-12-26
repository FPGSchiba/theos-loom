//! A run on a private repository: the host's clones sign in with the token Loom is configured with,
//! and nothing on disk or in a message keeps it. The remote is git's own `http-backend` behind a
//! small HTTP server that wants the token, as GitHub does (no network).
// Test code throughout.
#![cfg(test)]

mod support;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use loom_core::run::RunId;
use loom_run::config::KitRef;
use loom_run::git_auth::GitAuth;
use loom_run::kit::{Kit, KitError};
use loom_run::workspace::{Workspace, WorkspaceError, mirror_path};
use support::{commit_files, config, git, make_repo, plugin_json, spec};

const TOKEN: &str = "s3cr3t-token";
/// `x-access-token:s3cr3t-token` in base64, as git sends it.
const AUTHORIZATION: &str = "Basic eC1hY2Nlc3MtdG9rZW46czNjcjN0LXRva2Vu";

/// One request, as far as `git http-backend` needs it.
struct Request {
    method: String,
    target: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Request {
    fn read(stream: &TcpStream) -> std::io::Result<Self> {
        let mut reader = BufReader::new(stream);
        let mut first = String::new();
        reader.read_line(&mut first)?;
        let mut words = first.split_whitespace().map(str::to_owned);
        let (method, target) = (words.next(), words.next());
        let mut headers = Vec::new();
        loop {
            let mut line = String::new();
            reader.read_line(&mut line)?;
            let Some((name, value)) = line.trim_end().split_once(':') else {
                break;
            };
            headers.push((name.to_ascii_lowercase(), value.trim().to_owned()));
        }
        let mut request = Self {
            method: method.unwrap_or_default(),
            target: target.unwrap_or_default(),
            headers,
            body: Vec::new(),
        };
        let length = request.header("content-length").parse().unwrap_or(0);
        request.body = vec![0; length];
        reader.read_exact(&mut request.body)?;
        Ok(request)
    }

    fn header(&self, name: &str) -> &str {
        self.headers
            .iter()
            .find(|(n, _)| n == name)
            .map_or("", |(_, v)| v.as_str())
    }
}

/// Answers one request: 401 without the token, else what `git http-backend` says.
fn answer(root: &Path, mut stream: TcpStream) -> std::io::Result<()> {
    let request = Request::read(&stream)?;
    if request.header("authorization") != AUTHORIZATION {
        return stream.write_all(
            b"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"private\"\r\n\
              Content-Length: 0\r\nConnection: close\r\n\r\n",
        );
    }
    let (path, query) = request
        .target
        .split_once('?')
        .unwrap_or((&request.target, ""));
    let mut backend = Command::new("git")
        .arg("http-backend")
        .env("GIT_PROJECT_ROOT", root)
        .env("GIT_HTTP_EXPORT_ALL", "1")
        .env("PATH_INFO", path)
        .env("QUERY_STRING", query)
        .env("REQUEST_METHOD", &request.method)
        .env("CONTENT_TYPE", request.header("content-type"))
        .env("HTTP_CONTENT_ENCODING", request.header("content-encoding"))
        .env("GIT_PROTOCOL", request.header("git-protocol"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    if let Some(mut stdin) = backend.stdin.take() {
        stdin.write_all(&request.body)?;
    }
    let out = backend.wait_with_output()?.stdout;
    let status = if out.starts_with(b"Status: ") {
        "404 Not Found"
    } else {
        "200 OK"
    };
    stream.write_all(format!("HTTP/1.1 {status}\r\nConnection: close\r\n").as_bytes())?;
    stream.write_all(&out)
}

/// Serves the repositories under `root` to whoever has the token; the server's URL.
fn serve(root: PathBuf) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
    let url = format!("http://{}", listener.local_addr().expect("an address"));
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            // A client that hangs up is git's business.
            let _ = answer(&root, stream);
        }
    });
    url
}

fn token() -> GitAuth {
    GitAuth::with_token_var("T").with_env_source(|name| (name == "T").then(|| TOKEN.to_owned()))
}

/// Every file under `dir` that holds the token.
fn holding_the_token(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).expect("a folder").flatten() {
        let path = entry.path();
        if path.is_dir() {
            found.extend(holding_the_token(&path));
        } else if let Ok(bytes) = std::fs::read(&path)
            && String::from_utf8_lossy(&bytes).contains(TOKEN)
        {
            found.push(path);
        }
    }
    found
}

// AC: TU-05.1
#[tokio::test(flavor = "multi_thread")]
async fn a_run_on_a_private_repository_signs_in_and_keeps_no_token() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let repo = tmp.path().join("served/repo");
    make_repo(
        &repo,
        &[
            ("a.txt", "a"),
            (".claude-plugin/plugin.json", &plugin_json("1.0.0")),
        ],
    );
    git(&repo, &["tag", "v1"]);
    let url = format!("{}/repo/.git", serve(tmp.path().join("served")));
    let data = tmp.path().join("data");
    let config = config(&data);
    let kit = KitRef {
        repository: url.clone(),
        version: "v1".to_owned(),
    };
    let mut spec = spec(&repo, "story/ED-12", kit.clone());
    spec.repo_url.clone_from(&url);

    // Without the token the remote refuses, and nobody is asked for one.
    let refused = Workspace::prepare(&config, RunId::new(), &spec, &GitAuth::ambient()).await;
    assert!(
        matches!(refused, Err(WorkspaceError::Git(_))),
        "{refused:?}"
    );

    // With it the mirror is made, then fetched, and the kit is cloned.
    let first = Workspace::prepare(&config, RunId::new(), &spec, &token())
        .await
        .expect("the first clone");
    commit_files(&repo, &[("b.txt", "b")], "docs: more");
    let second = Workspace::prepare(&config, RunId::new(), &spec, &token())
        .await
        .expect("the fetch");
    assert!(second.path().join("b.txt").is_file());
    Kit::prepare(&config, &kit, &token())
        .await
        .expect("the kit");
    let origin = first.git(&["remote", "get-url", "origin"]).await;
    assert_eq!(origin.expect("origin"), url);
    assert_eq!(holding_the_token(&data), Vec::<PathBuf>::new());

    // A token that is not set is named, and the good mirror stays.
    let unset = GitAuth::with_token_var("T").with_env_source(|_| None);
    let error = Workspace::prepare(&config, RunId::new(), &spec, &unset).await;
    assert!(
        matches!(&error, Err(WorkspaceError::MissingToken { var }) if var == "T"),
        "{error:?}"
    );
    assert!(mirror_path(&data, &url).is_dir());
    let other = KitRef {
        version: "v2".to_owned(),
        ..kit
    };
    let error = Kit::prepare(&config, &other, &unset).await;
    assert!(
        matches!(&error, Err(KitError::MissingToken { var }) if var == "T"),
        "{error:?}"
    );
}
