//! The live story loop (spec P05 R-u, decision 0044): the reconciler of the server, in this
//! process, over the two private GitHub sandbox repos, with the worker image in Podman, the pinned
//! workflow kit, a real Claude Code and the test stand-in as the decider. Linux only.
//!
//! The test is ignored: it needs a Claude login, Podman, network and the sandbox repos, and it
//! spends usage. Jann runs it by hand; the README says how ("The live loop test").
//!
//! It first restores both repos to the fixtures in `tests/fixtures/sandbox/` with a new commit on
//! `main` (never a force push), closes leftover pull requests and deletes leftover `story/*` and
//! `loom/slice-*` branches. Then it drives the reconciler pass by pass until the story's pull
//! request exists and the `auto` epic is `active` (which it then pauses, so that no run of its
//! stories is paid for), and asserts TU-05.1, 05.2, 05.3 and 05.6 on GitHub. Tokens are read from
//! named environment variables and never appear in an argument (T8).
//!
//! The file is self-contained on purpose (as `loom-run/tests/kit_live.rs` is): it includes only the
//! stand-in and the image builder, because a module a binary uses only in part is dead code.
#![cfg(target_os = "linux")]
// Test code throughout.
#![cfg(test)]

#[path = "support/stand_in.rs"]
mod stand_in;
#[path = "support/worker_image.rs"]
mod worker_image;

use std::collections::BTreeSet;
use std::error::Error;
use std::ffi::OsStr;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use loom::config::CaptureConfig;
use loom::driver::{Capturing, Driver, RepoAuth, Settings};
use loom::facts::Stores;
use loom::git_auth::GitAuth;
use loom::github::Gh;
use loom::poll::{PollConfig, Poller, clone_path};
use loom::reconciler::{PollSource, Reconciler, ReconcilerConfig, no_sweep};
use loom::run_lookup::StoreRunLookup;
use loom::step::{ANSWER_LIMIT, Identity, PlanningRepos, Remote, RoleCaps, StepDeps, StepSettings};
use loom_core::decider::{Decider, SlicingVerdict};
use loom_core::fault::Place;
use loom_core::kit::{AskKind, DecidedBy, Outcome, Role};
use loom_core::reconcile::Step;
use loom_core::state::{Actor, ItemKind, ItemRef};
use loom_gate::contract::{LocalPr, StoryCriterion, head_tag_ids, judge_local};
use loom_gate::ports::RunLookup;
use loom_gate::repo::{Checkout, RepoId};
use loom_gate::report::{RuleId, Verdict};
use loom_run::capture::{CaptureLimits, PodmanCapturer};
use loom_run::config::{KitRef, RunConfig};
use loom_run::git::{CLONE_LIMIT, FETCH_LIMIT};
use loom_run::launcher::PodmanLauncher;
use loom_store::PgRawStreamStore;
use loom_store::holds::HoldStore;
use loom_store::runs::RunStore;
use loom_store::testing::TestDb;
use serde_json::Value;
use stand_in::StandIn;

type Res<T> = Result<T, Box<dyn Error>>;

/// The planning sandbox repo (decision 0044).
const PLANNING_SLUG: &str = "FPGSchiba/loom-sandbox-planning";
/// The component sandbox repo (decision 0044); the component `sandbox-review` shares it.
const COMPONENT_SLUG: &str = "FPGSchiba/loom-sandbox-component";
/// The variables the test reads, named as the server's defaults are (R-r).
const CLAUDE_VAR: &str = "LOOM_CLAUDE_TOKEN";
/// The worker's GitHub token, scoped to the two sandbox repos; the test uses it for GitHub, too.
const WORKER_VAR: &str = "LOOM_WORKER_GITHUB_TOKEN";
/// The token of Loom's pushes to the planning repo.
const PLANNING_VAR: &str = "LOOM_PLANNING_TOKEN";
/// The proxy image (Squid 6.13, pinned by digest), as `loom-run`'s tests use it.
const SQUID_IMAGE: &str = "docker.io/ubuntu/squid@sha256:6a097f68bae708cedbabd6188d68c7e2e7a38cedd05a176e1cc0ba29e3bbe029";

