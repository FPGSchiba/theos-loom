//! The audit task (P06 §5.8): the nightly audit and the paused poll pause drifting components,
//! record compliance stories the state sync pushes, and clear the pause once the audit passes.

mod common;
#[expect(dead_code, reason = "each test binary uses part of the shared fixture")]
mod gate_fixture;
#[path = "../../loom-run/tests/support/private_remote.rs"]
mod private_remote;
#[path = "common/world.rs"]
mod world;
#[path = "common/world_ops.rs"]
mod world_ops;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use common::{BRANCH, TestError};
use gate_fixture::{APP_ID, Repo, facts};
use loom::audit_task::{AuditConfig, AuditTask, AuditTaskError, DriftOutcome};
use loom::gate_deps::{Deps, PgMergedStories};
use loom::state_sync::{BoxFuture, Clock, FlushOutcome, StateSync, SyncConfig, SystemClock};
use loom_core::component::{
    ComponentRef, ComponentStatus, PauseCause, PauseKind, RunPurpose, StoryKind, may_start,
};
use loom_core::state::{Actor, Cause, ItemKind, ItemRef, StoryState};
use loom_gate::audit::SecretScan;
use loom_gate::ports::{GithubError, GithubFacts, GithubReader, PullRequestFacts};
use loom_gate::repo::RepoId;
use loom_gate::testing::{FakeApprovals, FakeGithub, FakeRuns};
use loom_run::git_auth::GitAuth;
use loom_store::component::{ComplianceStory, ComponentStore, PauseChange, PauseRequest};
use loom_store::state::{MoveRequest, StateStore, Target};
use loom_store::testing::TestDb;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use world::World;

type TestResult = Result<(), TestError>;

const PROJECT: &str = "shop";
/// 1 December 2026, 00:00 UTC, in seconds since the epoch.
const DAY: u64 = 20_788 * 86_400;
/// How long a test waits in real time for the task to settle.
const PATIENCE: Duration = Duration::from_secs(120);

// ---------------------------------------------------------------------------------------------
// The clock: time moves only when the test moves it.

/// A clock whose time the test sets; a sleep ends once the time reaches its end. It records the
/// end of the latest sleep, so the test can tell when the task waits again.
struct ManualClock {
    now: watch::Sender<SystemTime>,
    waiting_until: watch::Sender<Option<SystemTime>>,
}

impl ManualClock {
    fn at(start: SystemTime) -> Arc<Self> {
        Arc::new(Self {
            now: watch::Sender::new(start),
            waiting_until: watch::Sender::new(None),
        })
    }

    fn set(&self, to: SystemTime) {
        self.now.send_replace(to);
    }

    fn advance(&self, by: Duration) {
        let to = *self.now.borrow() + by;
        self.set(to);
    }

    /// Waits until the task sleeps towards a time still to come: it has done all that is due.
    async fn settle(&self) -> TestResult {
        let mut waiting = self.waiting_until.subscribe();
        let now = *self.now.borrow();
        let idle = waiting.wait_for(|until| until.is_some_and(|u| u > now));
        tokio::time::timeout(PATIENCE, idle)
            .await
            .map_err(|_| "the audit task did not settle")?
            .map_err(|_| "the clock was dropped")?;
        Ok(())
    }
}

impl Clock for ManualClock {
    fn now(&self) -> SystemTime {
        *self.now.borrow()
    }

    fn sleep(&self, d: Duration) -> BoxFuture<'_, ()> {
        let until = self.now() + d;
        let mut now = self.now.subscribe();
        self.waiting_until.send_replace(Some(until));
        Box::pin(async move {
            // An error means the clock is gone: nothing will ever wake the sleep, so end it.
            let _ = now.wait_for(|t| *t >= until).await;
        })
    }
}

// ---------------------------------------------------------------------------------------------
// GitHub: per repository facts that the test changes.

#[derive(Default)]
struct Github {
    repos: Mutex<HashMap<String, Arc<FakeGithub>>>,
    /// How often each repository's facts were read: once per audit.
    reads: Mutex<HashMap<String, usize>>,
}

impl Github {
    /// How often the facts of `component`'s repository were read.
    fn reads(&self, component: &str) -> usize {
        self.reads
            .lock()
            .ok()
            .and_then(|r| r.get(&format!("{PROJECT}/{component}")).copied())
            .unwrap_or_default()
    }

    fn set(&self, component: &str, facts: GithubFacts) {
        self.answer(component, FakeGithub::with_facts(facts));
    }

    /// GitHub can't be reached for `component`'s repository.
    fn unreachable(&self, component: &str) {
        self.answer(
            component,
            FakeGithub::default().failing(GithubError::Transport {
                message: "down".into(),
            }),
        );
    }

    fn answer(&self, component: &str, fake: FakeGithub) {
        if let Ok(mut repos) = self.repos.lock() {
            repos.insert(format!("{PROJECT}/{component}"), Arc::new(fake));
        }
    }
}

impl GithubReader for Github {
    fn repo_facts<'a>(
        &'a self,
        repo: &'a RepoId,
        branch: &'a str,
        head_sha: &'a str,
    ) -> BoxFuture<'a, Result<GithubFacts, GithubError>> {
        if let Ok(mut reads) = self.reads.lock() {
            *reads.entry(repo.to_string()).or_default() += 1;
        }
        let fake = self
            .repos
            .lock()
            .ok()
            .and_then(|r| r.get(&repo.to_string()).cloned());
        Box::pin(async move {
            match fake {
                Some(fake) => fake.repo_facts(repo, branch, head_sha).await,
                None => Err(GithubError::Fake(format!("no facts for {repo}"))),
            }
        })
    }

    fn pull_request<'a>(
        &'a self,
        _repo: &'a RepoId,
        _number: u64,
    ) -> BoxFuture<'a, Result<PullRequestFacts, GithubError>> {
        Box::pin(async { Err(GithubError::Fake("no pull requests".into())) })
    }
}

