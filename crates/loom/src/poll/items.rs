//! The epics and stories of a read planning repo, with what the poller knows about each: its
//! mark, its content hash and its dependencies. An item whose files don't parse, or that
//! `loom plan check` reports an error on, is left out with a reason and the rest are kept (plan
//! Review Focus 3).

use std::collections::HashMap;
use std::path::Path;

use loom_core::reconcile::{Mark, SlicingMode};
use loom_core::state::{ItemKind, ItemRef};
use loom_plan::graph::{DependencyGraph, NodeId};
use loom_plan::model::{Origin, Slicing};
use loom_plan::repo::{Component, Epic, Initiative, PlanningRepo, Story};
use loom_plan::{Finding, Item, Severity, StoryAt, StoryHome, is_ready};

use super::hash::{content_and_names_hash, content_hash};

/// An epic or story as the planning repo has it now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Planned {
    /// The item.
    pub item: ItemRef,
    /// Whether Loom may start work on it.
    pub mark: Mark,
    /// The hash of its content (R-q): for an epic its file, its `tickets.toml` and the set of its
    /// story files' paths (not their text); for a story its file.
    pub hash: String,
    /// How an epic is sliced (its component's setting); `Auto` for a story.
    pub slicing: SlicingMode,
    /// A story with `origin: compliance`.
    pub compliance: bool,
    /// The keys a story waits for, `after` and `needs` as the dependency graph has them, epic
    /// prerequisites included; empty for an epic.
    pub waits_for: Vec<String>,
    /// The epic has stories that are left out of the poll for errors in the planning repo; `false`
    /// for a story.
    pub stories_left_out: bool,
    /// The repo-relative path that holds the item: an epic's folder, a story's file.
    pub scope: String,
}

/// An item left out of the facts, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skipped {
    /// Its key, when it has one.
    pub key: Option<String>,
    /// The file or folder it is about.
    pub path: String,
    /// Why it is left out.
    pub reason: String,
    /// The planning repo has an error there, or in what it depends on; `false` for a story that is
    /// only listed in `tickets.toml` and not written yet.
    pub error: bool,
}

/// The items of `repo`, read from the work tree at `root`.
pub(super) fn plan(
    project: &str,
    root: &Path,
    repo: &PlanningRepo,
) -> (Vec<Planned>, Vec<Skipped>) {
    let findings = loom_plan::check(repo);
    let mut errors: HashMap<&str, Vec<&Finding>> = HashMap::new();
    for finding in findings.iter().filter(|f| f.severity == Severity::Error) {
        errors
            .entry(finding.path.as_str())
            .or_default()
            .push(finding);
    }
    let mut walk = Walk {
        project,
        root,
        errors,
        graph: DependencyGraph::of(repo),
        planned: Vec::new(),
        skipped: Vec::new(),
    };
    for component in &repo.components {
        walk.component(component);
    }
    walk.shared_keys();
    walk.unread_files(repo);
    walk.mark_incomplete_epics();
    (walk.planned, walk.skipped)
}

struct Walk<'a> {
    project: &'a str,
    root: &'a Path,
    errors: HashMap<&'a str, Vec<&'a Finding>>,
    graph: DependencyGraph,
    planned: Vec<Planned>,
    skipped: Vec<Skipped>,
}

/// The part of a component's settings the items need; `None` when `component.toml` is unreadable.
type Settings = Option<SlicingMode>;