const PROJECT: &str = "sandbox";
/// The epic with a story.
const STORY_EPIC: &str = "SB-1";
/// Its story, of two criteria.
const STORY: &str = "SB-2";
/// The `auto` epic without stories.
const AUTO_EPIC: &str = "SB-3";
/// Its file in the planning repo.
const AUTO_EPIC_FILE: &str =
    "components/sandbox/initiative-sandbox/tickets/epic-farewell/epic-farewell.md";
/// The most passes of the reconciler that start something: each starts at most one run (`max_runs` is 1).
const PASSES: usize = 30;
/// The most passes that start nothing, each followed by [`PAUSE`]: an item's hold waits for its gap.
const IDLE_PASSES: usize = 60;
/// How long the test waits after a pass that started nothing.
const PAUSE: Duration = Duration::from_secs(30);
/// What the holds' gaps start at, as on the server.
const POLL_INTERVAL: Duration = Duration::from_mins(1);
/// The whole test must end within this, a stuck run included.
const LIMIT: Duration = Duration::from_hours(3);

fn manifest_dir() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

fn url(slug: &str) -> String {
    format!("https://github.com/{slug}.git")
}

/// The pinned kit, as `loom-run`'s `fixtures/kit.toml` holds it.
fn pin() -> Res<KitRef> {
    let text = fs::read_to_string(manifest_dir().join("../loom-run/tests/fixtures/kit.toml"))?;
    Ok(toml::from_str::<toml::Table>(&text)?.try_into()?)
}

/// The value of the variable `name`, or a panic that says which one is missing.
fn need(name: &str) -> String {
    std::env::var(name)
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| {
            panic!(
                "the live test needs {CLAUDE_VAR}, {WORKER_VAR}, {PLANNING_VAR} and \
                 LOOM_TEST_DATABASE_URL (see the README); {name} is not set"
            )
        })
}

/// Runs `gh <args>` with the worker token (given as `GH_TOKEN`, never as an argument); stdout.
fn gh(args: &[&str]) -> Res<String> {
    let out = Command::new("gh")
        .args(args)
        .env("GH_TOKEN", need(WORKER_VAR))
        .output()?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
    } else {
        Err(format!(
            "gh {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        )
        .into())
    }
}

/// `gh <args>` whose output is JSON.
fn gh_json(args: &[&str]) -> Res<Value> {
    Ok(serde_json::from_str(&gh(args)?)?)
}

/// Runs a local `git` in `dir` as a fixed identity, for the commit of the restore.
fn git(dir: &Path, args: &[&str]) -> Res<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=Loom Live Test",
            "-c",
            "user.email=loom@example.test",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .output()?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
    } else {
        Err(format!("git {args:?}: {}", String::from_utf8_lossy(&out.stderr)).into())
    }
}

/// Git against GitHub with the token of the variable `var`.
async fn network(var: &str, cwd: Option<&Path>, args: &[&str], limit: Duration) -> Res<String> {
    let os: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
    Ok(GitAuth::with_token_var(var)
        .network(cwd, &os, limit)
        .await?)
}

/// Clones `branch` of `slug` into `to`.
async fn clone(var: &str, slug: &str, branch: &str, to: &Path) -> Res<()> {
    let to = to.display().to_string();
    let url = url(slug);
    network(
        var,
        None,
        &["clone", "--quiet", "--branch", branch, "--", &url, &to],
        CLONE_LIMIT,
    )
    .await?;
    Ok(())
}

/// The files of the planning fixture that the live test pauses (`loom: ready` becomes
/// `loom: paused`), so that it runs only what it asserts: the backlog story and the review epic.
/// Only the restored tree changes; the fixture the fake-loop tests use stays as it is.
const PAUSED: [&str; 2] = [
    "components/sandbox/backlog/story-shout.md",
    "components/sandbox-review/initiative-review/tickets/epic-welcome/epic-welcome.md",
];

