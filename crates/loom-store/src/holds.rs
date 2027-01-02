//! Loom's holds in PostgreSQL (spec P05 §11.3): a place that a step found broken, until a try of
//! the same kind of step gets past it. Ended holds stay as history. One database serves one server, so a
//! hold names no project.
//!
//! **A hold is known by its row and by how many failures it has met** ([`Hold::id`], [`Hold::failures`]).
//! Whoever has read one may let it be tried ([`HoldStore::tried`]) or end it ([`HoldStore::end`]) only
//! while both are as they were: somebody may have failed there since. A failure is always written, and the
//! later next try wins, so a gap never shortens a known reset. Both are decided in the database, on the
//! locked row, never from what somebody read before.
//!
//! Every time is Unix seconds. The caller takes `now` from the database's clock ([`HoldStore::now`]);
//! the store never reads the host's.

use std::time::Duration;

use loom_core::fault::{Fault, Place};
use loom_core::reconcile::holds::{Hold, StepKind, gap};
use sqlx::PgPool;

use crate::StoreError;
use crate::worker_text::text;

/// When the next try of a failed step is due.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NextTry {
    /// After [`gap`] of the hold's tries: the poll interval, doubling.
    Gap,
    /// At this time, as Unix seconds: a rate limit's known reset.
    At(i64),
    /// After the next restart.
    Restart,
}

/// The holds on PostgreSQL.
#[derive(Debug, Clone)]
pub struct HoldStore {
    pool: PgPool,
    poll: u64,
}

#[derive(Debug, sqlx::FromRow)]
struct HoldRow {
    id: i64,
    failures: i32,
    place: String,
    kind: String,
    what: String,
    since: i64,
    tries: i32,
    next_try: Option<i64>,
    holds_back: Vec<String>,
}

const COLUMNS: &str = "id, failures, place, kind, what, since, tries, next_try, holds_back";

/// What a step that failed was to the hold of its place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum By {
    /// The try of it: the next gap is longer.
    ATry,
    /// No try: it began before the place broke, or the hold did.
    Another,
}

fn hold_of(row: HoldRow) -> Result<Hold, StoreError> {
    let corrupt = |detail: String| StoreError::Corrupt {
        item: format!("hold {} {}", row.place, row.kind),
        detail,
    };
    let count = |n: i32| u32::try_from(n).map_err(|e| corrupt(e.to_string()));
    Ok(Hold {
        id: row.id,
        failures: count(row.failures)?,
        place: (row.place.parse()).map_err(|e| corrupt(format!("{e}")))?,
        kind: (row.kind.parse()).map_err(|e| corrupt(format!("{e}")))?,
        tries: count(row.tries)?,
        what: row.what,
        since: row.since,
        next_try: row.next_try,
        holds_back: row.holds_back,
    })
}

impl HoldStore {
    /// A store on `pool` whose gaps start at `poll`; the migrations must have run.
    #[must_use]
    pub fn new(pool: PgPool, poll_interval: Duration) -> Self {
        Self {
            pool,
            poll: poll_interval.as_secs(),
        }
    }

    /// The database's clock, as Unix seconds: what callers pass as `now`.
    ///
    /// # Errors
    /// Database errors.
    pub async fn now(&self) -> Result<i64, StoreError> {
        let (now,): (i64,) = sqlx::query_as("select extract(epoch from now())::bigint")
            .fetch_one(&self.pool)
            .await?;
        Ok(now)
    }

    /// Records that a try of `kind` failed with `fault`: the first failure opens a hold, a later one
    /// keeps its `since` and its list of held-back items and raises `tries`. The next try is this
    /// failure's, and the text with it, unless the hold waits longer already. Concurrent failures at one
    /// place and kind make one hold and lose no try.
    ///
    /// # Errors
    /// Database errors.
    pub async fn fail(
        &self,
        fault: &Fault,
        kind: StepKind,
        next: NextTry,
        now: i64,
    ) -> Result<Hold, StoreError> {
        self.failed(fault, kind, next, now, By::ATry).await
    }

    /// Records that a step of `kind` failed with `fault` that was no try of an open hold there: as
    /// [`HoldStore::fail`], but `tries` stays, as steps that meet the same breakdown at once are one.
    ///
    /// # Errors
    /// Database errors.
    pub async fn hold(
        &self,
        fault: &Fault,
        kind: StepKind,
        next: NextTry,
        now: i64,
    ) -> Result<Hold, StoreError> {
        self.failed(fault, kind, next, now, By::Another).await
    }

    async fn failed(
        &self,
        fault: &Fault,
        kind: StepKind,
        next: NextTry,
        now: i64,
        by: By,
    ) -> Result<Hold, StoreError> {
        let mut tx = self.pool.begin().await?;
        // The row is locked from here to the commit, so the wait is compared with what it is now. A new
        // hold has waited for ever: whatever comes is later.
        let (id, tries, was, was_known): (i64, i32, Option<i64>, bool) = sqlx::query_as(
            "insert into holds (place, kind, what, since, tries, failures, next_try) \
             values ($1, $2, $3, $4, 1, 1, $6) \
             on conflict (place, kind) where ended_at is null do update set \
             tries = holds.tries + $5, failures = holds.failures + 1 \
             returning id, tries, next_try, reset_known",
        )
        .bind(fault.place.to_string())
        .bind(kind.as_str())
        .bind(text(&fault.what))
        .bind(now)
        .bind(i32::from(by == By::ATry))
        .bind(i64::MIN)
        .fetch_one(&mut *tx)
        .await?;
        let (new, known) = match next {
            NextTry::Gap => {
                let tries = match by {
                    By::ATry => u32::try_from(tries).unwrap_or(u32::MAX),
                    By::Another => 1,
                };
                (Some(self.after_gap(tries, now)), false)
            }
            NextTry::At(at) => (Some(at), true),
            NextTry::Restart => (None, false),
        };
        let later = match (was, new) {
            // Nothing is later than a restart.
            (None, _) => false,
            (Some(_), None) => true,
            // When both wait as long, the try's word is the newer one.
            (Some(was), Some(new)) => new > was || (by == By::ATry && new == was),
        };
        let next_try = if later { new } else { was };
        let row: HoldRow = sqlx::query_as(&format!(
            "update holds set next_try = $2, reset_known = $3, what = coalesce($4, what) \
             where id = $1 returning {COLUMNS}"
        ))
        .bind(id)
        .bind(next_try)
        // A longer gap does not make a known reset unknown: a restart must not make the hold due.
        .bind(next_try.is_some() && (known || was_known))
        .bind(later.then(|| text(&fault.what)))
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        hold_of(row)
    }

