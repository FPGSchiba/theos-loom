//! `loom-core`: the domain and its state machines.
//!
//! It holds the lifecycle states ([`state`]) and the [`run`] module: the typed events, stop
//! causes and usage of a Claude Code run, and the storage traits the run runtime writes through.

pub mod run;
pub mod state;
