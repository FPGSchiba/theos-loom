//! R6's weakening engine (decision 0036): ast-grep rules counted as ratchets, and thresholds.
//!
//! A rule is an ast-grep rule in ast-grep's own YAML, parsed by `ast-grep-config` against the
//! grammars `ast-grep-language` is built with (Rust, TypeScript, TSX), and matched by
//! `ast-grep-core`. Its `metadata.loom-ratchet` says which way its count may not move. Loom's
//! built-in rules are the packs in `packs/`; a repo adds and disables rules in `.loom/weakening/`.

mod builtin;
mod load;
mod ratchet;
mod thresholds;

pub use builtin::BUILTIN_IDS;
pub use load::load_rules;
pub use ratchet::{Ratchet, RatchetDirection, RatchetOutcome, count};
pub use thresholds::{threshold_moved, threshold_number};
