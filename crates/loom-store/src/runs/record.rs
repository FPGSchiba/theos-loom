//! The run row: start, end, the stages after it, and the reads of the runs of an item.

use std::collections::HashSet;

use loom_core::kit::Role;
use loom_core::run::{RunId, StopCause};
use loom_core::state::{ItemKind, ItemRef};
use serde_json::Value;
use sqlx::postgres::PgQueryResult;
use sqlx::types::Json;
use time::OffsetDateTime;
use uuid::Uuid;

use super::{RunInputs, RunStore};
use crate::StoreError;
use crate::worker_text::{Jsonb, text};

/// A run to record when it starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewRun {
    /// The run's id.
    pub id: RunId,
    /// The epic or story the run works on.
    pub item: ItemRef,
    /// The worker's role.
    pub role: Role,
    /// The attempt of this role on the item, from 1.
    pub attempt: u8,
    /// The pinned ref of the workflow kit.
    pub kit_ref: String,
    /// The version the kit's manifest says.
    pub kit_version: String,
    /// The run's branch.
    pub branch: String,
    /// The commit the branch started from.
    pub base_commit: String,
    /// What the run was given.
    pub inputs: RunInputs,
}

/// What is known when a run ends. Its end time is the database's clock, as its start is.
#[derive(Debug, Clone, PartialEq)]
pub struct RunEnd {
    /// Why it ended.
    pub stop_cause: StopCause,
    /// The verdict's report, as JSON.
    pub verdict: Option<Value>,
    /// The CLI version the run used.
    pub cli_version: Option<String>,
    /// The image the container ran.
    pub image_id: Option<String>,
    /// The branch's head commit at the end.
    pub head_commit: Option<String>,
    /// Whether the worker had begun to work, as the runner knows it: a real assistant message had
    /// come (spec P05 §11.5 counts only such runs).
    pub worked: bool,
}

/// A run that ended on the plan's rate limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RateLimit {
    /// When the run ended.
    pub ended_at: OffsetDateTime,
    /// When the limit resets, as a Unix timestamp, when the CLI said so.
    pub resets_at: Option<i64>,
}

/// A stored run.
#[derive(Debug, Clone, PartialEq)]
pub struct RunRow {
    /// The run's id.
    pub id: RunId,
    /// The project.
    pub project: String,
    /// The component.
    pub component: String,
    /// Epic or story.
    pub kind: ItemKind,
    /// The item's key.
    pub key: String,
    /// The worker's role.
    pub role: Role,
    /// The attempt of this role on the item.
    pub attempt: u8,
    /// When it started.
    pub started_at: OffsetDateTime,
    /// When it ended; `None` while open.
    pub ended_at: Option<OffsetDateTime>,
    /// Why it ended.
    pub stop_cause: Option<StopCause>,
    /// The verdict's report.
    pub verdict: Option<Value>,
    /// The pinned ref of the workflow kit.
    pub kit_ref: String,
    /// The version the kit's manifest says.
    pub kit_version: String,
    /// The CLI version.
    pub cli_version: Option<String>,
    /// The image id.
    pub image_id: Option<String>,
    /// The run's branch.
    pub branch: String,
    /// The commit the branch started from.
    pub base_commit: String,
    /// The branch's head at the end.
    pub head_commit: Option<String>,
    /// What the run was given.
    pub inputs: RunInputs,
    /// When Loom found its work lost in a restart (see [`RunStore::interrupt`]).
    pub interrupted_at: Option<OffsetDateTime>,
    /// When the capture was stored (spec P05 §11.4); `None` until then.
    pub captured_at: Option<OffsetDateTime>,
    /// The sha-256 (lower-case hex) of the capture's bundle as Loom accepted it.
    pub bundle_sha256: Option<String>,
    /// When the run was closed: its data may go. `None` until then.
    pub closed_at: Option<OffsetDateTime>,
    /// The capture's dispatch log (a JSON array), for the next implementer of the attempt.
    pub build_log: Option<Value>,
    /// Whether the worker had begun to work when the run ended; `None` while it is open.
    pub worked: Option<bool>,
}