/// The passing facts.
fn pass() -> Result<GithubFacts, TestError> {
    facts()
}

/// Branch protection drifted: no longer strict (R3).
fn protection_drift() -> Result<GithubFacts, TestError> {
    let mut f = facts()?;
    f.protection.strict = false;
    Ok(f)
}

/// A declared check has no run on the default branch head (R2).
fn check_drift() -> Result<GithubFacts, TestError> {
    let mut f = facts()?;
    f.check_runs.retain(|run| run.name != "web");
    Ok(f)
}

/// Both at once.
fn both_drift() -> Result<GithubFacts, TestError> {
    let mut f = check_drift()?;
    f.protection.strict = false;
    Ok(f)
}

// ---------------------------------------------------------------------------------------------
// The world: a planning remote with three components, a fixture repository and a Loom clone
// for each.

/// The components besides `web`, which the planning fixture has.
const EXTRA: [&str; 2] = ["prot", "chk"];

fn component_toml(id: &str) -> String {
    format!(
        "format = 1\n\n[component]\nid = \"{id}\"\nname = \"{id}\"\n\
         repo = \"git@example.com:{PROJECT}/{id}.git\"\ndefault_branch = \"main\"\n"
    )
}

struct Setup {
    db: TestDb,
    world: World,
    data: tempfile::TempDir,
    repos: BTreeMap<&'static str, Repo>,
    github: Arc<Github>,
    components: ComponentStore,
    states: StateStore,
    sync: StateSync,
    clock: Arc<ManualClock>,
    task: Arc<AuditTask>,
}

/// The planning remote: the fixture plus the components `prot` and `chk`, and the story whose
/// criteria the fixture repositories' tests tag (R4), in a backlog, where it has no parent.
fn planning() -> Result<World, TestError> {
    let world = World::new()?;
    let tomls: Vec<(String, String)> = EXTRA
        .iter()
        .map(|id| {
            (
                format!("components/{id}/component.toml"),
                component_toml(id),
            )
        })
        .collect();
    let traced = std::fs::read_to_string(
        gate_fixture::planning_root()
            .join("components/pass/initiative-editor/tickets/story-add-numbers.md"),
    )?
    .replace("parent: initiative-editor\n", "");
    let mut files: Vec<(&str, Option<&str>)> = tomls
        .iter()
        .map(|(p, t)| (p.as_str(), Some(t.as_str())))
        .collect();
    files.push((
        "components/web/backlog/story-add-numbers.md",
        Some(traced.as_str()),
    ));
    world.jann_pushes(&files)?;
    Ok(world)
}

/// Every component starts with `start`'s facts for it.
async fn setup(start: &[(&str, GithubFacts)]) -> Result<Setup, TestError> {
    let db = TestDb::create().await?;
    let world = planning()?;

    let data = tempfile::tempdir()?;
    let clones = data.path().join("clones");
    std::fs::create_dir_all(&clones)?;
    let mut repos = BTreeMap::new();
    for id in ["web", "prot", "chk"] {
        let repo = Repo::pass()?;
        // Loom's own clone, made as `Checkout::open_or_clone` makes it: its origin is the
        // component's URL, which git rewrites to the local fixture.
        let clone = clones.join(id);
        gate_fixture::git(
            &clones,
            &[
                "clone",
                "--bare",
                "-q",
                &repo.path.to_string_lossy(),
                &clone.to_string_lossy(),
            ],
        )?;
        let url = format!("git@example.com:{PROJECT}/{id}.git");
        gate_fixture::git(&clone, &["config", "remote.origin.url", &url])?;
        let rewrite = format!("url.{}.insteadOf", repo.path.to_string_lossy());
        gate_fixture::git(&clone, &["config", &rewrite, &url])?;
        repos.insert(id, repo);
    }
    let github = Arc::new(Github::default());
    for id in ["web", "prot", "chk"] {
        github.set(id, pass()?);
    }
    for (id, f) in start {
        github.set(id, f.clone());
    }

    let components = ComponentStore::new(db.pool().clone());
    let states = StateStore::new(db.pool().clone());
    let sync = StateSync::new(
        states.clone(),
        SyncConfig {
            project: PROJECT.into(),
            clone: world.sync.clone(),
            remote: "origin".into(),
            branch: BRANCH.into(),
            interval: Duration::ZERO,
        },
        Arc::new(SystemClock),
    )
    .with_components(components.clone());
    // Brings the sync's clone, which the task reads as the plan, up to Jann's push.
    sync.flush().await?;

    let clock = ManualClock::at(SystemTime::UNIX_EPOCH + Duration::from_secs(DAY + 2 * 3600));
    let task = Arc::new(task_of(
        &world,
        &data,
        &github,
        &components,
        &states,
        &clock,
        Tools::default(),
    ));
    Ok(Setup {
        db,
        world,
        data,
        repos,
        github,
        components,
        states,
        sync,
        clock,
        task,
    })
}

/// What a task runs gitleaks and git with.
struct Tools {
    secret_scan: SecretScan,
    git_auth: GitAuth,
}

impl Default for Tools {
    fn default() -> Self {
        Self {
            secret_scan: SecretScan::from_path(),
            git_auth: GitAuth::ambient(),
        }
    }
}

