//! `loom-run`: containers, worktrees and Claude Code runs.

pub mod caps;
pub mod capture;
pub mod check;
pub mod chunks;
mod clone_guard;
pub mod clone_hooks;
pub mod config;
mod deadline;
pub mod decider_log;
pub mod dispatch;
pub mod egress;
pub mod fault_of;
pub mod git;
pub mod git_auth;
mod git_env;
pub mod hook;
mod ident;
pub mod jsonl;
pub mod kit;
pub mod launcher;
pub mod locks;
mod mirror;
#[cfg(target_os = "linux")]
pub mod podman;
pub mod prices;
mod procgroup;
pub mod provision;
mod pump;
mod remove;
pub mod runner;
pub mod stream;
pub mod usage;
mod worker_clone;
pub mod workspace;

pub use remove::{remove_run_tree, remove_tree};
pub use worker_clone::{UnstartedClone, WorkerClone};