    /// Makes sure that the place of `why` waits for `kind` until `until` at least, without a failure: an
    /// item's rest. It opens a hold, or moves the next try of the open one on and gives it this text. One
    /// that waits as long or longer stays as it is, so the same rest can be told on every pass.
    ///
    /// # Errors
    /// Database errors.
    pub async fn rest(
        &self,
        why: &Fault,
        kind: StepKind,
        until: i64,
        now: i64,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "insert into holds (place, kind, what, since, tries, failures, next_try) \
             values ($1, $2, $3, $4, 1, 0, $5) \
             on conflict (place, kind) where ended_at is null do update set \
             what = excluded.what, next_try = excluded.next_try \
             where excluded.next_try > holds.next_try",
        )
        .bind(why.place.to_string())
        .bind(kind.as_str())
        .bind(text(&why.what))
        .bind(now)
        .bind(until)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// The time of the next try after `tries` failures, the last one at `now`.
    fn after_gap(&self, tries: u32, now: i64) -> i64 {
        now.saturating_add(i64::try_from(gap(tries, self.poll)).unwrap_or(i64::MAX))
    }

    /// Ends `hold` at the database's time: a try got past its place, or nobody needs the place any more. It
    /// stays as history. Returns whether it ended: one that has met a failure since it was read stays, and
    /// one that has ended has nothing to end.
    ///
    /// # Errors
    /// Database errors.
    pub async fn end(&self, hold: &Hold) -> Result<bool, StoreError> {
        let ended = sqlx::query(
            "update holds set ended_at = extract(epoch from now())::bigint \
             where id = $1 and failures = $2 and ended_at is null",
        )
        .bind(hold.id)
        .bind(i64::from(hold.failures))
        .execute(&self.pool)
        .await?;
        Ok(ended.rows_affected() > 0)
    }

    /// The holds that have not ended, oldest first.
    ///
    /// # Errors
    /// [`StoreError::Corrupt`] for a row this Loom does not understand; database errors.
    pub async fn current(&self) -> Result<Vec<Hold>, StoreError> {
        let rows: Vec<HoldRow> = sqlx::query_as(&format!(
            "select {COLUMNS} from holds where ended_at is null order by since, id"
        ))
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(hold_of).collect()
    }

    /// Whether a hold of a repository was there at some time from `from` to `to` (both Unix
    /// seconds, inclusive): it began by `to` and had not ended before `from`.
    ///
    /// # Errors
    /// Database errors.
    pub async fn any_repository_between(&self, from: i64, to: i64) -> Result<bool, StoreError> {
        let (found,): (bool,) = sqlx::query_as(
            "select exists (select 1 from holds where starts_with(place, 'repository ') \
             and since <= $2 and (ended_at is null or ended_at >= $1))",
        )
        .bind(from)
        .bind(to)
        .fetch_one(&self.pool)
        .await?;
        Ok(found)
    }

    /// Moves the next try of `hold` on to `next_try`, as the pass does when it lets one step through. A
    /// known reset has passed by then, so it is an ordinary gap from here on. Returns whether the hold may
    /// be tried: one that has met a failure since it was read, or has ended, stays as it is.
    ///
    /// # Errors
    /// Database errors.
    pub async fn tried(&self, hold: &Hold, next_try: i64) -> Result<bool, StoreError> {
        let moved = sqlx::query(
            "update holds set next_try = $3, reset_known = false \
             where id = $1 and failures = $2 and ended_at is null",
        )
        .bind(hold.id)
        .bind(i64::from(hold.failures))
        .bind(next_try)
        .execute(&self.pool)
        .await?;
        Ok(moved.rows_affected() > 0)
    }

    /// Replaces the items (keys) an open hold holds back.
    ///
    /// # Errors
    /// Database errors.
    pub async fn holds_back(
        &self,
        place: &Place,
        kind: StepKind,
        items: &[String],
    ) -> Result<(), StoreError> {
        sqlx::query(
            "update holds set holds_back = $3 \
             where place = $1 and kind = $2 and ended_at is null",
        )
        .bind(place.to_string())
        .bind(kind.as_str())
        .bind(items)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// A restart makes every hold due at `now`, those that wait for a restart included, except an
    /// item's and a rate limit with a known reset (spec §11.3).
    ///
    /// # Errors
    /// Database errors.
    pub async fn after_restart(&self, now: i64) -> Result<(), StoreError> {
        sqlx::query(
            "update holds set next_try = least(coalesce(next_try, $1), $1) \
             where ended_at is null and not reset_known and not starts_with(place, 'item ')",
        )
        .bind(now)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}