/// A task over the setup's world that works with `tools`.
fn task_of(
    world: &World,
    data: &tempfile::TempDir,
    github: &Arc<Github>,
    components: &ComponentStore,
    states: &StateStore,
    clock: &Arc<ManualClock>,
    tools: Tools,
) -> AuditTask {
    let deps = Deps {
        github: github.clone(),
        poster: Arc::new(FakeGithub::default()),
        runs: Arc::new(FakeRuns::none()),
        approvals: Arc::new(FakeApprovals::none()),
        merged: Arc::new(PgMergedStories::new(states.clone())),
        app_id: APP_ID,
        secret_scan: tools.secret_scan,
        git_auth: tools.git_auth,
        data_dir: data.path().to_path_buf(),
        clone_url: None,
    };
    AuditTask::new(
        loom::poll::PlanningClone::at(world.sync.clone()),
        deps,
        components.clone(),
        states.clone(),
        clock.clone(),
        AuditConfig::default(),
    )
}

impl Setup {
    /// A second task on the same world whose gitleaks is a program that does not exist.
    fn task_without_gitleaks(&self) -> AuditTask {
        self.task_with(Tools {
            secret_scan: SecretScan {
                gitleaks: PathBuf::from("no-such-gitleaks-binary"),
            },
            ..Tools::default()
        })
    }

    /// A second task on the same world that works with `tools`.
    fn task_with(&self, tools: Tools) -> AuditTask {
        task_of(
            &self.world,
            &self.data,
            &self.github,
            &self.components,
            &self.states,
            &self.clock,
            tools,
        )
    }

    /// Makes `id`'s repository private: Loom's clone of it reaches it only through a server that
    /// wants the token.
    fn make_private(&self, id: &str) -> TestResult {
        let path = &self.repos.get(id).ok_or("no such repo")?.path;
        let (root, name) = (path.parent().ok_or("no parent")?, path.file_name());
        let name = name.ok_or("no name")?.to_string_lossy();
        let server = private_remote::serve(root.to_owned())?;
        let clone = self.data.path().join("clones").join(id);
        let old = format!("url.{}.insteadOf", path.to_string_lossy());
        gate_fixture::git(&clone, &["config", "--unset", &old])?;
        let new = format!("url.{server}/{name}/.git.insteadOf");
        let url = format!("git@example.com:{PROJECT}/{id}.git");
        gate_fixture::git(&clone, &["config", &new, &url])?;
        Ok(())
    }

    /// The head the last finished audit of `id` recorded in Loom's clone, if any.
    fn audited_head(&self, id: &str) -> Result<String, TestError> {
        let clone = self.data.path().join("clones").join(id);
        gate_fixture::git(
            &clone,
            &[
                "for-each-ref",
                "--format=%(objectname)",
                "refs/loom/audited/",
            ],
        )
    }

    fn component(id: &str) -> ComponentRef {
        ComponentRef {
            project: PROJECT.into(),
            component: id.into(),
        }
    }

    async fn status(&self, id: &str) -> Result<ComponentStatus, TestError> {
        Ok(self.components.status(&Self::component(id)).await?)
    }

    async fn open(&self, id: &str) -> Result<Vec<ComplianceStory>, TestError> {
        Ok(self.components.open_stories(&Self::component(id)).await?)
    }

    /// The drift rules `id` is paused for; empty when it has no drift cause.
    async fn drift_rules(&self, id: &str) -> Result<BTreeSet<String>, TestError> {
        Ok(match self.status(id).await? {
            ComponentStatus::Active => BTreeSet::new(),
            ComponentStatus::Paused { causes } => causes
                .into_iter()
                .find_map(|c| match c {
                    PauseCause::Drift { rules } => Some(rules),
                    _ => None,
                })
                .unwrap_or_default(),
        })
    }

    /// A new commit on the default branch of `id`'s repository: the merge of a repair.
    fn new_head(&self, id: &str) -> TestResult {
        let repo = self.repos.get(id).ok_or("no such repo")?;
        gate_fixture::git(
            &repo.path,
            &["commit", "-q", "--allow-empty", "-m", "fix: restore"],
        )?;
        Ok(())
    }

    /// A new commit on the default branch of `id`'s repository whose `.loom/checks.toml` gives no
    /// check the role `secrets` (R10); returns the new head.
    fn drop_secrets_role(&self, id: &str) -> Result<String, TestError> {
        let repo = self.repos.get(id).ok_or("no such repo")?;
        let checks = std::fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(
            "../loom-gate/tests/fixtures/repos/overlays/r10-no-secrets-role/.loom/checks.toml",
        ))?;
        std::fs::write(repo.path.join(".loom/checks.toml"), checks)?;
        gate_fixture::git(
            &repo.path,
            &["commit", "-q", "-am", "chore: drop the secrets role"],
        )?;
        gate_fixture::git(&repo.path, &["rev-parse", "HEAD"])
    }

    /// A new commit on the default branch of `id`'s repository that holds a fake AWS access key,
    /// which gitleaks finds (R10).
    fn commit_secret(&self, id: &str) -> TestResult {
        let repo = self.repos.get(id).ok_or("no such repo")?;
        // Joined from pieces, so that no commit of this repository holds it.
        let key = ["AKIA", "QYLPMN5HHHFPZAM2"].concat();
        std::fs::create_dir_all(repo.path.join("config"))?;
        std::fs::write(
            repo.path.join("config/settings.txt"),
            format!("aws_access_key_id = \"{key}\"\n"),
        )?;
        gate_fixture::git(&repo.path, &["add", "config/settings.txt"])?;
        gate_fixture::git(&repo.path, &["commit", "-q", "-m", "chore: add settings"])?;
        Ok(())
    }

    /// How many pause events the store holds for `id`.
    async fn pause_events(&self, id: &str) -> Result<i64, TestError> {
        let (n,): (i64,) = sqlx::query_as(
            "select count(*) from component_events where project = $1 and component = $2",
        )
        .bind(PROJECT)
        .bind(id)
        .fetch_one(self.db.pool())
        .await?;
        Ok(n)
    }

    /// The head the last audit of `id` that could not judge every rule recorded, if any.
    fn unjudged_head(&self, id: &str) -> Result<String, TestError> {
        let clone = self.data.path().join("clones").join(id);
        gate_fixture::git(
            &clone,
            &[
                "for-each-ref",
                "--format=%(objectname)",
                "refs/loom/unjudged/",
            ],
        )
    }

    /// Moves the story `key` of `id` through `path` in P02's store.
    async fn move_story(&self, id: &str, key: &str, path: &[StoryState]) -> TestResult {
        for (n, to) in path.iter().enumerate() {
            self.states
                .apply(&MoveRequest {
                    item: ItemRef {
                        project: PROJECT.into(),
                        kind: ItemKind::Story,
                        key: key.into(),
                        component: id.into(),
                        epic: None,
                    },
                    to: Target::Story(*to),
                    actor: Actor::Loom,
                    cause: Cause::Scripted {
                        note: "test".into(),
                    },
                    idempotency_key: format!("{key}-{n}"),
                })
                .await?;
        }
        Ok(())
    }

    /// The text of `path` on the remote's `main`, if it is there.
    fn remote_file(&self, path: &str) -> Option<String> {
        self.world.show(path).ok()
    }

    /// `loom plan check` of the remote's `main`.
    fn plan_check(&self) -> Result<Vec<String>, TestError> {
        common::git(
            &self.world.jann,
            &["pull", "-q", "--ff-only", "origin", BRANCH],
        )?;
        let repo = loom_plan::read(&self.world.jann)?;
        Ok(loom_plan::check(&repo)
            .iter()
            .map(|f| format!("{f:?}"))
            .collect())
    }
}

