//! The hashes of the items Loom has already looked at (spec P05 R-q).

use sqlx::PgPool;

use crate::StoreError;

/// The seen items in PostgreSQL.
#[derive(Debug, Clone)]
pub struct SeenStore {
    pool: PgPool,
}

impl SeenStore {
    /// A store on `pool`; the migrations must have run.
    #[must_use]
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    /// The hash stored for `key` of `project`; `None` when never set.
    ///
    /// # Errors
    /// Database errors.
    pub async fn get(&self, project: &str, key: &str) -> Result<Option<String>, StoreError> {
        let row: Option<(String,)> =
            sqlx::query_as("select hash from seen_items where project = $1 and key = $2")
                .bind(project)
                .bind(key)
                .fetch_optional(&self.pool)
                .await?;
        Ok(row.map(|(h,)| h))
    }

    /// Stores `hash` for `key` of `project`, replacing an earlier one.
    ///
    /// # Errors
    /// Database errors.
    pub async fn set(&self, project: &str, key: &str, hash: &str) -> Result<(), StoreError> {
        sqlx::query(
            "insert into seen_items (project, key, hash) values ($1, $2, $3) \
             on conflict (project, key) do update set hash = excluded.hash",
        )
        .bind(project)
        .bind(key)
        .bind(hash)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}