impl Walk<'_> {
    fn component(&mut self, component: &Component) {
        let settings: Settings = component
            .settings
            .as_ref()
            .map(|s| match s.component.slicing {
                Slicing::Auto => SlicingMode::Auto,
                Slicing::Review => SlicingMode::Review,
            });
        for story in &component.backlog {
            let at = StoryAt {
                component,
                home: StoryHome::Backlog,
                story,
            };
            self.story(settings, &at, None);
        }
        if let Some(initiative) = &component.initiative {
            self.initiative(component, settings, initiative);
        }
    }

    fn initiative(&mut self, component: &Component, settings: Settings, initiative: &Initiative) {
        for epic in &initiative.epics {
            self.epic(component, settings, initiative, epic);
        }
        // Stories directly in an initiative without epics are not Loom's to run in P05 (D4 takes
        // backlog stories only).
        for child in &initiative.children {
            self.initiative(component, settings, child);
        }
    }

    /// Leaves out every item whose key another item carries too: which one a state belongs to is
    /// not known.
    fn shared_keys(&mut self) {
        let mut count: HashMap<String, usize> = HashMap::new();
        let keys = self
            .planned
            .iter()
            .map(|p| &p.item.key)
            .chain(self.skipped.iter().filter_map(|s| s.key.as_ref()));
        for key in keys {
            *count.entry(key.clone()).or_default() += 1;
        }
        let (shared, kept): (Vec<Planned>, Vec<Planned>) = std::mem::take(&mut self.planned)
            .into_iter()
            .partition(|p| count.get(&p.item.key).is_some_and(|n| *n > 1));
        self.planned = kept;
        for p in shared {
            self.skip(
                Some(&p.item.key),
                &p.scope,
                "another epic or story has the same key".to_owned(),
            );
        }
    }

    /// Notes the ticket files that did not read at all (no item came of them, so no item can be
    /// named): with a note of this kind the poll cannot say that an item with a state is gone.
    fn unread_files(&mut self, repo: &PlanningRepo) {
        for finding in repo
            .read_findings
            .iter()
            .filter(|f| f.severity == Severity::Error)
        {
            let ticket = finding.path.contains("/backlog/") || finding.path.contains("/tickets");
            let known = self.skipped.iter().any(|s| {
                finding.path == s.path || finding.path.starts_with(&format!("{}/", s.path))
            });
            if ticket && !known {
                self.skip(
                    None,
                    &finding.path,
                    format!(
                        "`loom plan check` reports {}: {}",
                        finding.rule.name(),
                        finding.message
                    ),
                );
            }
        }
    }

    fn skip(&mut self, key: Option<&str>, path: &str, reason: String) {
        self.skipped.push(Skipped {
            key: key.map(str::to_owned),
            path: path.to_owned(),
            reason,
            error: true,
        });
    }

    /// Notes at each epic whether errors left out stories of it. After everything that skips.
    fn mark_incomplete_epics(&mut self) {
        for epic in &mut self.planned {
            let folder = format!("{}/", epic.scope);
            epic.stories_left_out = epic.item.kind == ItemKind::Epic
                && self
                    .skipped
                    .iter()
                    .any(|s| s.error && s.path.starts_with(&folder));
        }
    }

    /// The reason the errors on `paths` give, `None` when there are none.
    fn broken(&self, paths: &[&str]) -> Option<String> {
        let found: Vec<String> = paths
            .iter()
            .filter_map(|p| self.errors.get(p))
            .flatten()
            .map(|f| format!("{}: {}", f.rule.name(), f.message))
            .collect();
        (!found.is_empty()).then(|| format!("`loom plan check` reports {}", found.join("; ")))
    }

    fn epic(
        &mut self,
        component: &Component,
        settings: Settings,
        initiative: &Initiative,
        epic: &Epic,
    ) {
        let key = epic.key().map(ToString::to_string);
        let breakdown = format!("{}/tickets/tickets.toml", epic.path);
        let (Some(key), Some(file)) = (&key, &epic.file) else {
            let reason = self
                .broken(&[&epic.path, &breakdown])
                .unwrap_or_else(|| "it has no key or its epic file does not read".to_owned());
            return self.skip_epic(key.as_deref(), epic, reason);
        };
        let Some(slicing) = settings else {
            return self.skip_epic(
                Some(key),
                epic,
                "its component.toml does not read".to_owned(),
            );
        };
        if let Some(reason) = self.broken(&[&file.path, &breakdown]) {
            return self.skip_epic(Some(key), epic, reason);
        }
        // Its file and `tickets.toml` by their bytes, its stories by the set of their paths: a
        // story edited after it was queued is taken as it is (R-q) and sends no epic back.
        let mut files = vec![file.path.clone()];
        if self.root.join(&breakdown).is_file() {
            files.push(breakdown);
        }
        let stories: Vec<String> = epic
            .stories
            .iter()
            .filter_map(|s| s.file.as_ref().map(|f| f.path.clone()))
            .collect();
        let hash = match content_and_names_hash(self.root, &files, &stories) {
            Ok(hash) => hash,
            Err(e) => return self.skip_epic(Some(key), epic, e.to_string()),
        };
        self.planned.push(Planned {
            item: ItemRef {
                project: self.project.to_owned(),
                kind: ItemKind::Epic,
                key: key.clone(),
                component: component.id.clone(),
                epic: None,
            },
            mark: mark(epic.is_dropped(), Item::Epic(epic)),
            hash,
            slicing,
            compliance: false,
            waits_for: Vec::new(),
            stories_left_out: false,
            scope: epic.path.clone(),
        });
        for story in &epic.stories {
            let at = StoryAt {
                component,
                home: StoryHome::Epic(initiative, epic),
                story,
            };
            self.story(settings, &at, Some(key));
        }
    }

    /// Leaves an epic out, and with it its stories: without the epic they have no place.
    fn skip_epic(&mut self, key: Option<&str>, epic: &Epic, reason: String) {
        self.skip(key, &epic.path, reason);
        let epic_name = key.unwrap_or(&epic.slug).to_owned();
        for story in &epic.stories {
            let story_key = story.key().map(ToString::to_string);
            self.skip(
                story_key.as_deref(),
                &story.path(),
                format!("its epic {epic_name} is left out"),
            );
        }
    }

    fn story(&mut self, settings: Settings, at: &StoryAt<'_>, epic: Option<&str>) {
        let story: &Story = at.story;
        let path = story.path();
        let Some(key) = story.key().map(ToString::to_string) else {
            let reason = self
                .broken(&[&path])
                .unwrap_or_else(|| "it has no key".to_owned());
            return self.skip(None, &path, reason);
        };
        if settings.is_none() {
            return self.skip(
                Some(&key),
                &path,
                "its component.toml does not read".to_owned(),
            );
        }
        let Some(file) = &story.file else {
            let broken = self.broken(&[&path]);
            self.skipped.push(Skipped {
                key: Some(key),
                path,
                error: broken.is_some(),
                reason: broken.unwrap_or_else(|| "it has no story file yet".to_owned()),
            });
            return;
        };
        if let Some(reason) = self.broken(&[&file.path]) {
            return self.skip(Some(&key), &file.path, reason);
        }
        let hash = match content_hash(self.root, std::slice::from_ref(&file.path)) {
            Ok(hash) => hash,
            Err(e) => return self.skip(Some(&key), &file.path, e.to_string()),
        };
        let waits_for = self
            .graph
            .waits_for(&NodeId::new(&key))
            .iter()
            .map(|n| n.as_str().to_owned())
            .collect();
        self.planned.push(Planned {
            item: ItemRef {
                project: self.project.to_owned(),
                kind: ItemKind::Story,
                key,
                component: at.component.id.clone(),
                epic: epic.map(str::to_owned),
            },
            mark: mark(story.is_dropped(), Item::Story(at)),
            hash,
            slicing: SlicingMode::Auto,
            compliance: file.front.origin == Some(Origin::Compliance),
            waits_for,
            stories_left_out: false,
            scope: file.path.clone(),
        });
    }
}

/// The mark of an item: `loom_plan::is_ready` says whether it is ready, so a story without a mark
/// of its own is ready in a ready epic (P01 §5.4).
fn mark(dropped: bool, item: Item<'_>) -> Mark {
    if dropped {
        Mark::Dropped
    } else if is_ready(item) {
        Mark::Ready
    } else {
        Mark::Paused
    }
}
