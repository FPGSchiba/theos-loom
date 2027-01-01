//! `loom-core`: the domain and its state machines.
//!
//! It holds the lifecycle states ([`state`]), the [`component`] status, and the [`run`] module: the
//! typed events, stop causes and usage of a Claude Code run, and the storage traits the run runtime
//! writes through. The [`kit`] module is the contract of the workflow kit: roles, the run brief,
//! the decider tool.

pub mod component;
pub mod decider;
pub mod fault;
pub mod kit;
pub mod reconcile;
pub mod run;
pub mod schema_files;
pub mod state;
