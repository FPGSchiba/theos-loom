//! `loom-gate`: the repo contract's checks and the audit (`docs/repo-contract.md`).
//!
//! This is the base the rules build on: the [`report`], the [`ports`] to the outside world
//! (GitHub, Loom's run records), the git [`repo`] checkout and the [`config`] formats of a
//! component repo's `.loom/` folder.

pub mod config;
mod error;
pub mod ports;
pub mod repo;
pub mod report;
#[cfg(feature = "testing")]
pub mod testing;

pub use error::{ConfigError, GateError};
