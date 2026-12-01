//! The compliance stories of one flush (spec P06 §5.11): which files are added, which are
//! dropped, and what is recorded in the store once the push is through.
//!
//! Loom writes a story only where `HEAD` (the fetched `main`) has no file, takes a file that
//! holds the recorded text as its own earlier push, and drops a story only while its blob at
//! `HEAD` is the recorded one. Nothing else in the planning repo is touched.

use std::collections::BTreeSet;
use std::path::Path;

use loom_gate::compliance::{drop_story, is_story_path, story_path};
use loom_store::component::{ComplianceStory, ComponentStore};

use super::SyncError;
use super::git_ops::{self, Allowed};

/// A story file the flush adds.
#[derive(Debug)]
struct Added {
    story: ComplianceStory,
    path: String,
}

/// A story file the flush edits to `status: dropped`.
#[derive(Debug)]
struct Dropped {
    id: i64,
    path: String,
    text: String,
}

/// What one flush does about compliance stories, decided against the fetched `main`.
#[derive(Debug, Default)]
pub(super) struct StoryWork {
    added: Vec<Added>,
    dropped: Vec<Dropped>,
    /// Stories whose file is already on `main` with the recorded text: `(id, path, blob)`.
    found: Vec<(i64, String, String)>,
    /// Stories whose file on `main` is already the dropped text.
    found_dropped: Vec<i64>,
}

impl StoryWork {
    /// Decides the work of this flush. Call after the clone was reset to the remote.
    ///
    /// # Errors
    /// [`SyncError::OutsideState`] when a recorded path is no compliance story path: nothing is
    /// written then. Store and git errors.
    pub(super) async fn plan(
        store: &ComponentStore,
        project: &str,
        clone: &Path,
    ) -> Result<(StoryWork, Allowed), SyncError> {
        let mut work = StoryWork::default();
        let mut taken = BTreeSet::new();
        let mut candidates = Vec::new();
        for story in store.to_push(project).await? {
            candidates.push(story_path(&story.component.component, story.kind, 1));
            work.plan_push(clone, story, &mut taken).await?;
        }
        let to_drop = store.to_drop(project).await?;
        let recorded: Vec<String> = to_drop.iter().filter_map(|s| s.path.clone()).collect();
        for story in to_drop {
            work.plan_drop(clone, story).await?;
        }
        candidates.extend(recorded);
        let allowed = Allowed {
            added: work.added.iter().map(|a| a.path.clone()).collect(),
            dropped: work.dropped.iter().map(|d| d.path.clone()).collect(),
        };
        // Every path a record names must be a story path, also one that needs no write now.
        let shaped = Allowed {
            added: candidates
                .iter()
                .filter(|p| is_story_path(p))
                .cloned()
                .collect(),
            dropped: BTreeSet::new(),
        };
        git_ops::check_allowed(&candidates, &shaped)?;
        Ok((work, allowed))
    }

    async fn plan_push(
        &mut self,
        clone: &Path,
        story: ComplianceStory,
        taken: &mut BTreeSet<String>,
    ) -> Result<(), SyncError> {
        for n in 1u32.. {
            let path = story_path(&story.component.component, story.kind, n);
            if !is_story_path(&path) {
                // The caller's shape check reports it.
                return Ok(());
            }
            if taken.contains(&path) {
                continue;
            }
            match git_ops::show_at_head(clone, &path).await? {
                None => {
                    taken.insert(path.clone());
                    self.added.push(Added { story, path });
                    return Ok(());
                }
                Some(bytes) if String::from_utf8_lossy(&bytes) == story.text => {
                    let blob = git_ops::blob_at_head(clone, &path).await?;
                    if let Some(blob) = blob {
                        self.found.push((story.id, path, blob));
                    }
                    return Ok(());
                }
                Some(_) => {}
            }
        }
        Ok(())
    }

    async fn plan_drop(&mut self, clone: &Path, story: ComplianceStory) -> Result<(), SyncError> {
        let (Some(path), Some(recorded)) = (&story.path, &story.blob) else {
            return Ok(());
        };
        if !is_story_path(path) {
            return Ok(());
        }
        let Some(bytes) = git_ops::show_at_head(clone, path).await? else {
            return Ok(());
        };
        let text = String::from_utf8_lossy(&bytes).into_owned();
        if git_ops::blob_at_head(clone, path).await?.as_ref() == Some(recorded) {
            let dropped = drop_story(&text);
            if dropped != text {
                self.dropped.push(Dropped {
                    id: story.id,
                    path: path.clone(),
                    text: dropped,
                });
            }
        } else if text == drop_story(&story.text) {
            // Loom's own drop reached `main`, but the record of it did not.
            self.found_dropped.push(story.id);
        }
        Ok(())
    }

    /// The paths the flush adds and edits.
    pub(super) fn paths(&self) -> Vec<String> {
        let added = self.added.iter().map(|a| a.path.clone());
        added
            .chain(self.dropped.iter().map(|d| d.path.clone()))
            .collect()
    }

    /// Lines for the commit message: the stories it adds and drops.
    pub(super) fn notes(&self) -> Vec<String> {
        let mut notes = Vec::new();
        if !self.added.is_empty() {
            let keys: Vec<&str> = self.added.iter().map(|a| a.story.key.as_str()).collect();
            notes.push(format!("Compliance stories added: {}", keys.join(", ")));
        }
        if !self.dropped.is_empty() {
            let paths: Vec<&str> = self.dropped.iter().map(|d| d.path.as_str()).collect();
            notes.push(format!("Compliance stories dropped: {}", paths.join(", ")));
        }
        notes
    }

    /// Writes the story files into the clone.
    ///
    /// # Errors
    /// File errors.
    pub(super) fn write(&self, clone: &Path) -> Result<(), SyncError> {
        let files = self
            .added
            .iter()
            .map(|a| (&a.path, &a.story.text))
            .chain(self.dropped.iter().map(|d| (&d.path, &d.text)));
        for (path, text) in files {
            let target = clone.join(path);
            std::fs::create_dir_all(target.parent().unwrap_or(clone))?;
            std::fs::write(target, text)?;
        }
        Ok(())
    }

    /// Records what is now true in git: stories found on `main` always, stories this flush added
    /// and dropped only when `pushed`.
    ///
    /// # Errors
    /// Store and git errors.
    pub(super) async fn record(
        &self,
        store: &ComponentStore,
        clone: &Path,
        pushed: bool,
    ) -> Result<(), SyncError> {
        for (id, path, blob) in &self.found {
            store.mark_pushed(*id, path, blob).await?;
        }
        for id in &self.found_dropped {
            store.mark_dropped(*id).await?;
        }
        if pushed {
            for added in &self.added {
                let blob = git_ops::hash_object(clone, &added.path).await?;
                store
                    .mark_pushed(added.story.id, &added.path, &blob)
                    .await?;
            }
            for dropped in &self.dropped {
                store.mark_dropped(dropped.id).await?;
            }
        }
        Ok(())
    }
}