/// Marks the epic whose file is `file` as paused on the planning repo's `main`, as Jann would: its
/// stories, which have no mark of their own, start no run then.
async fn pause(file: &str, tmp: &Path) -> Res<()> {
    let dir = tmp.join("pause");
    clone(PLANNING_VAR, PLANNING_SLUG, "main", &dir).await?;
    let text = fs::read_to_string(dir.join(file))?;
    assert!(text.contains("loom: ready"), "{file} is not ready");
    fs::write(dir.join(file), text.replace("loom: ready", "loom: paused"))?;
    git(
        &dir,
        &["commit", "-q", "-am", "chore: pause the sliced epic"],
    )?;
    network(
        PLANNING_VAR,
        Some(&dir),
        &["push", "--quiet", "origin", "HEAD:main"],
        FETCH_LIMIT,
    )
    .await?;
    Ok(())
}

/// Copies `from` to `to`, resolving the fixtures' `@REMOTES@` repository addresses to the
/// component sandbox repo (the component `sandbox-review` shares it, ruling 14).
fn copy_tree(from: &Path, to: &Path) -> Res<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else {
            let text = fs::read_to_string(entry.path())?
                .replace("@REMOTES@/sandbox/component.git", &url(COMPONENT_SLUG))
                .replace("@REMOTES@/sandbox/review.git", &url(COMPONENT_SLUG));
            fs::write(target, text)?;
        }
    }
    Ok(())
}

/// Closes the open pull requests of `slug` and deletes its `story/*` and `loom/slice-*` branches.
fn clean(slug: &str) -> Res<()> {
    let open = gh(&[
        "pr",
        "list",
        "--repo",
        slug,
        "--state",
        "open",
        "--json",
        "number",
        "--jq",
        ".[].number",
    ])?;
    for number in open.lines() {
        gh(&["pr", "close", number, "--repo", slug])?;
    }
    for prefix in ["story/", "loom/slice-"] {
        let refs = gh(&[
            "api",
            &format!("repos/{slug}/git/matching-refs/heads/{prefix}"),
            "--jq",
            ".[].ref",
        ])?;
        for name in refs.lines() {
            let path = name.strip_prefix("refs/").unwrap_or(name);
            gh(&[
                "api",
                "--method",
                "DELETE",
                &format!("repos/{slug}/git/refs/{path}"),
            ])?;
        }
    }
    Ok(())
}

/// Makes `main` of `slug` hold exactly the files of `fixture`, with a new commit (no force push).
async fn restore(var: &str, slug: &str, fixture: &str, tmp: &Path) -> Res<()> {
    clean(slug)?;
    let dir = tmp.join(slug.replace('/', "-"));
    clone(var, slug, "main", &dir).await?;
    for entry in fs::read_dir(&dir)? {
        let path = entry?.path();
        if path.file_name() == Some(OsStr::new(".git")) {
            continue;
        }
        if path.is_dir() {
            fs::remove_dir_all(path)?;
        } else {
            fs::remove_file(path)?;
        }
    }
    copy_tree(
        &manifest_dir().join("tests/fixtures/sandbox").join(fixture),
        &dir,
    )?;
    if fixture == "planning" {
        for file in PAUSED {
            let path = dir.join(file);
            let text = fs::read_to_string(&path)?;
            assert!(text.contains("loom: ready"), "{file} is not ready");
            fs::write(&path, text.replace("loom: ready", "loom: paused"))?;
        }
    }
    git(&dir, &["add", "-A"])?;
    git(
        &dir,
        &[
            "commit",
            "--allow-empty",
            "-q",
            "-m",
            "chore: restore the sandbox fixtures",
        ],
    )?;
    network(
        var,
        Some(&dir),
        &["push", "--quiet", "origin", "HEAD:main"],
        FETCH_LIMIT,
    )
    .await?;
    Ok(())
}

fn item(kind: ItemKind, key: &str, component: &str, epic: Option<&str>) -> ItemRef {
    ItemRef {
        project: PROJECT.into(),
        kind,
        key: key.into(),
        component: component.into(),
        epic: epic.map(str::to_owned),
    }
}

/// The status name of `item`.
async fn state(stores: &Stores, item: &ItemRef) -> Res<String> {
    let current = stores
        .state
        .current(&item.project, item.kind, &item.key)
        .await?;
    Ok(current.map_or_else(|| "none".to_owned(), |c| c.status.name().to_owned()))
}

/// The names of the states `item` was in, in order.
async fn history(stores: &Stores, item: &ItemRef) -> Res<Vec<String>> {
    let events = stores
        .state
        .events(&item.project, item.kind, &item.key)
        .await?;
    Ok(events.iter().map(|e| e.to.name().to_owned()).collect())
}