#[derive(Debug, sqlx::FromRow)]
struct RawRun {
    id: Uuid,
    project: String,
    component: String,
    kind: String,
    key: String,
    role: String,
    attempt: i32,
    started_at: OffsetDateTime,
    ended_at: Option<OffsetDateTime>,
    stop_cause: Option<Json<StopCause>>,
    verdict: Option<Value>,
    kit_ref: String,
    kit_version: String,
    cli_version: Option<String>,
    image_id: Option<String>,
    branch: String,
    base_commit: String,
    head_commit: Option<String>,
    inputs: Json<RunInputs>,
    interrupted_at: Option<OffsetDateTime>,
    captured_at: Option<OffsetDateTime>,
    bundle_sha256: Option<String>,
    closed_at: Option<OffsetDateTime>,
    build_log: Option<Value>,
    worked: Option<bool>,
}

const COLUMNS: &str = "id, project, component, kind, key, role, attempt, started_at, ended_at, \
    stop_cause, verdict, kit_ref, kit_version, cli_version, image_id, branch, base_commit, \
    head_commit, inputs, interrupted_at, captured_at, bundle_sha256, closed_at, build_log, \
    worked";

/// Whether the item of the run `r` still waits for it: the run is its latest, and the item is in the
/// state that a run of its role works in.
const AWAITED: &str = "exists (select 1 from current_state s \
    where (s.project, s.kind, s.key) = (r.project, r.kind, r.key) \
    and ((r.kind = 'story' and s.state in ('refining', 'implementing')) \
      or (r.kind = 'epic' and s.state = 'slicing'))) \
    and r.id = (select l.id from runs l where (l.project, l.kind, l.key) = \
      (r.project, r.kind, r.key) order by l.started_at desc, l.id desc limit 1)";

impl RawRun {
    fn into_row(self) -> Result<RunRow, StoreError> {
        let corrupt = |detail: String| StoreError::Corrupt {
            item: format!("run {}", self.id),
            detail,
        };
        let kind = match self.kind.as_str() {
            "epic" => ItemKind::Epic,
            "story" => ItemKind::Story,
            other => return Err(corrupt(format!("unknown kind `{other}`"))),
        };
        let role = self
            .role
            .parse::<Role>()
            .map_err(|e| corrupt(e.to_string()))?;
        let attempt = u8::try_from(self.attempt).map_err(|e| corrupt(e.to_string()))?;
        Ok(RunRow {
            id: RunId(self.id),
            project: self.project,
            component: self.component,
            kind,
            key: self.key,
            role,
            attempt,
            started_at: self.started_at,
            ended_at: self.ended_at,
            stop_cause: self.stop_cause.map(|j| j.0),
            verdict: self.verdict,
            kit_ref: self.kit_ref,
            kit_version: self.kit_version,
            cli_version: self.cli_version,
            image_id: self.image_id,
            branch: self.branch,
            base_commit: self.base_commit,
            head_commit: self.head_commit,
            inputs: self.inputs.0,
            interrupted_at: self.interrupted_at,
            captured_at: self.captured_at,
            bundle_sha256: self.bundle_sha256,
            closed_at: self.closed_at,
            build_log: self.build_log,
            worked: self.worked,
        })
    }
}

/// A stage of `run` was written: its record is there.
fn one(run: RunId, stored: &PgQueryResult) -> Result<(), StoreError> {
    if stored.rows_affected() == 0 {
        return Err(StoreError::NoSuchRun { run });
    }
    Ok(())
}

impl RunStore {
    /// Records a run that starts and returns its start time, taken from the database clock so it
    /// orders against `state_events.at` (which `runs_of` compares it with).
    ///
    /// # Errors
    /// Database errors; a run id used twice is a unique violation.
    pub async fn start(&self, run: &NewRun) -> Result<OffsetDateTime, StoreError> {
        let (started_at,): (OffsetDateTime,) = sqlx::query_as(
            "insert into runs (id, project, component, kind, key, role, attempt, started_at, \
             kit_ref, kit_version, branch, base_commit, inputs) \
             values ($1, $2, $3, $4, $5, $6, $7, now(), $8, $9, $10, $11, $12) \
             returning started_at",
        )
        .bind(run.id.0)
        .bind(&run.item.project)
        .bind(&run.item.component)
        .bind(run.item.kind.to_string())
        .bind(&run.item.key)
        .bind(run.role.to_string())
        .bind(i32::from(run.attempt))
        .bind(&run.kit_ref)
        .bind(&run.kit_version)
        .bind(&run.branch)
        .bind(&run.base_commit)
        .bind(Jsonb(&run.inputs))
        .fetch_one(&self.pool)
        .await?;
        Ok(started_at)
    }

