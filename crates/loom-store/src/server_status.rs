//! What the server did last (spec P05 §11.9): `loom status` reads it to tell a running Loom from
//! one that is not. Times are Unix seconds of the database's clock.

use sqlx::PgPool;

use crate::StoreError;

/// The server's last pass of a project.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServerStatus {
    /// When the server started.
    pub started_at: i64,
    /// When its last pass ran.
    pub last_pass_at: i64,
    /// The slots it has.
    pub slots: u32,
    /// The runs in them at that pass.
    pub running: u32,
}

/// The server status on PostgreSQL.
#[derive(Debug, Clone)]
pub struct ServerStatusStore {
    pool: PgPool,
}

impl ServerStatusStore {
    /// A store on `pool`; the migrations must have run.
    #[must_use]
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    /// Records that the server of `project` starts now: no slots used yet, and the time of its
    /// last pass is its start.
    ///
    /// # Errors
    /// Database errors.
    pub async fn started(&self, project: &str) -> Result<(), StoreError> {
        sqlx::query(
            "insert into server_status (project, started_at, last_pass_at, slots, running) \
             values ($1, extract(epoch from now())::bigint, extract(epoch from now())::bigint, 0, 0) \
             on conflict (project) do update set started_at = excluded.started_at, \
             last_pass_at = excluded.last_pass_at, slots = 0, running = 0",
        )
        .bind(project)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Records a pass that ran now, with the slots and the runs in them. The start stays.
    ///
    /// # Errors
    /// Database errors.
    pub async fn passed(&self, project: &str, slots: u32, running: u32) -> Result<(), StoreError> {
        sqlx::query(
            "insert into server_status (project, started_at, last_pass_at, slots, running) \
             values ($1, extract(epoch from now())::bigint, extract(epoch from now())::bigint, \
             $2, $3) \
             on conflict (project) do update set last_pass_at = excluded.last_pass_at, \
             slots = excluded.slots, running = excluded.running",
        )
        .bind(project)
        .bind(i32::try_from(slots).unwrap_or(i32::MAX))
        .bind(i32::try_from(running).unwrap_or(i32::MAX))
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// The status of `project`; `None` when no server ever recorded one.
    ///
    /// # Errors
    /// Database errors.
    pub async fn get(&self, project: &str) -> Result<Option<ServerStatus>, StoreError> {
        let row: Option<(i64, i64, i32, i32)> = sqlx::query_as(
            "select started_at, last_pass_at, slots, running from server_status where project = $1",
        )
        .bind(project)
        .fetch_optional(&self.pool)
        .await?;
        Ok(
            row.map(|(started_at, last_pass_at, slots, running)| ServerStatus {
                started_at,
                last_pass_at,
                slots: u32::try_from(slots).unwrap_or(0),
                running: u32::try_from(running).unwrap_or(0),
            }),
        )
    }
}