/// Every item's state and its runs' verdicts, for the message of a loop that did not get there.
async fn survey(stores: &Stores) -> Res<String> {
    let mut lines = Vec::new();
    for s in stores.state.snapshot(PROJECT).await? {
        let runs = match s.item.kind {
            ItemKind::Story => stores.runs.runs_of(PROJECT, &s.item.key).await?,
            ItemKind::Epic => stores.runs.epic_runs_of(PROJECT, &s.item.key).await?,
        };
        let verdicts: Vec<_> = runs
            .iter()
            .map(|r| (r.role, r.attempt, r.verdict.clone()))
            .collect();
        lines.push(format!(
            "{} {} (runs {verdicts:?})",
            s.item.key,
            s.status.name()
        ));
    }
    Ok(lines.join("; "))
}

/// Stops the test when a place that every run shares is held: whatever broke there, the next run would be
/// paid for and would most likely end the same way.
async fn nothing_shared_is_held(holds: &HoldStore) -> Res<()> {
    for hold in holds.current().await? {
        let shared = match hold.place {
            Place::Host | Place::Claude | Place::Decider | Place::Repository { .. } => true,
            Place::Component { .. } | Place::Item { .. } => false,
        };
        if shared {
            let (place, kind, what) = (&hold.place, hold.kind, &hold.what);
            return Err(format!("Loom pauses: {place} is held for {kind}: {what}").into());
        }
    }
    Ok(())
}

/// The reconciler over the sandbox repos, the Podman launcher and the worker image.
fn reconciler(tmp: &Path, db: &TestDb) -> Res<(Arc<Reconciler>, StepDeps)> {
    let data = tmp.join("data");
    let config = RunConfig::from_toml(&format!(
        "data_dir = '{}'\nimage = '{}'\nproxy_image = '{SQUID_IMAGE}'\n",
        data.display(),
        worker_image::TAG
    ))?;
    let pool = db.pool();
    let launcher = PodmanLauncher::new(&config)
        .with_env("CLAUDE_CODE_OAUTH_TOKEN", need(CLAUDE_VAR))
        .with_env("GH_TOKEN", need(WORKER_VAR));
    let decider: Arc<dyn Decider> = Arc::new(StandIn::default());
    let gh = Gh::new(WORKER_VAR).with_home(tmp.join("gh"));
    let driver = Driver::new(
        config,
        launcher,
        PgRawStreamStore::new(pool.clone()),
        RunStore::new(pool.clone()),
        Arc::clone(&decider),
        Arc::new(gh.clone()),
        Capturing::new(
            Arc::new(PodmanCapturer::new("podman", worker_image::TAG)),
            CaptureConfig {
                limits: CaptureLimits::default(),
                max_document_bytes: loom_run::check::DEFAULT_MAX_DOCUMENT_BYTES,
                image: worker_image::TAG.to_owned(),
            },
            Remote::with_token_var(WORKER_VAR),
        ),
    )
    .with_settings(Settings::default())
    .with_git_auth(RepoAuth {
        planning: GitAuth::with_token_var(PLANNING_VAR),
        components: GitAuth::with_token_var(WORKER_VAR),
    });
    let poller = Arc::new(
        Poller::new(PollConfig {
            project: PROJECT.into(),
            remote: url(PLANNING_SLUG),
            branch: "main".into(),
            clone: clone_path(&data),
        })
        .with_auth(GitAuth::with_token_var(PLANNING_VAR)),
    );
    let deps = StepDeps {
        project: PROJECT.into(),
        planning_repo: PLANNING_SLUG.into(),
        poller: Arc::clone(&poller),
        stores: Stores::new(pool),
        driver: Arc::new(driver),
        gh,
        planning_gh: Gh::new(PLANNING_VAR).with_home(tmp.join("gh")),
        decider,
        repos: Arc::new(PlanningRepos::new(poller.planning())),
        component_remote: Remote::with_token_var(WORKER_VAR),
        planning_remote: Remote::with_token_var(PLANNING_VAR),
        settings: StepSettings {
            kit: pin()?,
            caps: RoleCaps::default(),
            model: None,
            identity: Some(Identity {
                name: "Loom Live Test".into(),
                email: "loom@example.test".into(),
            }),
            answer_limit: ANSWER_LIMIT,
        },
    };
    let rec = Reconciler::new(
        deps.clone(),
        pool,
        ReconcilerConfig {
            poll_interval: POLL_INTERVAL,
            max_runs: 1,
            shutdown_grace: Duration::from_secs(120),
        },
        no_sweep(),
    );
    Ok((Arc::new(rec), deps))
}

