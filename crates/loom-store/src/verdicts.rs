//! The decider's verdicts in PostgreSQL (T6): intake verdicts per item content, and the verdict
//! on a slicing pull request with the commit of Loom's own merge of it (spec P05 R-o, R-q, R-w).

use loom_core::decider::{IntakeVerdict, SlicingVerdict};
use loom_core::state::ItemKind;
use sqlx::PgPool;
use sqlx::types::Json;
use time::OffsetDateTime;

use crate::StoreError;
use crate::worker_text::Jsonb;

/// A stored intake verdict.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredIntake {
    /// The verdict.
    pub verdict: IntakeVerdict,
    /// The planning repo's commit whose content it judged; `None` for a verdict stored before Loom
    /// kept it.
    pub commit: Option<String>,
    /// When it was recorded.
    pub at: OffsetDateTime,
}

/// A stored verdict on a slicing pull request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredSlicing {
    /// The verdict.
    pub verdict: SlicingVerdict,
    /// The commits recorded for the pull request's merge, in the order they were recorded: Loom
    /// records the pull request's own first and the merge commit last (see
    /// [`VerdictStore::record_slicing_merge`]).
    pub commits: Vec<String>,
    /// When the verdict was recorded.
    pub at: OffsetDateTime,
}

impl StoredSlicing {
    /// The commit the merge made: the last one recorded. Only meaningful once the pull request is
    /// merged, when the merge commit has been recorded after the head.
    #[must_use]
    pub fn merge_commit(&self) -> Option<&str> {
        self.commits.last().map(String::as_str)
    }
}

/// The decider's verdicts on PostgreSQL.
#[derive(Debug, Clone)]
pub struct VerdictStore {
    pool: PgPool,
}

impl VerdictStore {
    /// A store on `pool`; the migrations must have run.
    #[must_use]
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    /// Records the intake verdict on the content `content_hash` of an item, as the planning repo had
    /// it at `commit`, replacing an earlier verdict on the same content.
    ///
    /// # Errors
    /// Database errors.
    pub async fn record_intake(
        &self,
        project: &str,
        kind: ItemKind,
        key: &str,
        content_hash: &str,
        commit: &str,
        verdict: &IntakeVerdict,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "insert into intake_verdicts (project, kind, key, content_hash, commit_sha, verdict) \
             values ($1, $2, $3, $4, $5, $6) \
             on conflict (project, kind, key, content_hash) \
             do update set verdict = excluded.verdict, commit_sha = excluded.commit_sha, \
             at = now()",
        )
        .bind(project)
        .bind(kind.to_string())
        .bind(key)
        .bind(content_hash)
        .bind(commit)
        .bind(Jsonb(verdict))
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// The intake verdict on the content `content_hash` of an item; `None` when there is none.
    ///
    /// # Errors
    /// Database errors; an unreadable stored verdict is a decode error.
    pub async fn intake(
        &self,
        project: &str,
        kind: ItemKind,
        key: &str,
        content_hash: &str,
    ) -> Result<Option<StoredIntake>, StoreError> {
        let row: Option<(Json<IntakeVerdict>, Option<String>, OffsetDateTime)> = sqlx::query_as(
            "select verdict, commit_sha, at from intake_verdicts \
             where project = $1 and kind = $2 and key = $3 and content_hash = $4",
        )
        .bind(project)
        .bind(kind.to_string())
        .bind(key)
        .bind(content_hash)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|(verdict, commit, at)| StoredIntake {
            verdict: verdict.0,
            commit,
            at,
        }))
    }

    /// Records the verdict on pull request `number` of `repo`, replacing an earlier one; the
    /// merge commit, once recorded, stays.
    ///
    /// # Errors
    /// Database errors.
    pub async fn record_slicing(
        &self,
        repo: &str,
        number: u64,
        verdict: &SlicingVerdict,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "insert into slicing_verdicts (repo, number, verdict) values ($1, $2, $3) \
             on conflict (repo, number) do update set verdict = excluded.verdict, at = now()",
        )
        .bind(repo)
        .bind(to_db(number)?)
        .bind(Jsonb(verdict))
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// The verdict on pull request `number` of `repo`; `None` until it was reviewed.
    ///
    /// # Errors
    /// Database errors; an unreadable stored verdict is a decode error.
    pub async fn slicing(
        &self,
        repo: &str,
        number: u64,
    ) -> Result<Option<StoredSlicing>, StoreError> {
        let row: Option<(Json<SlicingVerdict>, Vec<String>, OffsetDateTime)> = sqlx::query_as(
            "select verdict, merge_commits, at from slicing_verdicts \
             where repo = $1 and number = $2",
        )
        .bind(repo)
        .bind(to_db(number)?)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|(verdict, commits, at)| StoredSlicing {
            verdict: verdict.0,
            commits,
            at,
        }))
    }

    /// Records a commit of the merge of slicing pull request `number` of `repo`: the poller does
    /// not take the stories it brings as a change by Jann (R-q). A merge leaves more than one
    /// such commit (the pull request's own and what the merge made, Ruling 11): each call adds one, in order.
    ///
    /// # Errors
    /// [`StoreError::Corrupt`] when the pull request has no verdict (Loom merges only after its
    /// review); database errors.
    pub async fn record_slicing_merge(
        &self,
        repo: &str,
        number: u64,
        commit: &str,
    ) -> Result<(), StoreError> {
        let done = sqlx::query(
            "update slicing_verdicts set \
             merge_commits = case when $3 = any(merge_commits) then merge_commits \
             else array_append(merge_commits, $3) end \
             where repo = $1 and number = $2",
        )
        .bind(repo)
        .bind(to_db(number)?)
        .bind(commit)
        .execute(&self.pool)
        .await?;
        if done.rows_affected() == 0 {
            return Err(StoreError::Corrupt {
                item: format!("pull request {repo}#{number}"),
                detail: "a merge is recorded for a pull request without a verdict".into(),
            });
        }
        Ok(())
    }

    /// The commits of Loom's own slicing merges into `repo`.
    ///
    /// # Errors
    /// Database errors.
    pub async fn slicing_merges(&self, repo: &str) -> Result<Vec<String>, StoreError> {
        let rows: Vec<(String,)> = sqlx::query_as(
            "select unnest(merge_commits) from slicing_verdicts where repo = $1 order by number",
        )
        .bind(repo)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows.into_iter().map(|(c,)| c).collect())
    }
}

fn to_db(number: u64) -> Result<i64, StoreError> {
    i64::try_from(number).map_err(|_| StoreError::Corrupt {
        item: format!("pull request #{number}"),
        detail: "the number does not fit a bigint".into(),
    })
}