const PROT_SETTINGS: &str = "components/prot/backlog/story-compliance-settings-1.md";
const PROT_FILES: &str = "components/prot/backlog/story-compliance-files-1.md";
const CHK_FILES: &str = "components/chk/backlog/story-compliance-files-1.md";
const CHK_SETTINGS: &str = "components/chk/backlog/story-compliance-settings-1.md";

fn has_line(text: &str, line: &str) -> bool {
    text.lines().any(|l| l.trim_end() == line)
}

// AC: TU-06.4
#[tokio::test]
async fn nightly_drift_pauses_and_pushes_stories_then_clears() -> TestResult {
    let s = setup(&[("prot", protection_drift()?), ("chk", check_drift()?)]).await?;
    let config = AuditConfig::default();
    let cancel = CancellationToken::new();
    let task = s.task.clone();
    let stop = cancel.clone();
    let running = tokio::spawn(async move { task.run(stop).await });

    // Before 03:00 nothing runs.
    s.clock.settle().await?;
    s.clock
        .set(SystemTime::UNIX_EPOCH + Duration::from_secs(DAY + 3 * 3600 - 1));
    s.clock.settle().await?;
    for id in ["web", "prot", "chk"] {
        assert_eq!(s.status(id).await?, ComponentStatus::Active, "{id}");
        assert!(s.open(id).await?.is_empty(), "{id}");
    }

    // At 03:00 the two drifting components are paused for drift.
    s.clock.advance(Duration::from_secs(1));
    s.clock.settle().await?;
    assert_eq!(s.status("web").await?, ComponentStatus::Active);
    assert_eq!(
        s.drift_rules("prot").await?,
        BTreeSet::from(["R3".to_owned()])
    );
    assert!(s.drift_rules("chk").await?.contains("R2"));
    assert!(!s.drift_rules("chk").await?.contains("R3"));
    for id in ["prot", "chk"] {
        let status = s.status(id).await?;
        assert!(!may_start(&status, RunPurpose::Other), "{id}");
        assert!(may_start(&status, RunPurpose::Compliance), "{id}");
    }

    // After a flush: one draft settings story and one ready files story, and the plan checks.
    let outcome = s.sync.flush().await?;
    assert!(
        matches!(outcome, FlushOutcome::Committed { .. }),
        "{outcome:?}"
    );
    let settings = s.remote_file(PROT_SETTINGS).ok_or("no settings story")?;
    assert!(has_line(&settings, "origin: compliance"), "{settings}");
    assert!(
        !settings.contains("\nloom:"),
        "a settings story is a draft: {settings}"
    );
    let files = s.remote_file(CHK_FILES).ok_or("no files story")?;
    assert!(has_line(&files, "origin: compliance"), "{files}");
    assert!(has_line(&files, "loom: ready"), "{files}");
    assert!(s.remote_file(PROT_FILES).is_none());
    assert!(s.remote_file(CHK_SETTINGS).is_none());
    let findings = s.plan_check()?;
    assert!(findings.is_empty(), "{findings:#?}");
    let first: Vec<i64> = [s.open("prot").await?, s.open("chk").await?]
        .concat()
        .iter()
        .map(|story| story.id)
        .collect();
    assert_eq!(first.len(), 2);

    // A second night pushes nothing new.
    let base = s.world.head()?;
    s.clock.advance(Duration::from_hours(24));
    s.clock.settle().await?;
    assert_eq!(s.sync.flush().await?, FlushOutcome::Unchanged);
    assert_eq!(s.world.paths_since(&base, "loom")?, Vec::<String>::new());
    let again: Vec<i64> = [s.open("prot").await?, s.open("chk").await?]
        .concat()
        .iter()
        .map(|story| story.id)
        .collect();
    assert_eq!(again, first);

    // Repaired and merged: within one paused poll the pauses clear and the stories are dropped.
    s.github.set("prot", pass()?);
    s.github.set("chk", pass()?);
    s.new_head("prot")?;
    s.new_head("chk")?;
    s.clock.advance(config.paused_poll);
    s.clock.settle().await?;
    for id in ["prot", "chk"] {
        assert_eq!(s.status(id).await?, ComponentStatus::Active, "{id}");
        assert!(s.open(id).await?.is_empty(), "{id}");
        assert!(may_start(&s.status(id).await?, RunPurpose::Other), "{id}");
    }
    s.sync.flush().await?;
    let settings = s.remote_file(PROT_SETTINGS).ok_or("no settings story")?;
    assert!(has_line(&settings, "status: dropped"), "{settings}");
    let files = s.remote_file(CHK_FILES).ok_or("no files story")?;
    assert!(has_line(&files, "status: dropped"), "{files}");

    cancel.cancel();
    running.await??;
    Ok(())
}