// AC: TU-05.1
// AC: TU-05.2
// AC: TU-05.3
// AC: TU-05.5
// AC: TU-05.6
#[ignore = "needs a Claude login, Podman, network and the GitHub sandbox repos; spends usage; run by hand (decision 0044)"]
#[tokio::test]
async fn the_story_loop_runs_unattended_on_github() -> Res<()> {
    tokio::time::timeout(LIMIT, live()).await?
}

async fn live() -> Res<()> {
    for name in [CLAUDE_VAR, WORKER_VAR, PLANNING_VAR] {
        need(name);
    }
    let tmp = tempfile::tempdir()?;
    restore(PLANNING_VAR, PLANNING_SLUG, "planning", tmp.path()).await?;
    restore(WORKER_VAR, COMPONENT_SLUG, "component", tmp.path()).await?;
    worker_image::build();

    let db = TestDb::create().await?;
    let (rec, deps) = reconciler(tmp.path(), &db)?;
    let stores = &deps.stores;
    let holds = HoldStore::new(db.pool().clone(), POLL_INTERVAL);
    let auto = item(ItemKind::Epic, AUTO_EPIC, "sandbox", None);

    // The loop runs by itself; the test only watches: until the story's PR is recorded and the
    // auto epic is active. That epic's stories prove nothing more: once they are there it is paused,
    // so that no refiner of them is paid for.
    let mut done = false;
    let mut paused = false;
    let (mut passes, mut idle) = (0, 0);
    while passes < PASSES && idle < IDLE_PASSES {
        let steps = rec.pass(PollSource::Fresh).await?;
        rec.idle().await;
        nothing_shared_is_held(&holds).await?;
        let has_pr = !stores
            .runs
            .prs_of(PROJECT, ItemKind::Story, STORY)
            .await?
            .is_empty();
        if state(stores, &auto).await? == "active" {
            if has_pr {
                done = true;
                break;
            }
            if !paused {
                pause(AUTO_EPIC_FILE, tmp.path()).await?;
                paused = true;
            }
        }
        if steps.iter().all(|s| matches!(s, Step::PollPr { .. })) {
            idle += 1;
            tokio::time::sleep(PAUSE).await;
        } else {
            passes += 1;
        }
    }
    if !done {
        return Err(format!("the loop did not get there: {}", survey(stores).await?).into());
    }

    let pr = assert_story_pr(stores).await?;
    let work = tmp.path().join("pr-clone");
    clone(WORKER_VAR, COMPONENT_SLUG, &format!("story/{STORY}"), &work).await?;
    assert_contract(stores, &pr, &work).await?;
    assert_decider(stores, &work).await?;
    assert_separate_runs(stores).await?;
    assert_slicing(stores, tmp.path()).await?;
    db.drop_db().await?;
    Ok(())
}

/// TU-05.1: the story is in review with one open PR on GitHub, and Loom made every move.
/// Returns the PR's number and its facts from GitHub.
async fn assert_story_pr(stores: &Stores) -> Res<(u64, Value)> {
    let story = item(ItemKind::Story, STORY, "sandbox", Some(STORY_EPIC));
    assert_eq!(state(stores, &story).await?, "in-review");
    let events = stores.state.events(PROJECT, ItemKind::Story, STORY).await?;
    assert!(events.iter().all(|e| e.actor == Actor::Loom));
    let runs = stores.runs.runs_of(PROJECT, STORY).await?;
    let roles: Vec<_> = runs.iter().map(|r| r.role).collect();
    assert_eq!(roles.first(), Some(&Role::Refiner), "{roles:?}");
    assert_eq!(roles.last(), Some(&Role::Implementer), "{roles:?}");
    let prs = stores.runs.prs_of(PROJECT, ItemKind::Story, STORY).await?;
    assert_eq!(prs.len(), 1, "{prs:?}");
    assert_eq!(prs[0].repo, COMPONENT_SLUG);
    let number = prs[0].number;
    let pr = gh_json(&[
        "pr",
        "view",
        &number.to_string(),
        "--repo",
        COMPONENT_SLUG,
        "--json",
        "state,title,body,headRefName,baseRefName",
    ])?;
    assert_eq!(pr["state"], "OPEN");
    assert_eq!(pr["headRefName"], format!("story/{STORY}"));
    assert_eq!(pr["baseRefName"], "main");
    let story_epic = item(ItemKind::Epic, STORY_EPIC, "sandbox", None);
    assert_eq!(state(stores, &story_epic).await?, "active");
    Ok((number, pr))
}

