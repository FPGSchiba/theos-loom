//! What one run is started with (spec §5.4 step 1): the `RunSpec`, and where the run's files are
//! for the host and for the worker.
//!
//! In a container the worker sees the brief at `/loom/brief.json`, the socket at
//! `/loom/decider.sock`, the planning copy at `/plan` and its clone at `/work` ([`Placement::Container`]).
//! The local launcher has no container, so the worker reads the host paths ([`Placement::Host`]).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use loom_core::kit::{ENV_BRIEF, ENV_ROLE, PLAN_ROOT, WORKER_DISALLOWED_TOOLS};
use loom_run::config::{Mount, RunSpec};
use serde_json::json;

use loom_run::check::DEFAULT_MAX_DOCUMENT_BYTES;

use super::RunPlan;

/// Where the worker finds the files of its run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Placement {
    /// In a container: the fixed paths of the image contract (spec R-t).
    #[default]
    Container,
    /// On this machine, for the local launcher: the host paths.
    Host,
}

/// How a run is built, besides what its plan says.
#[derive(Debug, Clone)]
pub struct Settings {
    /// The `loom` binary the worker starts as `loom kit decider`.
    pub loom_program: String,
    /// Where the worker finds the files of its run.
    pub placement: Placement,
    /// The most bytes of a document the shim sends with an approval (`--max-document-bytes`).
    pub max_document_bytes: u64,
}

impl Default for Settings {
    /// The image's `loom`, in a container.
    fn default() -> Self {
        Self {
            loom_program: "/usr/local/bin/loom".to_owned(),
            placement: Placement::Container,
            max_document_bytes: DEFAULT_MAX_DOCUMENT_BYTES,
        }
    }
}

/// The variable that tells a worker on the host where the socket is ([`Placement::Host`]).
pub const ENV_SOCKET: &str = "LOOM_DECIDER_SOCKET";
/// The variable that tells a worker on the host where its ask-decider log is ([`Placement::Host`]).
pub const ENV_LOG: &str = "LOOM_DECIDER_LOG";

const CONTAINER_BRIEF: &str = "/loom/brief.json";
const CONTAINER_SOCKET: &str = "/loom/decider.sock";
const CONTAINER_WORK: &str = "/work";
/// The ask-decider log, relative to the clone.
const LOG_IN_CLONE: &str = ".git/loom/ask-decider.jsonl";

/// The prompt of a run: its role and its item's key, and nothing else (TU-05.5).
pub(super) fn prompt(plan: &RunPlan) -> String {
    format!("Your role: {}. Your item: {}.", plan.role, plan.item.key)
}

/// The `RunSpec` of a run. The files that carry the run's id (brief, socket, planning copy) are
/// added to the launch when the run's id is known ([`super::prepare`]).
pub(super) fn run_spec(plan: &RunPlan, settings: &Settings) -> RunSpec {
    RunSpec {
        story_key: plan.item.key.clone(),
        repo_url: plan.repo_url.clone(),
        repo_slug: plan.repo_slug.clone(),
        // A slicer clones the planning repository, not a component's.
        component: (plan.role != loom_core::kit::Role::Slicer).then(|| plan.item.component.clone()),
        story_branch: plan.branch.clone(),
        default_branch: plan.default_branch.clone(),
        kit: plan.kit.clone(),
        kit_slug: plan.kit_slug.clone(),
        prompt: prompt(plan),
        model: plan.model.clone(),
        extra_args: vec![
            "--disallowedTools".to_owned(),
            WORKER_DISALLOWED_TOOLS.join(","),
            "--mcp-config".to_owned(),
            mcp_config(settings),
        ],
        caps: plan.caps,
        env: BTreeMap::from([(ENV_ROLE.to_owned(), plan.role.to_string())]),
        mounts: Vec::new(),
    }
}

/// The `--mcp-config` text: the server `loom`, which is `loom kit decider` (spec R-a).
///
/// In a container the paths are fixed. On the host they hold the run's id, which is not known
/// yet, so the config names the variables that [`Layout::vars`] sets, as the CLI's config
/// expansion reads `${VAR}`.
fn mcp_config(settings: &Settings) -> String {
    let (socket, log) = match settings.placement {
        Placement::Container => (
            CONTAINER_SOCKET.to_owned(),
            format!("{CONTAINER_WORK}/{LOG_IN_CLONE}"),
        ),
        Placement::Host => (format!("${{{ENV_SOCKET}}}"), format!("${{{ENV_LOG}}}")),
    };
    json!({"mcpServers": {"loom": {
        "command": settings.loom_program,
        "args": [
            "kit", "decider", "--socket", socket, "--log", log,
            "--max-document-bytes", settings.max_document_bytes.to_string(),
        ],
    }}})
    .to_string()
}

/// The files of one run, as the host and as the worker see them.
#[derive(Debug, Clone)]
pub(super) struct Layout {
    placement: Placement,
    /// The brief on the host.
    pub brief_host: PathBuf,
    /// The socket on the host.
    pub socket_host: PathBuf,
    /// The planning copy on the host.
    pub plan_host: PathBuf,
    /// The brief as the worker sees it.
    pub brief_seen: String,
    /// The socket as the worker sees it.
    pub socket_seen: String,
    /// The planning copy as the worker sees it.
    pub plan_seen: String,
    /// The clone as the worker sees it.
    pub work_seen: String,
    /// The ask-decider log as the worker sees it.
    pub log_seen: String,
}

