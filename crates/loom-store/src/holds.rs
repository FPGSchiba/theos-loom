//! Loom's holds in PostgreSQL (spec P05 §11.3): a place that a step found broken, until a try of
//! the same kind of step gets past it. Ended holds stay as history.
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

type HoldRow = (String, String, String, i64, i32, Option<i64>, Vec<String>);

const COLUMNS: &str = "place, kind, what, since, tries, next_try, holds_back";

fn hold_of(row: HoldRow) -> Result<Hold, StoreError> {
    let (place, kind, what, since, tries, next_try, holds_back) = row;
    let corrupt = |detail: String| StoreError::Corrupt {
        item: format!("hold {place} {kind}"),
        detail,
    };
    Ok(Hold {
        place: place.parse().map_err(|e| corrupt(format!("{e}")))?,
        kind: kind.parse().map_err(|e| corrupt(format!("{e}")))?,
        what,
        since,
        tries: u32::try_from(tries).map_err(|e| corrupt(e.to_string()))?,
        next_try,
        holds_back,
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

    /// Records that a step of `kind` failed with `fault`: the first failure opens a hold, a later
    /// one keeps its `since` and its list of held-back items, raises `tries` and sets the next try.
    /// Concurrent failures at one place and kind make one hold and lose no try.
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
        let (at, known) = match next {
            NextTry::At(at) => (Some(at), true),
            NextTry::Gap | NextTry::Restart => (None, false),
        };
        let mut tx = self.pool.begin().await?;
        // The row is locked from here to the commit, so the next try is set from this try's count.
        let (id, tries): (i64, i32) = sqlx::query_as(
            "insert into holds (place, kind, what, since, tries, next_try, reset_known) \
             values ($1, $2, $3, $4, 1, $5, $6) \
             on conflict (place, kind) where ended_at is null do update set \
             tries = holds.tries + 1, what = excluded.what, next_try = excluded.next_try, \
             reset_known = excluded.reset_known \
             returning id, tries",
        )
        .bind(fault.place.to_string())
        .bind(kind.as_str())
        .bind(text(&fault.what))
        .bind(now)
        .bind(at)
        .bind(known)
        .fetch_one(&mut *tx)
        .await?;
        let next_try = match next {
            NextTry::Gap => Some(self.after_gap(u32::try_from(tries).unwrap_or(u32::MAX), now)),
            NextTry::At(at) => Some(at),
            NextTry::Restart => None,
        };
        let row: HoldRow = sqlx::query_as(&format!(
            "update holds set next_try = $2 where id = $1 returning {COLUMNS}"
        ))
        .bind(id)
        .bind(next_try)
        .fetch_one(&mut *tx)
        .await?;
        tx.commit().await?;
        hold_of(row)
    }

    /// Makes sure that the fault's place is held for `kind` at least until `next`: opens a hold, or moves
    /// the next try of the open one on and gives it this fault's text. An open hold that waits as long or
    /// longer stays as it is, so the same wait can be told on every pass. This is no try: `tries` stays.
    ///
    /// # Errors
    /// Database errors.
    pub async fn hold(
        &self,
        fault: &Fault,
        kind: StepKind,
        next: NextTry,
        now: i64,
    ) -> Result<(), StoreError> {
        let (next_try, known) = match next {
            NextTry::Gap => (Some(self.after_gap(1, now)), false),
            NextTry::At(at) => (Some(at), true),
            NextTry::Restart => (None, false),
        };
        sqlx::query(
            "insert into holds (place, kind, what, since, tries, next_try, reset_known) \
             values ($1, $2, $3, $4, 1, $5, $6) \
             on conflict (place, kind) where ended_at is null do update set \
             what = excluded.what, next_try = excluded.next_try, \
             reset_known = excluded.reset_known \
             where holds.next_try is not null \
             and (excluded.next_try is null or excluded.next_try > holds.next_try)",
        )
        .bind(fault.place.to_string())
        .bind(kind.as_str())
        .bind(text(&fault.what))
        .bind(now)
        .bind(next_try)
        .bind(known)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// The time of the next try after `tries` failures, the last one at `now`.
    fn after_gap(&self, tries: u32, now: i64) -> i64 {
        now.saturating_add(i64::try_from(gap(tries, self.poll)).unwrap_or(i64::MAX))
    }

    /// Ends the open hold of `place` and `kind`, at the database's time; it stays as history.
    /// Nothing held is no error.
    ///
    /// # Errors
    /// Database errors.
    pub async fn end(&self, place: &Place, kind: StepKind) -> Result<(), StoreError> {
        sqlx::query(
            "update holds set ended_at = extract(epoch from now())::bigint \
             where place = $1 and kind = $2 and ended_at is null",
        )
        .bind(place.to_string())
        .bind(kind.as_str())
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Ends the open hold of `place` and `kind` after a try that got past the place, when its next try is
    /// still `next_try`, as it was written when that try began ([`HoldStore::tried`]). One that somebody
    /// made wait longer since stays. Returns whether it ended.
    ///
    /// # Errors
    /// Database errors.
    pub async fn end_tried(
        &self,
        place: &Place,
        kind: StepKind,
        next_try: i64,
    ) -> Result<bool, StoreError> {
        let ended = sqlx::query(
            "update holds set ended_at = extract(epoch from now())::bigint \
             where place = $1 and kind = $2 and next_try = $3 and ended_at is null",
        )
        .bind(place.to_string())
        .bind(kind.as_str())
        .bind(next_try)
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

    /// Moves the next try of an open hold on to `next_try`, as the pass does when it lets one step
    /// through. A known reset has passed by then, so it is an ordinary gap from here on.
    ///
    /// # Errors
    /// Database errors.
    pub async fn tried(
        &self,
        place: &Place,
        kind: StepKind,
        next_try: i64,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "update holds set next_try = $3, reset_known = false \
             where place = $1 and kind = $2 and ended_at is null",
        )
        .bind(place.to_string())
        .bind(kind.as_str())
        .bind(next_try)
        .execute(&self.pool)
        .await?;
        Ok(())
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