/// TU-05.2: R8 (title, commits, body) and R4 (both criteria tagged in the PR's tests), judged as
/// P06's rules see the PR: the run record of the PR, its text from GitHub, its branch in `work`.
async fn assert_contract(stores: &Stores, pr: &(u64, Value), work: &Path) -> Res<()> {
    let (number, facts) = (pr.0, &pr.1);
    let repo: RepoId = COMPONENT_SLUG.parse()?;
    let record = StoreRunLookup::new(stores.runs.clone())
        .run_for_pr(&repo, number)
        .await?
        .ok_or("the store has no run record for the pull request")?;
    assert_eq!(record.story, STORY);
    let checkout = Checkout::at(work);
    let head = checkout.resolve("HEAD").await?;
    let base = checkout.merge_base("HEAD", "origin/main").await?;
    let commits = checkout.commits(&base, &head).await?;
    assert_ne!(commits.len(), 0);
    let tagged = head_tag_ids(&checkout, &head).await?;
    let runs = stores.runs.runs_of(PROJECT, STORY).await?;
    let criteria = runs[0]
        .inputs
        .brief
        .story
        .as_ref()
        .ok_or("the brief has no story")?
        .criteria
        .clone();
    assert_eq!(criteria.len(), 2, "the story has two criteria");
    let results = judge_local(LocalPr {
        number,
        title: facts["title"].as_str().ok_or("no title")?.to_owned(),
        body: facts["body"].as_str().ok_or("no body")?.to_owned(),
        head_sha: head,
        commits,
        run: record,
        criteria: criteria
            .iter()
            .map(|c| StoryCriterion {
                id: c.id.clone(),
                text: c.text.lines().next().unwrap_or_default().to_owned(),
            })
            .collect(),
        tagged: tagged.clone(),
    });
    let verdict = |rule: RuleId| {
        results
            .iter()
            .find(|r| r.rule == rule)
            .map(|r| (r.verdict, r.reasons.clone()))
    };
    assert_eq!(verdict(RuleId::R8), Some((Verdict::Pass, vec![])));
    assert_eq!(verdict(RuleId::R4), Some((Verdict::Pass, vec![])));
    assert_eq!(
        tagged,
        criteria
            .iter()
            .map(|c| c.id.clone())
            .collect::<BTreeSet<_>>()
    );
    Ok(())
}

/// TU-05.5, from the run records: the implementer is a run of its own, its prompt and brief hold
/// nothing of the refiner's, and the files Loom copied into its planning copy are the story and
/// the directives only, while the refiner's held more.
async fn assert_separate_runs(stores: &Stores) -> Res<()> {
    let runs = stores.runs.runs_of(PROJECT, STORY).await?;
    let refiner = runs.first().ok_or("no refiner run")?;
    let implementer = runs.last().ok_or("no implementer run")?;
    assert_eq!(
        (refiner.role, implementer.role),
        (Role::Refiner, Role::Implementer)
    );
    assert_ne!(refiner.id, implementer.id);
    let given = format!(
        "{}\n{}",
        implementer.inputs.prompt,
        serde_json::to_string(&implementer.inputs.brief)?
    );
    assert!(!given.contains(&refiner.inputs.prompt), "{given}");
    let files = &implementer.inputs.plan_files;
    assert!(
        files
            .iter()
            .any(|(f, _)| f.ends_with("story-greet-by-name.md")),
        "{files:?}"
    );
    for (file, hash) in files {
        assert!(
            file.ends_with("story-greet-by-name.md") || file.contains("directives/"),
            "{file} is neither the story nor a directive"
        );
        assert_eq!(hash.len(), 64, "{file}");
    }
    assert!(
        refiner.inputs.plan_files.len() > files.len(),
        "{:?}",
        refiner.inputs.plan_files
    );
    Ok(())
}