// AC: TU-06.4
#[tokio::test]
async fn merged_story_with_audit_still_failing_opens_a_new_one() -> TestResult {
    let s = setup(&[("chk", check_drift()?)]).await?;
    let first = s.task.audit_component("chk").await?;
    assert!(
        matches!(&first, DriftOutcome::Drift { opened, .. } if opened == &[StoryKind::Files]),
        "{first:?}"
    );
    s.sync.flush().await?;
    let story = s.open("chk").await?.pop().ok_or("no story")?;
    s.move_story(
        "chk",
        &story.key,
        &[
            StoryState::Queued,
            StoryState::Refining,
            StoryState::Refined,
            StoryState::Implementing,
            StoryState::InReview,
            StoryState::Merged,
        ],
    )
    .await?;

    // The story's PR merged, yet the audit still fails: it is closed and a new one is opened.
    let second = s.task.audit_component("chk").await?;
    assert!(
        matches!(&second, DriftOutcome::Drift { opened, .. } if opened == &[StoryKind::Files]),
        "{second:?}"
    );
    let open = s.open("chk").await?;
    assert_eq!(open.len(), 1);
    assert_ne!(open[0].key, story.key);
    s.sync.flush().await?;
    let pushed = s
        .remote_file("components/chk/backlog/story-compliance-files-2.md")
        .ok_or("no second story")?;
    assert!(
        has_line(&pushed, &format!("key: {}", open[0].key)),
        "{pushed}"
    );
    let old = s.remote_file(CHK_FILES).ok_or("no first story")?;
    assert!(!has_line(&old, "status: dropped"), "{old}");
    Ok(())
}

// AC: TU-06.4
#[tokio::test]
async fn passed_audit_leaves_a_files_story_with_a_run_under_way() -> TestResult {
    let s = setup(&[("web", check_drift()?), ("chk", check_drift()?)]).await?;
    for id in ["web", "chk"] {
        s.task.audit_component(id).await?;
    }
    s.sync.flush().await?;
    let untouched = s.open("web").await?.pop().ok_or("no web story")?;
    let running = s.open("chk").await?.pop().ok_or("no chk story")?;
    s.move_story("web", &untouched.key, &[StoryState::Queued])
        .await?;
    s.move_story(
        "chk",
        &running.key,
        &[StoryState::Queued, StoryState::Refining],
    )
    .await?;

    s.github.set("web", pass()?);
    s.github.set("chk", pass()?);
    let web = s.task.audit_component("web").await?;
    let chk = s.task.audit_component("chk").await?;

    assert_eq!(
        web,
        DriftOutcome::Passed {
            cleared: true,
            dropped: 1
        }
    );
    assert_eq!(
        chk,
        DriftOutcome::Passed {
            cleared: true,
            dropped: 0
        }
    );
    assert_eq!(s.open("web").await?, Vec::<ComplianceStory>::new());
    assert_eq!(s.open("chk").await?.len(), 1);
    s.sync.flush().await?;
    let web_path = "components/web/backlog/story-compliance-files-1.md";
    let dropped = s.remote_file(web_path).ok_or("no web story")?;
    assert!(has_line(&dropped, "status: dropped"), "{dropped}");
    let left = s.remote_file(CHK_FILES).ok_or("no chk story")?;
    assert!(!has_line(&left, "status: dropped"), "{left}");
    Ok(())
}

// AC: TU-06.4
#[tokio::test]
async fn stories_of_one_audit_and_unpushed_stories_get_distinct_keys() -> TestResult {
    let s = setup(&[("prot", both_drift()?), ("chk", check_drift()?)]).await?;

    // Two stories in one audit.
    let prot = s.task.audit_component("prot").await?;
    assert!(
        matches!(&prot, DriftOutcome::Drift { opened, .. } if opened.len() == 2),
        "{prot:?}"
    );
    let keys: BTreeSet<String> = s.open("prot").await?.into_iter().map(|x| x.key).collect();
    assert_eq!(
        keys,
        BTreeSet::from(["PROT-1".to_owned(), "PROT-2".to_owned()])
    );

    // A story recorded and not pushed yet holds its key against the next audit's.
    s.task.audit_component("chk").await?;
    s.github.set("chk", both_drift()?);
    s.task.audit_component("chk").await?;
    let keys: BTreeSet<String> = s.open("chk").await?.into_iter().map(|x| x.key).collect();
    assert_eq!(
        keys,
        BTreeSet::from(["CHK-1".to_owned(), "CHK-2".to_owned()])
    );
    // A later audit that fails differently updates the one pause's rules (R-l).
    assert_eq!(
        s.drift_rules("chk").await?,
        BTreeSet::from(["R2".to_owned(), "R3".to_owned()])
    );
    Ok(())
}

// AC: TU-06.4
#[tokio::test]
async fn auditing_one_head_again_changes_nothing() -> TestResult {
    let s = setup(&[("prot", both_drift()?)]).await?;
    s.task.audit_component("prot").await?;
    let status = s.status("prot").await?;
    let stories = s.open("prot").await?;

    // As after a restart: the same head is audited again.
    let again = s.task.audit_component("prot").await?;

    assert!(
        matches!(&again, DriftOutcome::Drift { opened, .. } if opened.is_empty()),
        "{again:?}"
    );
    assert_eq!(s.status("prot").await?, status);
    assert_eq!(s.open("prot").await?, stories);
    Ok(())
}