    /// Records how a run ended and returns its end time, taken from the database clock like
    /// [`RunStore::start`]'s, so that [`RunStore::auth_failed_since`] compares times of one clock.
    /// An unknown run ends nothing and gives `None`.
    ///
    /// # Errors
    /// Database errors.
    pub async fn end(
        &self,
        run: RunId,
        end: &RunEnd,
    ) -> Result<Option<OffsetDateTime>, StoreError> {
        let ended: Option<(OffsetDateTime,)> = sqlx::query_as(
            "update runs set ended_at = now(), stop_cause = $2, verdict = $3, cli_version = $4, \
             image_id = $5, head_commit = $6, worked = $7 where id = $1 returning ended_at",
        )
        .bind(run.0)
        .bind(Jsonb(&end.stop_cause))
        .bind(end.verdict.as_ref().map(Jsonb))
        .bind(end.cli_version.as_deref().map(text))
        .bind(end.image_id.as_deref().map(text))
        .bind(&end.head_commit)
        .bind(end.worked)
        .fetch_optional(&self.pool)
        .await?;
        Ok(ended.map(|(ended_at,)| ended_at))
    }

    /// Stores the verdict's report of an ended run; the end is stored first (see `end`), so that a
    /// verdict that cannot be made leaves the run ended without one.
    ///
    /// # Errors
    /// [`StoreError::NoSuchRun`] for a run without a record; database errors.
    pub async fn set_verdict(&self, run: RunId, verdict: &Value) -> Result<(), StoreError> {
        let stored = sqlx::query("update runs set verdict = $2 where id = $1")
            .bind(run.0)
            .bind(Jsonb(verdict))
            .execute(&self.pool)
            .await?;
        one(run, &stored)
    }

    /// Marks an ended run as interrupted: its work was lost with its capture in a restart (R-e).
    /// Only `interrupted_at` is set; the run's stop cause and verdict stay what they were. The
    /// facts read the run as `NotCounted::Interrupted`, so no retry is used and the step starts
    /// again with the same attempt.
    ///
    /// # Errors
    /// [`StoreError::NoSuchRun`] for a run without a record; database errors.
    pub async fn interrupt(&self, run: RunId) -> Result<(), StoreError> {
        let stored = sqlx::query(
            "update runs set interrupted_at = coalesce(interrupted_at, now()) where id = $1",
        )
        .bind(run.0)
        .execute(&self.pool)
        .await?;
        one(run, &stored)
    }

    /// Ends a run that nobody works on any more as interrupted, in one write: cancelled, and, as nobody
    /// knows, as if its worker had begun. Returns whether it did: a run that has an end keeps it.
    ///
    /// # Errors
    /// Database errors.
    pub async fn cut_off(&self, run: RunId) -> Result<bool, StoreError> {
        let cut = sqlx::query(
            "update runs set ended_at = now(), worked = true, stop_cause = $2, \
             interrupted_at = coalesce(interrupted_at, now()) where id = $1 and ended_at is null",
        )
        .bind(run.0)
        .bind(Jsonb(&StopCause::Cancelled))
        .execute(&self.pool)
        .await?;
        Ok(cut.rows_affected() > 0)
    }

    /// One run; `None` when unknown.
    ///
    /// # Errors
    /// [`StoreError::Corrupt`] for a row this Loom does not understand; database errors.
    pub async fn get(&self, run: RunId) -> Result<Option<RunRow>, StoreError> {
        let row: Option<RawRun> =
            sqlx::query_as(&format!("select {COLUMNS} from runs where id = $1"))
                .bind(run.0)
                .fetch_optional(&self.pool)
                .await?;
        row.map(RawRun::into_row).transpose()
    }