/// TU-05.3: whatever the refiner asked got the stand-in's reply (a real model may ask no
/// question, so questions are not required), the design and the plan were approved, and the
/// design on the story's branch (in `work`) lists every answered question with its answer.
async fn assert_decider(stores: &Stores, work: &Path) -> Res<()> {
    let runs = stores.runs.runs_of(PROJECT, STORY).await?;
    let calls = stores.runs.calls(runs[0].id).await?;
    assert!(
        calls.iter().all(|c| c
            .reply
            .as_ref()
            .is_some_and(|r| r.decided_by == DecidedBy::StandIn)),
        "{calls:?}"
    );
    let approvals = calls
        .iter()
        .filter(|c| c.ask.kind == AskKind::Approval)
        .filter(|c| {
            c.reply
                .as_ref()
                .is_some_and(|r| r.outcome == Outcome::Approved)
        })
        .count();
    assert!(
        approvals >= 2,
        "the design and the plan were approved: {calls:?}"
    );
    let design_path = runs[0]
        .inputs
        .brief
        .design_path
        .clone()
        .ok_or("no design path")?;
    let design = fs::read_to_string(work.join(&design_path))?;
    for call in calls.iter().filter(|c| c.ask.kind == AskKind::Question) {
        assert!(
            design.contains(&call.ask.question),
            "the design omits: {}",
            call.ask.question
        );
        let answer = &call.reply.as_ref().ok_or("no reply")?.answer;
        assert!(
            design.contains(answer.as_str()),
            "the design omits the answer {answer}"
        );
    }
    Ok(())
}

/// TU-05.6: the auto epic was sliced into a PR in the planning repo, approved by the decider and
/// merged by Loom; the plan is clean and the slicer's stories are in the store.
async fn assert_slicing(stores: &Stores, tmp: &Path) -> Res<()> {
    let auto = item(ItemKind::Epic, AUTO_EPIC, "sandbox", None);
    // From this run's records: GitHub still has the pull requests of earlier runs of the test.
    let prs = stores
        .runs
        .prs_of(PROJECT, ItemKind::Epic, AUTO_EPIC)
        .await?;
    assert_eq!(prs.len(), 1, "{prs:?}");
    assert_eq!(prs[0].repo, PLANNING_SLUG);
    let number = prs[0].number;
    let pr = gh_json(&[
        "pr",
        "view",
        &number.to_string(),
        "--repo",
        PLANNING_SLUG,
        "--json",
        "state,headRefName",
    ])?;
    assert_eq!(pr["state"], "MERGED");
    assert_eq!(pr["headRefName"], format!("loom/slice-{AUTO_EPIC}"));
    let slicing = stores
        .verdicts
        .slicing(PLANNING_SLUG, number)
        .await?
        .ok_or("the slicing PR has no recorded verdict")?;
    assert_eq!(slicing.verdict, SlicingVerdict::Approved);
    assert_ne!(slicing.commits.len(), 0, "Loom's merge was recorded");
    let planning = tmp.join("planning-main");
    clone(PLANNING_VAR, PLANNING_SLUG, "main", &planning).await?;
    let check = Command::new(env!("CARGO_BIN_EXE_loom"))
        .args(["plan", "check"])
        .arg(&planning)
        .output()?;
    assert!(
        check.status.success(),
        "{}",
        String::from_utf8_lossy(&check.stdout)
    );
    let sliced = stores
        .state
        .snapshot(PROJECT)
        .await?
        .into_iter()
        .filter(|s| s.item.kind == ItemKind::Story && s.item.epic.as_deref() == Some(AUTO_EPIC))
        .count();
    assert!(sliced >= 1, "the slicer's stories are in the state store");
    assert_eq!(
        history(stores, &auto).await?[..3],
        ["intake", "slicing", "active"]
    );
    Ok(())
}
