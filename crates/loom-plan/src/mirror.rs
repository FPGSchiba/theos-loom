//! Rendering the `_state/` mirror files from a snapshot of epic and story states (spec §5.5).

use std::collections::{BTreeMap, BTreeSet};

use loom_core::component::ComponentSnapshot;
use loom_core::state::{EpicState, ItemKind, ItemSnapshot, ItemStatus, StoryState};

use crate::model::{ComponentMirror, Format, Key, StateMirror};
use crate::repo::{Initiative, PlanningRepo, Story};

/// The keys the repo has: epics per component, stories per component and epic (`None` for
/// stories outside any epic).
#[derive(Default)]
struct RepoKeys {
    epics: BTreeSet<(String, String)>,
    stories: BTreeSet<(String, Option<String>, String)>,
}

impl RepoKeys {
    fn of(repo: &PlanningRepo) -> RepoKeys {
        let mut keys = RepoKeys::default();
        for component in &repo.components {
            keys.add_stories(&component.id, None, &component.backlog);
            if let Some(initiative) = &component.initiative {
                keys.add_initiative(&component.id, initiative);
            }
        }
        keys
    }

    fn add_initiative(&mut self, component: &str, initiative: &Initiative) {
        self.add_stories(component, None, &initiative.stories);
        for epic in &initiative.epics {
            if let Some(key) = epic.key() {
                self.epics.insert((component.to_owned(), key.to_string()));
                self.add_stories(component, Some(&key.to_string()), &epic.stories);
            }
        }
        for child in &initiative.children {
            self.add_initiative(component, child);
        }
    }

    fn add_stories(&mut self, component: &str, epic: Option<&str>, stories: &[Story]) {
        for key in stories.iter().filter_map(Story::key) {
            self.stories.insert((
                component.to_owned(),
                epic.map(str::to_owned),
                key.to_string(),
            ));
        }
    }
}

/// One file under construction: the epic's state and its stories.
#[derive(Default)]
struct Pending {
    epic: Option<EpicState>,
    stories: BTreeMap<Key, StoryState>,
}

/// Renders the mirror files for `items`: repo-relative `/` paths to file text.
///
/// Only items the repo has are rendered (P01 R-p): an epic whose key an epic of its component
/// carries, a story whose key a story of its component carries under the epic with the stored
/// epic key (outside any epic when that is `None`). The files are
/// `_state/<component>/<epic key>.toml` and `_state/<component>/backlog.toml`. A story in an epic
/// is rendered only with its epic's state, so a story whose epic is not in `items` is left out.
/// Items of another project than the repo's are ignored; a repo without readable `loom.toml`
/// renders nothing. The output depends on the set of items only, not on their order.
#[must_use]
pub fn render(items: &[ItemSnapshot], repo: &PlanningRepo) -> BTreeMap<String, String> {
    let Some(settings) = &repo.settings else {
        return BTreeMap::new();
    };
    let keys = RepoKeys::of(repo);
    let items: Vec<&ItemSnapshot> = items
        .iter()
        .filter(|snapshot| snapshot.item.project == settings.project.id)
        .collect();
    let mut files: BTreeMap<String, Pending> = BTreeMap::new();

    for snapshot in &items {
        let item = &snapshot.item;
        if let (ItemKind::Epic, ItemStatus::Epic(status)) = (item.kind, snapshot.status)
            && keys
                .epics
                .contains(&(item.component.clone(), item.key.clone()))
        {
            files
                .entry(path(&item.component, &item.key))
                .or_default()
                .epic = Some(status.state());
        }
    }
    for snapshot in &items {
        let item = &snapshot.item;
        let ItemStatus::Story(status) = snapshot.status else {
            continue;
        };
        let known =
            keys.stories
                .contains(&(item.component.clone(), item.epic.clone(), item.key.clone()));
        let Ok(key) = item.key.parse::<Key>() else {
            continue;
        };
        if item.kind != ItemKind::Story || !known {
            continue;
        }
        let name = item.epic.as_deref().unwrap_or("backlog");
        let file = path(&item.component, name);
        match (&item.epic, files.get_mut(&file)) {
            (Some(_), None) => {}
            (_, Some(pending)) => {
                pending.stories.insert(key, status.state());
            }
            (None, None) => {
                files
                    .entry(file)
                    .or_default()
                    .stories
                    .insert(key, status.state());
            }
        }
    }

    files
        .into_iter()
        .filter_map(|(path, pending)| {
            let mirror = StateMirror {
                format: Format,
                epic: pending.epic,
                stories: pending.stories,
            };
            match toml::to_string(&mirror) {
                Ok(text) => Some((path, text)),
                Err(error) => {
                    tracing::error!(%path, %error, "a state mirror did not serialize");
                    None
                }
            }
        })
        .collect()
}

fn path(component: &str, name: &str) -> String {
    format!("_state/{component}/{name}.toml")
}

/// Renders `_state/<component>/component.toml` for each of `components`: repo-relative `/` paths
/// to file text.
///
/// Only components of the repo's project that have a folder in `repo` are rendered (a status of a
/// removed component is left out). The output depends on the set of snapshots only.
#[must_use]
pub fn render_components(
    components: &[ComponentSnapshot],
    repo: &PlanningRepo,
) -> BTreeMap<String, String> {
    let Some(settings) = &repo.settings else {
        return BTreeMap::new();
    };
    components
        .iter()
        .filter(|snapshot| snapshot.component.project == settings.project.id)
        .filter(|snapshot| {
            repo.components
                .iter()
                .any(|c| c.id == snapshot.component.component)
        })
        .filter_map(|snapshot| {
            let component = &snapshot.component.component;
            let path = path(component, "component");
            match ComponentMirror::new(snapshot.status.clone()).render() {
                Ok(text) => Some((path, text)),
                Err(error) => {
                    tracing::error!(%path, %error, "a component mirror did not serialize");
                    None
                }
            }
        })
        .collect()
}