    /// The runs of a story since its last move to `queued` (decision 0042), oldest first. A story
    /// that never moved to `queued` has all its runs.
    ///
    /// # Errors
    /// [`StoreError::Corrupt`] for a row this Loom does not understand; database errors.
    pub async fn runs_of(&self, project: &str, key: &str) -> Result<Vec<RunRow>, StoreError> {
        self.runs_since(project, "story", key, "queued").await
    }

    /// The runs of an epic since its last move to `intake` (its slicers), oldest first. An epic
    /// that never moved to `intake` has all its runs.
    ///
    /// # Errors
    /// [`StoreError::Corrupt`] for a row this Loom does not understand; database errors.
    pub async fn epic_runs_of(&self, project: &str, key: &str) -> Result<Vec<RunRow>, StoreError> {
        self.runs_since(project, "epic", key, "intake").await
    }

    async fn runs_since(
        &self,
        project: &str,
        kind: &str,
        key: &str,
        state: &str,
    ) -> Result<Vec<RunRow>, StoreError> {
        let rows: Vec<RawRun> = sqlx::query_as(&format!(
            "select {COLUMNS} from runs \
             where project = $1 and kind = $2 and key = $3 \
             and started_at >= coalesce((select max(at) from state_events \
             where project = $1 and kind = $2 and key = $3 and to_state = $4), \
             '-infinity'::timestamptz) \
             order by started_at, id"
        ))
        .bind(project)
        .bind(kind)
        .bind(key)
        .bind(state)
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(RawRun::into_row).collect()
    }

    /// Whether a run ended `AuthFailed` at or after `since`.
    ///
    /// # Errors
    /// Database errors.
    pub async fn auth_failed_since(&self, since: OffsetDateTime) -> Result<bool, StoreError> {
        let (found,): (bool,) = sqlx::query_as(
            "select exists (select 1 from runs where ended_at >= $1 \
             and stop_cause = '\"AuthFailed\"'::jsonb)",
        )
        .bind(since)
        .fetch_one(&self.pool)
        .await?;
        Ok(found)
    }

    /// The latest run that ended `RateLimited`, of any project (the plan's limit is the
    /// account's): when it ended, and when the limit resets if the CLI said so.
    ///
    /// # Errors
    /// [`StoreError::Corrupt`] for a stop cause this Loom does not understand; database errors.
    pub async fn latest_rate_limit(&self) -> Result<Option<RateLimit>, StoreError> {
        let row: Option<(Uuid, OffsetDateTime, Json<StopCause>)> = sqlx::query_as(
            "select id, ended_at, stop_cause from runs \
             where ended_at is not null and stop_cause ? 'RateLimited' \
             order by ended_at desc, id desc limit 1",
        )
        .fetch_optional(&self.pool)
        .await?;
        let Some((id, ended_at, Json(cause))) = row else {
            return Ok(None);
        };
        match cause {
            StopCause::RateLimited { resets_at } => Ok(Some(RateLimit {
                ended_at,
                resets_at,
            })),
            other => Err(StoreError::Corrupt {
                item: format!("run {id}"),
                detail: format!("the stop cause {other:?} is not a rate limit"),
            }),
        }
    }

    /// Records that the capture of an ended run is stored (spec P05 §11.4): the captured head of
    /// its branch, the sha-256 of its bundle and its dispatch log (a JSON array), at the database's time. Storing it again
    /// replaces them.
    ///
    /// # Errors
    /// [`StoreError::NoSuchRun`] for a run without a record; database errors.
    pub async fn captured(
        &self,
        run: RunId,
        head: &str,
        bundle_sha256: &str,
        build_log: &Value,
    ) -> Result<(), StoreError> {
        let stored = sqlx::query(
            "update runs set captured_at = now(), head_commit = $2, build_log = $3, \
             bundle_sha256 = $4 where id = $1",
        )
        .bind(run.0)
        .bind(head)
        .bind(Jsonb(build_log))
        .bind(bundle_sha256)
        .execute(&self.pool)
        .await?;
        one(run, &stored)
    }