// AC: TU-06.4
#[tokio::test]
async fn settings_repaired_without_a_new_head_clear_and_drift_again() -> TestResult {
    let s = setup(&[("prot", protection_drift()?)]).await?;
    s.task.audit_component("prot").await?;
    assert_eq!(
        s.drift_rules("prot").await?,
        BTreeSet::from(["R3".to_owned()])
    );

    // Jann fixes the setting in GitHub: no commit, the same head.
    s.github.set("prot", pass()?);
    let passed = s.task.audit_component("prot").await?;
    assert!(
        matches!(passed, DriftOutcome::Passed { cleared: true, .. }),
        "{passed:?}"
    );
    assert_eq!(s.status("prot").await?, ComponentStatus::Active);

    // And it drifts again, still at the same head: paused again.
    s.github.set("prot", protection_drift()?);
    s.task.audit_component("prot").await?;
    assert_eq!(
        s.drift_rules("prot").await?,
        BTreeSet::from(["R3".to_owned()])
    );
    Ok(())
}

// AC: TU-06.4
#[tokio::test]
async fn a_merge_fetched_without_a_finished_audit_is_still_audited() -> TestResult {
    let s = setup(&[("chk", check_drift()?)]).await?;
    let config = AuditConfig::default();
    let cancel = CancellationToken::new();
    let task = s.task.clone();
    let stop = cancel.clone();
    let running = tokio::spawn(async move { task.run(stop).await });
    s.clock.settle().await?;
    s.clock
        .set(SystemTime::UNIX_EPOCH + Duration::from_secs(DAY + 3 * 3600));
    s.clock.settle().await?;
    assert!(s.drift_rules("chk").await?.contains("R2"));

    // The repair is merged, but GitHub can't be read: the audit fetches the new head into Loom's
    // clone and then fails.
    s.new_head("chk")?;
    s.github.unreachable("chk");
    s.clock.advance(config.paused_poll);
    s.clock.settle().await?;
    assert!(s.drift_rules("chk").await?.contains("R2"));

    // Once GitHub answers, the next poll still sees a head that no audit finished on.
    s.github.set("chk", pass()?);
    s.clock.advance(config.paused_poll);
    s.clock.settle().await?;
    assert_eq!(s.status("chk").await?, ComponentStatus::Active);

    cancel.cancel();
    running.await??;
    Ok(())
}

// AC: TU-06.4
#[tokio::test]
async fn an_audit_that_cannot_run_gitleaks_changes_nothing() -> TestResult {
    let s = setup(&[("chk", check_drift()?)]).await?;
    // A real violation, judged with gitleaks running, still pauses.
    let drift = s.task.audit_component("chk").await?;
    assert!(matches!(drift, DriftOutcome::Drift { .. }), "{drift:?}");
    let stories = s.open("chk").await?;
    assert_eq!(stories.len(), 1);
    let audited = s.audited_head("chk")?;

    // gitleaks is gone: the repair of R2 is in, but R10 can't be judged.
    let broken = s.task_without_gitleaks();
    s.github.set("chk", pass()?);
    s.new_head("chk")?;
    let error = broken.audit_component("chk").await;
    assert!(
        matches!(&error, Err(AuditTaskError::Unjudged { rules, .. }) if rules == &["R10".to_owned()]),
        "{error:?}"
    );
    assert!(
        s.drift_rules("chk").await?.contains("R2"),
        "the pause stays"
    );
    assert_eq!(s.open("chk").await?, stories, "no story is closed");
    assert_eq!(s.audited_head("chk")?, audited, "the head stays new");

    // A passing component is not paused, and no story is opened, for a scan that did not run.
    let error = broken.audit_component("web").await;
    assert!(
        matches!(&error, Err(AuditTaskError::Unjudged { .. })),
        "{error:?}"
    );
    assert_eq!(s.status("web").await?, ComponentStatus::Active);
    assert_eq!(s.open("web").await?, Vec::<ComplianceStory>::new());
    assert_eq!(s.audited_head("web")?, "");

    // With gitleaks back, the same head is audited and passes.
    let passed = s.task.audit_component("chk").await?;
    assert!(
        matches!(passed, DriftOutcome::Passed { cleared: true, .. }),
        "{passed:?}"
    );
    Ok(())
}

// AC: TU-06.4
#[tokio::test]
async fn a_judged_failure_pauses_even_when_another_rule_is_unjudged() -> TestResult {
    let s = setup(&[("prot", protection_drift()?), ("chk", check_drift()?)]).await?;
    let broken = s.task_without_gitleaks();

    // R3 and R2 drift while R10 can't be judged: the judged failures still pause, with a story.
    for (id, rule) in [("prot", "R3"), ("chk", "R2")] {
        let error = broken.audit_component(id).await;
        assert!(
            matches!(&error, Err(AuditTaskError::Unjudged { rules, drift, .. })
                if rules == &["R10".to_owned()] && drift.contains(rule)),
            "{id}: {error:?}"
        );
        let message = error.err().map(|e| e.to_string()).unwrap_or_default();
        assert!(
            message.contains("could not judge R10")
                && message.contains(&format!("paused for drift on {rule}")),
            "{message}"
        );
        let rules = s.drift_rules(id).await?;
        assert!(rules.contains(rule), "{id}: {rules:?}");
        assert!(
            !rules.contains("R10"),
            "{id}: an unjudged rule is no cause: {rules:?}"
        );
        assert_eq!(s.open(id).await?.len(), 1, "{id}");
        // The head stays unaudited: the audit did not judge every rule.
        assert_eq!(s.audited_head(id)?, "", "{id}");
    }
    s.sync.flush().await?;
    let settings = s.remote_file(PROT_SETTINGS).ok_or("no settings story")?;
    let files = s.remote_file(CHK_FILES).ok_or("no files story")?;
    for story in [&settings, &files] {
        assert!(
            !story.contains("R10"),
            "an unjudged rule is in the story: {story}"
        );
        assert!(!story.contains("gitleaks"), "{story}");
    }
    assert!(settings.contains("R3"), "{settings}");
    assert!(files.contains("R2"), "{files}");

    // Repaired while R10 is still unjudged: nothing is cleared or closed.
    s.github.set("prot", pass()?);
    let error = broken.audit_component("prot").await;
    assert!(
        matches!(&error, Err(AuditTaskError::Unjudged { drift, .. }) if drift.is_empty()),
        "{error:?}"
    );
    let message = error.err().map(|e| e.to_string()).unwrap_or_default();
    assert!(!message.contains("paused for drift"), "{message}");
    assert!(
        s.drift_rules("prot").await?.contains("R3"),
        "the pause stays"
    );
    assert_eq!(s.open("prot").await?.len(), 1, "the story stays");
    Ok(())
}