impl Layout {
    /// The layout of the run whose directory is `run_dir` and whose clone is `work`.
    pub(super) fn new(placement: Placement, run_dir: &Path, work: &Path) -> Self {
        let brief_host = run_dir.join("brief.json");
        let socket_host = run_dir.join("decider.sock");
        let plan_host = run_dir.join("plan");
        let shown = |path: &Path| path.display().to_string();
        match placement {
            Placement::Container => Self {
                placement,
                brief_seen: CONTAINER_BRIEF.to_owned(),
                socket_seen: CONTAINER_SOCKET.to_owned(),
                plan_seen: PLAN_ROOT.to_owned(),
                work_seen: CONTAINER_WORK.to_owned(),
                log_seen: format!("{CONTAINER_WORK}/{LOG_IN_CLONE}"),
                brief_host,
                socket_host,
                plan_host,
            },
            Placement::Host => Self {
                placement,
                brief_seen: shown(&brief_host),
                socket_seen: shown(&socket_host),
                plan_seen: shown(&plan_host),
                work_seen: shown(work),
                log_seen: shown(&work.join(LOG_IN_CLONE)),
                brief_host,
                socket_host,
                plan_host,
            },
        }
    }

    /// The read-only mounts of the run; a slicer has no planning copy, its clone is the repo.
    pub(super) fn mounts(&self, planning_copy: bool) -> Vec<Mount> {
        let mut mounts = vec![
            Mount {
                host: self.brief_host.clone(),
                container: CONTAINER_BRIEF.to_owned(),
            },
            Mount {
                host: self.socket_host.clone(),
                container: CONTAINER_SOCKET.to_owned(),
            },
        ];
        if planning_copy {
            mounts.push(Mount {
                host: self.plan_host.clone(),
                container: PLAN_ROOT.to_owned(),
            });
        }
        mounts
    }

    /// The variables the worker is started with besides the spec's: where its brief is, and on the
    /// host where its socket and log are.
    pub(super) fn vars(&self) -> BTreeMap<String, String> {
        let mut vars = BTreeMap::from([(ENV_BRIEF.to_owned(), self.brief_seen.clone())]);
        if self.placement == Placement::Host {
            vars.insert(ENV_SOCKET.to_owned(), self.socket_seen.clone());
            vars.insert(ENV_LOG.to_owned(), self.log_seen.clone());
        }
        vars
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout(placement: Placement) -> Layout {
        Layout::new(
            placement,
            Path::new("/d/runs/r"),
            Path::new("/d/runs/r/work"),
        )
    }

    #[test]
    fn a_container_sees_the_fixed_paths() {
        let layout = layout(Placement::Container);
        assert_eq!(layout.brief_seen, "/loom/brief.json");
        assert_eq!(layout.socket_seen, "/loom/decider.sock");
        assert_eq!(layout.plan_seen, "/plan");
        assert_eq!(layout.log_seen, "/work/.git/loom/ask-decider.jsonl");
        assert_eq!(layout.vars().len(), 1);
        let hosts: Vec<_> = layout
            .mounts(true)
            .into_iter()
            .map(|m| m.container)
            .collect();
        assert_eq!(hosts, ["/loom/brief.json", "/loom/decider.sock", "/plan"]);
        assert_eq!(layout.mounts(false).len(), 2);
    }

    #[test]
    fn the_host_sees_the_host_paths_and_the_socket_variables() {
        let layout = layout(Placement::Host);
        assert_eq!(layout.plan_seen, "/d/runs/r/plan");
        assert_eq!(layout.work_seen, "/d/runs/r/work");
        let vars = layout.vars();
        assert_eq!(vars[ENV_SOCKET], "/d/runs/r/decider.sock");
        assert_eq!(vars[ENV_LOG], "/d/runs/r/work/.git/loom/ask-decider.jsonl");
        assert_eq!(vars[ENV_BRIEF], "/d/runs/r/brief.json");
    }

    fn settings(placement: Placement) -> Settings {
        Settings {
            loom_program: "loom".to_owned(),
            placement,
            max_document_bytes: DEFAULT_MAX_DOCUMENT_BYTES,
        }
    }

    #[test]
    fn the_mcp_config_names_loom_kit_decider() {
        let container: serde_json::Value =
            serde_json::from_str(&mcp_config(&settings(Placement::Container))).expect("json");
        let server = &container["mcpServers"]["loom"];
        assert_eq!(server["command"], "loom");
        assert_eq!(server["args"][0], "kit");
        assert_eq!(server["args"][3], "/loom/decider.sock");
        assert_eq!(server["args"][7], DEFAULT_MAX_DOCUMENT_BYTES.to_string());
        let host = mcp_config(&settings(Placement::Host));
        assert!(host.contains("${LOOM_DECIDER_SOCKET}"), "{host}");
    }
}