    /// Records that the worker's clone could not be captured, and why: the cause the run ends with
    /// from now on and the verdict that names the capture. The run is closed in the same write, as
    /// nothing of it is left to do.
    ///
    /// # Errors
    /// [`StoreError::NoSuchRun`] for a run without a record, [`StoreError::NotEnded`] for one that
    /// has not ended; database errors.
    pub async fn capture_failed(
        &self,
        run: RunId,
        cause: &StopCause,
        verdict: &Value,
    ) -> Result<(), StoreError> {
        let stored = sqlx::query(
            "update runs set stop_cause = $2, verdict = $3, \
             closed_at = coalesce(closed_at, now()) where id = $1 and ended_at is not null",
        )
        .bind(run.0)
        .bind(Jsonb(cause))
        .bind(Jsonb(verdict))
        .execute(&self.pool)
        .await?;
        self.closed(run, &stored).await
    }

    /// Closes a run that has ended: nothing is missing after it, so its data may go. Closing twice
    /// keeps the first time.
    ///
    /// # Errors
    /// [`StoreError::NoSuchRun`] for a run without a record, [`StoreError::NotEnded`] for one that
    /// has not ended (its worker may still write); database errors.
    pub async fn close(&self, run: RunId) -> Result<(), StoreError> {
        let stored = sqlx::query(
            "update runs set closed_at = coalesce(closed_at, now()) \
             where id = $1 and ended_at is not null",
        )
        .bind(run.0)
        .execute(&self.pool)
        .await?;
        self.closed(run, &stored).await
    }

    /// The write `stored` closed `run`; when it changed no row, the run has no end, or no record.
    async fn closed(&self, run: RunId, stored: &PgQueryResult) -> Result<(), StoreError> {
        if stored.rows_affected() == 0 && self.get(run).await?.is_some() {
            return Err(StoreError::NotEnded { run });
        }
        one(run, stored)
    }

    /// Closes every ended run that is not in `keep`. A run without an end stays open.
    ///
    /// # Errors
    /// Database errors.
    pub async fn close_all_but(&self, keep: &HashSet<RunId>) -> Result<(), StoreError> {
        let keep: Vec<Uuid> = keep.iter().map(|run| run.0).collect();
        sqlx::query(
            "update runs set closed_at = now() \
             where ended_at is not null and closed_at is null and id <> all ($1)",
        )
        .bind(keep)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// The runs that ended and are not closed, and are the latest run of their item while the item
    /// is `refining` or `implementing` (a story) or `slicing` (an epic): the runs whose settling
    /// is still to do. A run of an item that moved on, or that a later run followed, is left out
    /// ([`RunStore::given_up`]). Oldest first.
    ///
    /// # Errors
    /// [`StoreError::Corrupt`] for a row this Loom does not understand; database errors.
    pub async fn unclosed(&self) -> Result<Vec<RunRow>, StoreError> {
        self.waiting(AWAITED).await
    }

    /// The other runs that ended and are not closed: nothing of them is still to do. Oldest first.
    ///
    /// # Errors
    /// [`StoreError::Corrupt`] for a row this Loom does not understand; database errors.
    pub async fn given_up(&self) -> Result<Vec<RunRow>, StoreError> {
        self.waiting(&format!("not ({AWAITED})")).await
    }

    /// The runs that ended, are not closed and are `which` (a condition on `runs r`), oldest first.
    async fn waiting(&self, which: &str) -> Result<Vec<RunRow>, StoreError> {
        let rows: Vec<RawRun> = sqlx::query_as(&format!(
            "select {COLUMNS} from runs r \
             where ended_at is not null and closed_at is null and {which} \
             order by started_at, id"
        ))
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(RawRun::into_row).collect()
    }

    /// The runs without an end, oldest first.
    ///
    /// # Errors
    /// [`StoreError::Corrupt`] for a row this Loom does not understand; database errors.
    pub async fn open(&self) -> Result<Vec<RunRow>, StoreError> {
        let rows: Vec<RawRun> = sqlx::query_as(&format!(
            "select {COLUMNS} from runs where ended_at is null order by started_at, id"
        ))
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(RawRun::into_row).collect()
    }
}
