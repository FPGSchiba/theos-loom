//! The fake `gh`'s remote mode: pull requests that exist and act on real (local, bare) remotes.
//!
//! It is on when a file named `<FAKE_GH_STATE>.remote` exists (any content). Then `pr create`,
//! `pr merge`, `pr close` and the `api` call that edits a pull request keep their facts in the state file, in the form
//! `pr view` prints, and `pr merge` brings the head branch to the base branch of the pull
//! request's remote and pushes it, as GitHub does: as one commit (`--squash`), with a merge commit
//! (`--merge`) or as a copy of each commit (`--rebase`). The remote is the one `--repo` names under
//! `FAKE_GH_REMOTES`, else the `origin` of the directory `pr create` ran in. Without the file the
//! fake only records and serves (see `fake_gh.rs`).

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use serde_json::{Value, json};

/// The state file when the remote mode is on.
fn state_path() -> Option<PathBuf> {
    let state = PathBuf::from(std::env::var("FAKE_GH_STATE").ok()?);
    let marker = PathBuf::from(format!("{}.remote", state.display()));
    marker.exists().then_some(state)
}

fn load(path: &Path) -> Value {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_else(|| json!({}))
}

fn save(path: &Path, state: &Value) -> Result<(), String> {
    std::fs::write(path, state.to_string()).map_err(|e| format!("{}: {e}", path.display()))
}

fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let out = Command::new("git")
        .current_dir(dir)
        .args([
            "-c",
            "user.name=GitHub",
            "-c",
            "user.email=noreply@github.example",
        ])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .output()
        .map_err(|e| format!("git {args:?}: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
    } else {
        Err(format!(
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

/// The value of `--<flag> <value>` in `args`.
fn flag(args: &[String], name: &str) -> Option<String> {
    let at = args.iter().position(|a| a == name)?;
    args.get(at + 1).cloned()
}

/// Handles the command in remote mode; `None` when it is not one the mode acts on.
pub fn handle(args: &[String], stdin: Option<&str>) -> Option<Result<Option<String>, String>> {
    let state = state_path()?;
    let result = match (args.first()?.as_str(), args.get(1)?.as_str()) {
        ("pr", "create") => create(&state, args, stdin).map(Some),
        ("pr", "merge") => change(&state, args, merge).map(|()| None),
        ("pr", "close") => change(&state, args, |_, pr| {
            // As the real one says it.
            if pr["state"] == "MERGED" {
                return Err(format!(
                    "Pull request #{} can't be closed because it was already merged",
                    pr["number"]
                ));
            }
            pr["state"] = json!("CLOSED");
            Ok(())
        })
        .map(|()| None),
        ("api", "--method") => edit(&state, args, stdin).map(|()| None),
        _ => return None,
    };
    Some(result)
}

/// Opens a pull request of the repository `--repo` names, or else of the checked-out one; returns
/// what `gh` prints.
fn create(state_file: &Path, args: &[String], stdin: Option<&str>) -> Result<String, String> {
    let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
    let head = flag(args, "--head").ok_or("no --head")?;
    let base = flag(args, "--base").ok_or("no --base")?;
    let remote = match (flag(args, "--repo"), std::env::var("FAKE_GH_REMOTES")) {
        (Some(repo), Ok(remotes)) => format!("{remotes}/{repo}.git"),
        _ => git(&cwd, &["remote", "get-url", "origin"])?,
    };
    let oid = git(
        Path::new(&remote),
        &["rev-parse", &format!("refs/heads/{head}")],
    )
    .or_else(|_| git(&cwd, &["rev-parse", "HEAD"]))?;
    let mut state = load(state_file);
    let number = state["_next"].as_u64().unwrap_or(1);
    state["_next"] = json!(number + 1);
    let pr = json!({
        "number": number, "state": "OPEN",
        "title": flag(args, "--title").unwrap_or_default(),
        "body": flag(args, "--body").or(stdin.map(str::to_owned)).unwrap_or_default(),
        "headRefName": head, "headRefOid": oid, "baseRefName": base,
        "mergeCommit": null,
        "remote": remote,
    });
    state[number.to_string()] = pr.clone();
    state[head] = pr;
    save(state_file, &state)?;
    Ok(format!("https://github.com/o/r/pull/{number}"))
}

/// `gh api --method PATCH repos/<owner>/<name>/pulls/<n> --input -`: sets the fields of the JSON on
/// stdin.
fn edit(state_file: &Path, args: &[String], stdin: Option<&str>) -> Result<(), String> {
    let path = args.get(3).ok_or("no path")?;
    let number = path.rsplit('/').next().ok_or("no pull request number")?;
    let fields: serde_json::Map<String, Value> =
        serde_json::from_str(stdin.ok_or("no fields")?).map_err(|e| e.to_string())?;
    let named = ["api", "PATCH", number].map(str::to_owned);
    change(state_file, &named, |_, pr| {
        for (name, value) in fields {
            pr[name] = value;
        }
        Ok(())
    })
}

/// Applies `edit` to the pull request `args[2]` and keeps its copy under the branch in step.
fn change(
    state_file: &Path,
    args: &[String],
    edit: impl FnOnce(&[String], &mut Value) -> Result<(), String>,
) -> Result<(), String> {
    let number = args.get(2).ok_or("no pull request number")?;
    let mut state = load(state_file);
    let mut pr = state.get(number).cloned().ok_or("no such pull request")?;
    edit(args, &mut pr)?;
    if let Some(head) = pr["headRefName"].as_str() {
        // The branch names the latest pull request of it.
        if state[head]["number"] == pr["number"] {
            state[head] = pr.clone();
        }
    }
    state[number] = pr;
    save(state_file, &state)
}

/// Brings the head branch to the base branch of the pull request's remote, the way `args` say.
fn merge(args: &[String], pr: &mut Value) -> Result<(), String> {
    let remote = pr["remote"].as_str().ok_or("no remote")?.to_owned();
    let (head, base) = (
        pr["headRefName"].as_str().ok_or("no head")?.to_owned(),
        pr["baseRefName"].as_str().ok_or("no base")?.to_owned(),
    );
    let tmp = std::env::temp_dir().join(format!("fake-gh-merge-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
    let done = (|| {
        git(&tmp, &["clone", "-q", "--branch", &base, &remote, "."])?;
        git(&tmp, &["fetch", "-q", "origin", &head])?;
        let message = format!(
            "{} (#{})",
            pr["title"].as_str().unwrap_or_default(),
            pr["number"]
        );
        if args.iter().any(|a| a == "--rebase") {
            // GitHub makes a new commit of each, also when the base has not moved.
            git(&tmp, &["checkout", "-q", "--detach", "FETCH_HEAD"])?;
            git(
                &tmp,
                &["rebase", "-q", "--force-rebase", &format!("origin/{base}")],
            )?;
        } else if args.iter().any(|a| a == "--merge") {
            git(
                &tmp,
                &["merge", "-q", "--no-ff", "-m", &message, "FETCH_HEAD"],
            )?;
        } else {
            git(&tmp, &["merge", "--squash", "FETCH_HEAD"])?;
            git(&tmp, &["commit", "-q", "-m", &message])?;
        }
        git(&tmp, &["push", "-q", "origin", &format!("HEAD:{base}")])?;
        git(&tmp, &["rev-parse", "HEAD"])
    })();
    let _ = std::fs::remove_dir_all(&tmp);
    pr["state"] = json!("MERGED");
    pr["mergeCommit"] = json!({"oid": done?});
    Ok(())
}

/// The exit code of an error of the remote mode.
pub fn failed(message: &str) -> ExitCode {
    // Nothing more can be done when stderr is gone.
    let _ = std::io::Write::write_all(
        &mut std::io::stderr().lock(),
        format!("fake gh: {message}\n").as_bytes(),
    );
    ExitCode::from(1)
}
