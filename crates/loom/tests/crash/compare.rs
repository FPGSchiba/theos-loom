//! The end state of a run, as the crash test compares it (spec P02 §5.7, step 3).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{Debug, Write as _};
use std::path::Path;

use loom_core::state::{Actor, Cause, ItemRef, ItemStatus};
use loom_store::state::{StateStore, StoredEvent};

use crate::common::BRANCH;
use crate::git;
use crate::script::{JANN_FILE, PROJECT};

/// An event without what differs from run to run (its id and time).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    /// The item.
    pub item: ItemRef,
    /// Its place in the item's events.
    pub seq: i32,
    /// The status before, with the state a blocked item left.
    pub from: Option<ItemStatus>,
    /// The status after, with the state a blocked item left.
    pub to: ItemStatus,
    /// Who moved it.
    pub actor: Actor,
    /// Why.
    pub cause: Cause,
    /// The request's idempotency key.
    pub idempotency_key: String,
}

impl From<StoredEvent> for Event {
    fn from(e: StoredEvent) -> Self {
        Self {
            item: e.item,
            seq: e.seq,
            from: e.from,
            to: e.to,
            actor: e.actor,
            cause: e.cause,
            idempotency_key: e.idempotency_key,
        }
    }
}

/// The end state of a run: the store, the remote's `_state/`, Loom's commits and Jann's file.
#[derive(Debug, PartialEq, Eq)]
pub struct State {
    /// Every item's events, by `kind/key`.
    pub events: BTreeMap<String, Vec<Event>>,
    /// Every item's current status, by `kind/key`.
    pub current: BTreeMap<String, ItemStatus>,
    /// The remote's `_state/` tree: path to text.
    pub remote_state_tree: BTreeMap<String, String>,
    /// The top directories of every path a commit by Loom on the remote touches; `{"_state"}`
    /// when every commit kept to the state directory.
    pub loom_commit_paths: BTreeSet<String>,
    /// Jann's file on the remote, byte for byte (the blob, not a working copy).
    pub jann_file: Option<String>,
}

impl State {
    /// Reads the state of `store` and of the bare `remote`.
    pub async fn read(store: &StateStore, remote: &Path) -> anyhow::Result<State> {
        let mut events = BTreeMap::new();
        let mut current = BTreeMap::new();
        for snapshot in store.snapshot(PROJECT).await? {
            let item = snapshot.item;
            let name = format!("{}/{}", item.kind, item.key);
            let stored = store.events(PROJECT, item.kind, &item.key).await?;
            events.insert(name.clone(), stored.into_iter().map(Event::from).collect());
            current.insert(name, snapshot.status);
        }
        Ok(State {
            events,
            current,
            remote_state_tree: state_tree(remote)?,
            loom_commit_paths: loom_commit_paths(remote)?,
            jann_file: blob(remote, JANN_FILE)?,
        })
    }

    /// What differs between `self` (the reference) and `other`, field by field; empty when equal.
    pub fn diff(&self, other: &State) -> String {
        let mut out = String::new();
        map_diff(&mut out, "events", &self.events, &other.events);
        map_diff(&mut out, "current", &self.current, &other.current);
        map_diff(
            &mut out,
            "remote_state_tree",
            &self.remote_state_tree,
            &other.remote_state_tree,
        );
        if self.loom_commit_paths != other.loom_commit_paths {
            let _ = writeln!(
                out,
                "loom_commit_paths: reference {:?}, restart {:?}",
                self.loom_commit_paths, other.loom_commit_paths
            );
        }
        if self.jann_file != other.jann_file {
            let _ = writeln!(
                out,
                "jann_file: reference {:?}, restart {:?}",
                self.jann_file, other.jann_file
            );
        }
        out
    }
}

/// Writes one line per key of `a` and `b` whose values differ.
fn map_diff<V: Debug + PartialEq>(
    out: &mut String,
    field: &str,
    a: &BTreeMap<String, V>,
    b: &BTreeMap<String, V>,
) {
    let keys: BTreeSet<&String> = a.keys().chain(b.keys()).collect();
    for key in keys {
        let (left, right) = (a.get(key), b.get(key));
        if left != right {
            let _ = writeln!(
                out,
                "{field}[{key}]:\n  reference: {left:#?}\n  restart:   {right:#?}"
            );
        }
    }
}

/// The text of the blob at `path` on the remote's branch; `None` when there is none.
fn blob(remote: &Path, path: &str) -> anyhow::Result<Option<String>> {
    let spec = format!("{BRANCH}:{path}");
    if git::bytes(remote, &["cat-file", "-e", &spec]).is_err() {
        return Ok(None);
    }
    let raw = git::bytes(remote, &["cat-file", "blob", &spec])?;
    Ok(Some(String::from_utf8(raw)?))
}

/// The remote's `_state/` tree: every path with its text.
fn state_tree(remote: &Path) -> anyhow::Result<BTreeMap<String, String>> {
    let listing = git::bytes(
        remote,
        &["ls-tree", "-r", "-z", "--name-only", BRANCH, "--", "_state"],
    )?;
    let mut tree = BTreeMap::new();
    for path in String::from_utf8(listing)?.split('\0') {
        if path.is_empty() {
            continue;
        }
        if let Some(text) = blob(remote, path)? {
            tree.insert(path.to_owned(), text);
        }
    }
    Ok(tree)
}

/// The top directories (or file names) of the paths Loom's commits on the remote touch.
fn loom_commit_paths(remote: &Path) -> anyhow::Result<BTreeSet<String>> {
    let log = git::text(
        remote,
        &["log", "--author=loom", "--name-only", "--format=", BRANCH],
    )?;
    Ok(log
        .lines()
        .filter(|l| !l.is_empty())
        .map(|l| l.split('/').next().unwrap_or(l).to_owned())
        .collect())
}
