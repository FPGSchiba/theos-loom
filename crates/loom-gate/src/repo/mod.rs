//! A repository as the rules read it: its identity and a checkout read through git.

mod checkout;
mod export;
mod repo_id;

pub use checkout::{Change, ChangeKind, Checkout, CommitInfo, MAX_READ_BYTES};
pub use export::ExportCaps;
pub use repo_id::{RepoId, RepoIdError};
