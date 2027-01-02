//! Compliance story records (spec P06 §5.9, R-o, R-p).

use std::collections::BTreeSet;

use loom_core::component::{ComponentRef, StoryKind};
use sqlx::FromRow;
use sqlx::postgres::PgArguments;
use sqlx::query::Query;
use sqlx::{PgPool, Postgres};
use time::OffsetDateTime;

use super::{ComplianceStory, ComponentStore, NewComplianceStory, StoryClose};
use crate::StoreError;
use crate::state::{name_of, parse_name};
use crate::worker_text::text;

const OPEN_CONSTRAINT: &str = "compliance_stories_open_key";

const COLUMNS: &str = "id, project, component, kind, key, rules, text, path, blob, pushed_at, \
    closed, dropped_in_git";

/// A row of `compliance_stories`.
#[derive(Debug, FromRow)]
struct StoryRow {
    id: i64,
    project: String,
    component: String,
    kind: String,
    key: String,
    rules: Vec<String>,
    text: String,
    path: Option<String>,
    blob: Option<String>,
    pushed_at: Option<OffsetDateTime>,
    closed: Option<String>,
    dropped_in_git: bool,
}

impl StoryRow {
    fn into_story(self) -> Result<ComplianceStory, StoreError> {
        let corrupt = |detail: String| StoreError::Corrupt {
            item: format!("{}/story/{}", self.project, self.key),
            detail,
        };
        let kind = parse_name::<StoryKind>(&self.kind)
            .ok_or_else(|| corrupt(format!("unknown story kind {}", self.kind)))?;
        let closed = match &self.closed {
            None => None,
            Some(name) => Some(
                parse_name::<StoryClose>(name)
                    .ok_or_else(|| corrupt(format!("unknown close {name}")))?,
            ),
        };
        Ok(ComplianceStory {
            id: self.id,
            component: ComponentRef {
                project: self.project,
                component: self.component,
            },
            kind,
            key: self.key,
            rules: self.rules.into_iter().collect::<BTreeSet<_>>(),
            text: self.text,
            path: self.path,
            blob: self.blob,
            pushed_at: self.pushed_at,
            closed,
            dropped_in_git: self.dropped_in_git,
        })
    }
}

fn collect(rows: Vec<StoryRow>) -> Result<Vec<ComplianceStory>, StoreError> {
    rows.into_iter().map(StoryRow::into_story).collect()
}

/// Runs an update that must touch the story `id`.
async fn update_one(
    pool: &PgPool,
    id: i64,
    query: Query<'_, Postgres, PgArguments>,
) -> Result<(), StoreError> {
    if query.execute(pool).await?.rows_affected() == 0 {
        Err(StoreError::NoSuchStory { id })
    } else {
        Ok(())
    }
}

impl ComponentStore {
    /// Records a story as open and not yet pushed.
    ///
    /// # Errors
    /// [`StoreError::StoryOpen`] when the component has an open story of that kind (R-o);
    /// database errors.
    pub async fn open_story(
        &self,
        story: &NewComplianceStory,
    ) -> Result<ComplianceStory, StoreError> {
        let c = &story.component;
        let kind = name_of(&story.kind)?;
        let rules: Vec<&String> = story.rules.iter().collect();
        let inserted: Result<StoryRow, sqlx::Error> = sqlx::query_as(&format!(
            "insert into compliance_stories (project, component, kind, key, rules, text) \
             values ($1, $2, $3, $4, $5, $6) returning {COLUMNS}"
        ))
        .bind(&c.project)
        .bind(&c.component)
        .bind(&kind)
        .bind(&story.key)
        .bind(rules)
        .bind(text(&story.text))
        .fetch_one(&self.pool)
        .await;
        match inserted {
            Ok(row) => row.into_story(),
            Err(sqlx::Error::Database(db))
                if db.code().as_deref() == Some("23505")
                    && db.constraint() == Some(OPEN_CONSTRAINT) =>
            {
                Err(StoreError::StoryOpen {
                    project: c.project.clone(),
                    component: c.component.clone(),
                    kind,
                })
            }
            Err(e) => Err(e.into()),
        }
    }

    /// The open stories of a component, oldest first.
    ///
    /// # Errors
    /// [`StoreError::Corrupt`] for an unreadable row; database errors.
    pub async fn open_stories(
        &self,
        component: &ComponentRef,
    ) -> Result<Vec<ComplianceStory>, StoreError> {
        collect(
            sqlx::query_as(&format!(
                "select {COLUMNS} from compliance_stories \
                 where project = $1 and component = $2 and closed is null order by id"
            ))
            .bind(&component.project)
            .bind(&component.component)
            .fetch_all(&self.pool)
            .await?,
        )
    }

