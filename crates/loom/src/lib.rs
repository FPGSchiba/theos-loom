//! The `loom` library: the server-side parts of the binary that tests and other crates reach, and
//! the commands that talk to GitHub (`audit_cmd`, `contract_cmd`).

pub mod audit_cmd;
pub mod audit_task;
pub mod backoff;
pub mod cli;
mod component_repo;
#[cfg(unix)]
pub mod config;
pub mod contract_cmd;
#[cfg(unix)]
pub mod decider_mcp;
#[cfg(unix)]
pub mod decider_socket;
pub mod digest;
#[cfg(unix)]
pub mod driver;
pub mod facts;
pub mod gate_config;
pub mod gate_deps;
pub mod gate_target;
mod git_locks;
pub mod github;
pub mod inspect;
pub mod poll;
#[cfg(unix)]
pub mod reconciler;
pub mod run_lookup;
#[cfg(unix)]
pub mod serve;
pub mod state_sync;
#[cfg(unix)]
pub mod step;
pub mod verdict;
mod whole_clone;

pub use loom_run::git_auth;
