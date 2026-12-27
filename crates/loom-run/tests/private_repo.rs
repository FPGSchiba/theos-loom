//! A run on a private repository: the host's clones sign in with the token Loom is configured with,
//! and nothing on disk or in a message keeps it (`private_remote`).
// Test code throughout.
#![cfg(test)]

#[path = "support/private_remote.rs"]
mod private_remote;
mod support;

use std::path::{Path, PathBuf};

use loom_core::run::RunId;
use loom_run::config::KitRef;
use loom_run::git_auth::GitAuth;
use loom_run::kit::{Kit, KitError};
use loom_run::workspace::{Workspace, WorkspaceError, mirror_path};
use private_remote::{TOKEN, serve, token};
use support::{commit_files, config, git, make_repo, plugin_json, spec};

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
    let server = serve(tmp.path().join("served")).expect("a server");
    let url = format!("{server}/repo/.git");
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