    /// The key of every story recorded for a project, open or closed, pushed or not: keys the
    /// planning repo may not show yet, which a new story's key must not repeat.
    ///
    /// # Errors
    /// Database errors.
    pub async fn story_keys(&self, project: &str) -> Result<Vec<String>, StoreError> {
        Ok(
            sqlx::query_scalar("select key from compliance_stories where project = $1 order by id")
                .bind(project)
                .fetch_all(&self.pool)
                .await?,
        )
    }

    /// The open stories of a project that were recorded but not pushed yet.
    ///
    /// # Errors
    /// [`StoreError::Corrupt`] for an unreadable row; database errors.
    pub async fn to_push(&self, project: &str) -> Result<Vec<ComplianceStory>, StoreError> {
        collect(
            sqlx::query_as(&format!(
                "select {COLUMNS} from compliance_stories \
                 where project = $1 and closed is null and pushed_at is null order by id"
            ))
            .bind(project)
            .fetch_all(&self.pool)
            .await?,
        )
    }

    /// Records where and as which blob a story was pushed.
    ///
    /// # Errors
    /// [`StoreError::NoSuchStory`] when it does not exist or was pushed already; database errors.
    pub async fn mark_pushed(&self, id: i64, path: &str, blob: &str) -> Result<(), StoreError> {
        let query = sqlx::query(
            "update compliance_stories set path = $2, blob = $3, pushed_at = now() \
             where id = $1 and pushed_at is null",
        )
        .bind(id)
        .bind(path)
        .bind(blob);
        update_one(&self.pool, id, query).await
    }

    /// Closes an open story.
    ///
    /// # Errors
    /// [`StoreError::NoSuchStory`] when it does not exist or is closed already; database errors.
    pub async fn close(&self, id: i64, how: StoryClose) -> Result<(), StoreError> {
        let query = sqlx::query(
            "update compliance_stories set closed = $2, closed_at = now() \
             where id = $1 and closed is null",
        )
        .bind(id)
        .bind(name_of(&how)?);
        update_one(&self.pool, id, query).await
    }

    /// The stories of a project closed as passed, pushed, and not yet dropped in git (R-p).
    ///
    /// # Errors
    /// [`StoreError::Corrupt`] for an unreadable row; database errors.
    pub async fn to_drop(&self, project: &str) -> Result<Vec<ComplianceStory>, StoreError> {
        collect(
            sqlx::query_as(&format!(
                "select {COLUMNS} from compliance_stories \
                 where project = $1 and closed = 'passed' and pushed_at is not null \
                 and not dropped_in_git order by id"
            ))
            .bind(project)
            .fetch_all(&self.pool)
            .await?,
        )
    }

    /// The stories of a project closed as passed whose push was never recorded and that are not
    /// settled yet: a push may have reached git before Loom stopped, so the state sync looks
    /// for their files once.
    ///
    /// # Errors
    /// [`StoreError::Corrupt`] for an unreadable row; database errors.
    pub async fn passed_unpushed(&self, project: &str) -> Result<Vec<ComplianceStory>, StoreError> {
        collect(
            sqlx::query_as(&format!(
                "select {COLUMNS} from compliance_stories \
                 where project = $1 and closed = 'passed' and pushed_at is null \
                 and not dropped_in_git order by id"
            ))
            .bind(project)
            .fetch_all(&self.pool)
            .await?,
        )
    }

    /// Records that a story closed as passed never reached git, so git needs nothing of it.
    ///
    /// # Errors
    /// [`StoreError::NoSuchStory`] when it does not exist, is not closed as passed or was
    /// pushed; database errors.
    pub async fn settle_unpushed(&self, id: i64) -> Result<(), StoreError> {
        let query = sqlx::query(
            "update compliance_stories set dropped_in_git = true \
             where id = $1 and closed = 'passed' and pushed_at is null",
        )
        .bind(id);
        update_one(&self.pool, id, query).await
    }

    /// Records that Loom set `status: dropped` in git for the story.
    ///
    /// # Errors
    /// [`StoreError::NoSuchStory`] when it does not exist; database errors.
    pub async fn mark_dropped(&self, id: i64) -> Result<(), StoreError> {
        let query =
            sqlx::query("update compliance_stories set dropped_in_git = true where id = $1")
                .bind(id);
        update_one(&self.pool, id, query).await
    }
}