// AC: TU-06.4
#[tokio::test]
async fn a_drift_rule_that_cannot_be_judged_stays_in_the_pause() -> TestResult {
    let s = setup(&[("chk", check_drift()?)]).await?;
    s.commit_secret("chk")?;
    s.task.audit_component("chk").await?;
    let both = BTreeSet::from(["R10".to_owned(), "R2".to_owned()]);
    assert_eq!(s.drift_rules("chk").await?, both);
    let events = s.pause_events("chk").await?;

    // gitleaks breaks while R2 still fails: R10 was not judged repaired, so it stays a cause.
    let broken = s.task_without_gitleaks();
    s.new_head("chk")?;
    let error = broken.audit_component("chk").await;
    assert!(
        matches!(&error, Err(AuditTaskError::Unjudged { rules, drift, .. })
            if rules == &["R10".to_owned()] && drift == &BTreeSet::from(["R2".to_owned()])),
        "{error:?}"
    );
    assert_eq!(s.drift_rules("chk").await?, both);
    assert_eq!(s.pause_events("chk").await?, events, "a new pause event");
    Ok(())
}

// AC: TU-06.4
#[tokio::test]
async fn a_judged_violation_pauses_even_when_its_own_rule_also_met_an_error() -> TestResult {
    let s = setup(&[]).await?;
    let head = s.drop_secrets_role("chk")?;
    let broken = s.task_without_gitleaks();

    // R10 finds the missing role (judged) and can't run gitleaks (an error): the violation
    // pauses the component with an R10 story.
    let error = broken.audit_component("chk").await;
    assert!(
        matches!(&error, Err(AuditTaskError::Unjudged { rules, drift, reasons, .. })
            if rules == &["R10".to_owned()]
                && drift.contains("R10")
                && reasons.iter().all(|r| r.contains("gitleaks"))),
        "{error:?}"
    );
    assert!(s.drift_rules("chk").await?.contains("R10"));
    let open = s.open("chk").await?;
    assert_eq!(open.len(), 1, "{open:?}");
    assert_eq!(open[0].rules, BTreeSet::from(["R10".to_owned()]));
    // Something could not be judged: the head is not audited, only recorded as unjudged.
    assert_eq!(s.audited_head("chk")?, "");
    assert_eq!(s.unjudged_head("chk")?, head);

    s.sync.flush().await?;
    let story = s.remote_file(CHK_FILES).ok_or("no files story")?;
    assert!(story.contains("R10 Secrets"), "{story}");
    assert!(story.contains("roles = [\"secrets\"]"), "{story}");
    assert!(
        !story.contains("no-such-gitleaks-binary"),
        "an error is in the story: {story}"
    );
    Ok(())
}

// AC: TU-06.4
#[tokio::test]
async fn the_paused_poll_leaves_a_head_found_unjudged_to_the_nightly_audit() -> TestResult {
    let s = setup(&[("chk", check_drift()?)]).await?;
    s.task.audit_component("chk").await?;
    assert!(s.drift_rules("chk").await?.contains("R2"));
    let config = AuditConfig::default();
    let broken = Arc::new(s.task_without_gitleaks());
    let cancel = CancellationToken::new();
    let task = broken.clone();
    let stop = cancel.clone();
    let running = tokio::spawn(async move { task.run(stop).await });
    s.clock.settle().await?;

    // A merge: the next poll audits it, and R10 can't be judged.
    s.new_head("chk")?;
    let before = s.github.reads("chk");
    s.clock.advance(config.paused_poll);
    s.clock.settle().await?;
    let audited = s.github.reads("chk");
    assert!(audited > before, "the new head was not audited");

    // The same head again: the poll does not audit it a second time.
    s.clock.advance(config.paused_poll);
    s.clock.settle().await?;
    assert_eq!(
        s.github.reads("chk"),
        audited,
        "an unjudged head was audited again"
    );

    // A newer head is audited by the poll again.
    s.new_head("chk")?;
    s.clock.advance(config.paused_poll);
    s.clock.settle().await?;
    let newer = s.github.reads("chk");
    assert!(newer > audited, "the newer head was not audited");

    // The nightly audit audits every component, an unjudged head too.
    s.clock
        .set(SystemTime::UNIX_EPOCH + Duration::from_secs(DAY + 3 * 3600));
    s.clock.settle().await?;
    assert!(
        s.github.reads("chk") > newer,
        "the nightly audit skipped it"
    );

    cancel.cancel();
    running.await??;
    Ok(())
}

impl Setup {
    /// Applies `change` to `id` in the store.
    async fn change(&self, id: &str, change: PauseChange, key: &str) -> TestResult {
        self.components
            .change(&PauseRequest {
                component: Self::component(id),
                change,
                actor: Actor::Jann,
                idempotency_key: key.into(),
            })
            .await?;
        Ok(())
    }
}

