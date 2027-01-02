//! `loom-store`: PostgreSQL through `sqlx`, with migrations by `sqlx migrate`.
//!
//! Holds the raw run streams (T7) and the downloaded price list (T14).

pub mod component;
mod error;
pub mod holds;
mod migrate;
mod price_list;
mod raw_stream;
pub mod runs;
pub mod seen;
pub mod server_status;
pub mod state;
pub mod testing;
pub mod verdicts;
mod worker_text;

pub use error::StoreError;
pub use migrate::migrate;
pub use price_list::PgPriceListStore;
pub use raw_stream::{PgRawStreamStore, prune_raw_streams};
pub use sqlx::PgPool;
