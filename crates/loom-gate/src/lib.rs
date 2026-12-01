//! `loom-gate`: the repo contract's checks and the audit (`docs/repo-contract.md`).
//!
//! This is the base the rules build on: the [`report`], the [`ports`] to the outside world
//! (GitHub, Loom's run records), the git [`repo`] checkout and the [`config`] formats of a
//! component repo's `.loom/` folder; the AC [`tags`] scan and R6's [`weakening`] engine.

pub mod audit;
pub mod config;
mod error;
mod plan_criteria;
pub mod ports;
pub mod repo;
pub mod report;
pub mod rules;
pub mod secrets;
pub mod tags;
#[cfg(feature = "testing")]
pub mod testing;
mod text;
pub mod weakening;

pub use error::{ConfigError, GateError};
