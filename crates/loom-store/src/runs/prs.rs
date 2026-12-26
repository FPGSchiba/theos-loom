//! The pull requests of stories: which story, which run, and how far it is.

use loom_core::run::RunId;
use loom_core::state::{ItemKind, ItemRef};
use uuid::Uuid;

use super::RunStore;
use crate::StoreError;

/// How far a story's pull request is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrState {
    /// Open.
    Open,
    /// Merged.
    Merged,
    /// Closed without a merge.
    Closed,
}

impl PrState {
    fn name(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Merged => "merged",
            Self::Closed => "closed",
        }
    }
}

/// A recorded pull request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrRow {
    /// The repository, `owner/name`.
    pub repo: String,
    /// The pull request's number.
    pub number: u64,
    /// The story's project.
    pub project: String,
    /// The story's key.
    pub story: String,
    /// The run that opened it.
    pub run: RunId,
    /// Its state.
    pub state: PrState,
}

type PrTuple = (String, i64, String, String, Uuid, String);

impl RunStore {
    /// Records that `run` opened pull request `number` of `repo` for `story`, open.
    ///
    /// # Errors
    /// Database errors; a pull request recorded twice is a unique violation.
    pub async fn pr(
        &self,
        repo: &str,
        number: u64,
        story: &ItemRef,
        run: RunId,
    ) -> Result<(), StoreError> {
        sqlx::query(
            "insert into story_prs (repo, number, project, story_key, run_id) \
             values ($1, $2, $3, $4, $5)",
        )
        .bind(repo)
        .bind(to_db(number)?)
        .bind(&story.project)
        .bind(&story.key)
        .bind(run.0)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// The recorded pull request; `None` for one Loom did not open.
    ///
    /// # Errors
    /// [`StoreError::Corrupt`] for an unknown state; database errors.
    pub async fn pr_for(&self, repo: &str, number: u64) -> Result<Option<PrRow>, StoreError> {
        let row: Option<PrTuple> = sqlx::query_as(
            "select repo, number, project, story_key, run_id, state from story_prs \
             where repo = $1 and number = $2",
        )
        .bind(repo)
        .bind(to_db(number)?)
        .fetch_optional(&self.pool)
        .await?;
        row.map(row_of).transpose()
    }

    /// The pull requests of an item's runs, oldest run first: a story's, or an epic's slicing
    /// pull requests (recorded with [`RunStore::pr`] under the epic).
    ///
    /// # Errors
    /// [`StoreError::Corrupt`] for an unknown state; database errors.
    pub async fn prs_of(
        &self,
        project: &str,
        kind: ItemKind,
        key: &str,
    ) -> Result<Vec<PrRow>, StoreError> {
        let rows: Vec<PrTuple> = sqlx::query_as(
            "select p.repo, p.number, p.project, p.story_key, p.run_id, p.state \
             from story_prs p join runs r on r.id = p.run_id \
             where p.project = $1 and p.story_key = $2 and r.kind = $3 \
             order by r.started_at, p.number",
        )
        .bind(project)
        .bind(key)
        .bind(kind.to_string())
        .fetch_all(&self.pool)
        .await?;
        rows.into_iter().map(row_of).collect()
    }

    /// Sets the state of a recorded pull request.
    ///
    /// # Errors
    /// Database errors.
    pub async fn pr_state(
        &self,
        repo: &str,
        number: u64,
        state: PrState,
    ) -> Result<(), StoreError> {
        sqlx::query("update story_prs set state = $3 where repo = $1 and number = $2")
            .bind(repo)
            .bind(to_db(number)?)
            .bind(state.name())
            .execute(&self.pool)
            .await?;
        Ok(())
    }
}

fn to_db(number: u64) -> Result<i64, StoreError> {
    i64::try_from(number).map_err(|_| StoreError::Corrupt {
        item: format!("pull request #{number}"),
        detail: "the number does not fit a bigint".into(),
    })
}

fn row_of((repo, number, project, story, run, state): PrTuple) -> Result<PrRow, StoreError> {
    let number = u64::try_from(number).map_err(|_| StoreError::Corrupt {
        item: format!("pull request {repo}#{number}"),
        detail: "a negative number".into(),
    })?;
    let state = match state.as_str() {
        "open" => PrState::Open,
        "merged" => PrState::Merged,
        "closed" => PrState::Closed,
        other => {
            return Err(StoreError::Corrupt {
                item: format!("pull request {repo}#{number}"),
                detail: format!("unknown state `{other}`"),
            });
        }
    };
    Ok(PrRow {
        repo,
        number,
        project,
        story,
        run: RunId(run),
        state,
    })
}