// AC: TU-06.4
#[tokio::test]
async fn the_loop_logs_what_it_cannot_do_and_goes_on() -> TestResult {
    // A subscriber, so that what the loop logs is also rendered.
    let subscriber = tracing_subscriber::fmt().with_test_writer().finish();
    let _log = tracing::subscriber::set_default(subscriber);
    let s = setup(&[("chk", check_drift()?)]).await?;
    s.task.audit_component("chk").await?;
    // `web` is paused by Jann only, `prot` was paused and is active again, and `ghost` drifts
    // but is in no plan.
    s.change("web", PauseChange::Pause(PauseCause::Jann), "w")
        .await?;
    s.change("prot", PauseChange::Pause(PauseCause::Jann), "p1")
        .await?;
    s.change("prot", PauseChange::Clear(PauseKind::Jann), "p2")
        .await?;
    let ghost = PauseCause::Drift {
        rules: BTreeSet::from(["R1".to_owned()]),
    };
    s.change("ghost", PauseChange::Pause(ghost), "g").await?;
    // `chk`'s remote no longer has its default branch.
    let chk = s.repos.get("chk").ok_or("no chk")?;
    gate_fixture::git(&chk.path, &["branch", "-m", "main", "trunk"])?;

    let config = AuditConfig::default();
    let cancel = CancellationToken::new();
    let task = s.task.clone();
    let stop = cancel.clone();
    let running = tokio::spawn(async move { task.run(stop).await });
    s.clock.settle().await?;
    let reads = s.github.reads("chk");
    s.clock.advance(config.paused_poll);
    s.clock.settle().await?;
    assert_eq!(s.github.reads("chk"), reads, "no head, no audit");
    assert!(s.drift_rules("chk").await?.contains("R2"));
    assert!(s.drift_rules("ghost").await?.contains("R1"));
    assert_eq!(
        s.status("web").await?,
        ComponentStatus::Active.with(PauseCause::Jann)
    );
    assert_eq!(s.status("prot").await?, ComponentStatus::Active);

    // The plan's `loom.toml` no longer parses: no project, so nothing can be audited.
    let loom_toml = s.world.sync.join("loom.toml");
    std::fs::write(&loom_toml, "this is [[ not toml\n")?;
    let error = s.task.audit_component("web").await;
    assert!(
        matches!(&error, Err(AuditTaskError::NoProject { .. })),
        "{error:?}"
    );
    let error = s.task.run(CancellationToken::new()).await;
    assert!(
        matches!(&error, Err(AuditTaskError::NoProject { .. })),
        "{error:?}"
    );
    s.clock.advance(config.paused_poll);
    s.clock.settle().await?;

    // No planning repo at all at night: the nightly audit is skipped and the loop goes on.
    std::fs::remove_file(&loom_toml)?;
    s.clock
        .set(SystemTime::UNIX_EPOCH + Duration::from_secs(DAY + 3 * 3600));
    s.clock.settle().await?;
    assert!(s.drift_rules("chk").await?.contains("R2"));
    assert!(!running.is_finished(), "the loop stopped");

    cancel.cancel();
    running.await??;
    Ok(())
}

// AC: TU-06.4
#[tokio::test]
async fn a_story_jann_dropped_in_the_plan_is_closed_as_final() -> TestResult {
    let s = setup(&[("chk", check_drift()?)]).await?;
    s.task.audit_component("chk").await?;
    s.sync.flush().await?;
    let story = s.remote_file(CHK_FILES).ok_or("no files story")?;
    let dropped = story.replacen(
        "origin: compliance\n",
        "origin: compliance\nstatus: dropped\n",
        1,
    );
    assert_ne!(dropped, story);
    s.world.jann_pushes(&[(CHK_FILES, Some(&dropped))])?;
    // The sync brings Jann's push into the clone the task reads as the plan.
    s.sync.flush().await?;

    s.github.set("chk", pass()?);
    let passed = s.task.audit_component("chk").await?;

    // A final story is closed as such: nothing is left for the state sync to drop.
    assert_eq!(
        passed,
        DriftOutcome::Passed {
            cleared: true,
            dropped: 0
        }
    );
    assert_eq!(s.open("chk").await?, Vec::<ComplianceStory>::new());
    assert_eq!(
        s.components.to_drop(PROJECT).await?,
        Vec::<ComplianceStory>::new()
    );
    Ok(())
}

// A component may be a private repository: the audit signs in to it as the runs do.
// AC: TU-06.4
#[tokio::test(flavor = "multi_thread")]
async fn a_private_component_is_audited_and_polled_with_the_components_token() -> TestResult {
    let s = setup(&[("chk", check_drift()?)]).await?;
    s.make_private("chk")?;
    let refused = s.task.audit_component("chk").await;
    assert!(
        refused.is_err(),
        "the repository is not private: {refused:?}"
    );

    let task = Arc::new(s.task_with(Tools {
        git_auth: private_remote::token(),
        ..Tools::default()
    }));
    task.audit_component("chk").await?;
    assert!(s.drift_rules("chk").await?.contains("R2"));

    // The poll of a paused component asks the same remote for its head.
    let cancel = CancellationToken::new();
    let (running, stop) = (task.clone(), cancel.clone());
    let running = tokio::spawn(async move { running.run(stop).await });
    s.clock.settle().await?;
    let before = s.github.reads("chk");
    s.new_head("chk")?;
    s.clock.advance(AuditConfig::default().paused_poll);
    s.clock.settle().await?;
    assert!(
        s.github.reads("chk") > before,
        "the new head was not audited"
    );
    cancel.cancel();
    running.await??;
    let config = std::fs::read_to_string(s.data.path().join("clones/chk/config"))?;
    assert!(!config.contains(private_remote::TOKEN), "{config}");
    Ok(())
}
