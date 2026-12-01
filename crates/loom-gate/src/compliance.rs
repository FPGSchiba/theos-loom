//! Compliance stories: the leaf files Loom pushes to the planning repo when the audit finds
//! drift (spec P06 §5.9, decision 0035).
//!
//! The text is rendered here, in the PO's story format, so `loom plan check` accepts it; the
//! state sync of `loom` writes it (spec §5.11).

use std::collections::BTreeMap;
use std::fmt::Write as _;

use loom_core::component::StoryKind;
use loom_plan::repo::{Initiative, PlanningRepo, Story};

use crate::report::{Report, RuleId, RuleResult, Verdict};

/// The rule only Jann can fix: GitHub's settings (R-m).
const SETTINGS_RULE: RuleId = RuleId::R3;

/// The word of a story kind in a story's file name.
fn kind_name(kind: StoryKind) -> &'static str {
    match kind {
        StoryKind::Files => "files",
        StoryKind::Settings => "settings",
    }
}

fn stories_keys(list: &[Story], keys: &mut Vec<String>) {
    keys.extend(list.iter().filter_map(Story::key).map(ToString::to_string));
}

fn initiative_keys(initiative: &Initiative, keys: &mut Vec<String>) {
    stories_keys(&initiative.stories, keys);
    for epic in &initiative.epics {
        keys.extend(epic.key().map(ToString::to_string));
        stories_keys(&epic.stories, keys);
    }
    for child in &initiative.children {
        initiative_keys(child, keys);
    }
}

/// Every key of stories and epics of the components of `repo` accepted by `wanted`.
fn keys_of(repo: &PlanningRepo, wanted: impl Fn(&str) -> bool) -> Vec<String> {
    let mut keys = Vec::new();
    for component in repo.components.iter().filter(|c| wanted(&c.id)) {
        stories_keys(&component.backlog, &mut keys);
        if let Some(initiative) = &component.initiative {
            initiative_keys(initiative, &mut keys);
        }
    }
    keys
}

/// `("CE", 12)` for `"CE-12"`.
fn split_key(key: &str) -> Option<(String, u64)> {
    let (prefix, number) = key.split_once('-')?;
    Some((prefix.to_owned(), number.parse().ok()?))
}

/// The component id as a key prefix: capitals and digits only, starting with a letter.
fn id_prefix(component: &str) -> String {
    let mut prefix: String = component
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_uppercase())
        .collect();
    if !prefix.starts_with(|c: char| c.is_ascii_uppercase()) {
        prefix.insert(0, 'C');
    }
    prefix
}

/// The key of a new compliance story of `component` (R-n): the prefix most used by the
/// component's own keys, else the component id in capitals, and the smallest number above every
/// key with that prefix in the project.
#[must_use]
pub fn story_key(repo: &PlanningRepo, component: &str) -> String {
    story_key_after(repo, component, &[])
}

/// As [`story_key`], with the number also above every key of `taken` with that prefix: keys Loom
/// recorded that the planning repo does not show yet (not pushed, or pushed after `repo` was
/// read), and keys given out earlier in the same audit (decision 0024: keys are unique per
/// project).
#[must_use]
pub fn story_key_after(repo: &PlanningRepo, component: &str, taken: &[String]) -> String {
    let mut used: BTreeMap<String, usize> = BTreeMap::new();
    for (prefix, _) in keys_of(repo, |id| id == component)
        .iter()
        .filter_map(|k| split_key(k))
    {
        *used.entry(prefix).or_default() += 1;
    }
    // Most used; a tie goes to the smaller prefix.
    let prefix = used
        .iter()
        .max_by(|a, b| a.1.cmp(b.1).then_with(|| b.0.cmp(a.0)))
        .map_or_else(|| id_prefix(component), |(prefix, _)| prefix.clone());
    let highest = keys_of(repo, |_| true)
        .iter()
        .chain(taken)
        .filter_map(|k| split_key(k))
        .filter(|(p, _)| *p == prefix)
        .map(|(_, n)| n)
        .max()
        .unwrap_or(0);
    format!("{prefix}-{}", highest + 1)
}

/// The kind of story that repairs a failing `rule`: settings for R3, which only Jann can change
/// in GitHub, files for every other rule (R-m).
#[must_use]
pub fn kind_of(rule: RuleId) -> StoryKind {
    if rule == SETTINGS_RULE {
        StoryKind::Settings
    } else {
        StoryKind::Files
    }
}

/// The failing results a story of `kind` covers (R-m).
fn covered(kind: StoryKind, report: &Report) -> Vec<&RuleResult> {
    report
        .results
        .iter()
        .filter(|r| r.verdict == Verdict::Fail)
        .filter(|r| kind_of(r.rule) == kind)
        .collect()
}

/// One line of text: line breaks and runs of blanks collapsed.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The text of the story file (spec §5.9): front matter, what the audit found, and one criterion
/// per failing rule of `kind`.
#[must_use]
pub fn render_story(kind: StoryKind, key: &str, report: &Report, component: &str) -> String {
    let failing = covered(kind, report);
    let names: Vec<&str> = failing.iter().map(|r| r.rule.name()).collect();
    let title = format!("Restore the repo contract: {}", names.join(", "));
    let mut out = format!("---\ntype: story\ntitle: \"{title}\"\nkey: {key}\norigin: compliance\n");
    if kind == StoryKind::Files {
        out.push_str("loom: ready\n");
    }
    let _ = write!(out, "---\n\n# {title}\n\n");
    if kind == StoryKind::Settings {
        let _ = write!(
            out,
            "Only Jann can change these: they are GitHub settings of the repo of component \
             `{component}` (Settings, then Branches or Rules). Change them there, then run \
             `loom audit`.\n\n"
        );
    }
    out.push_str("## What the audit found\n\n");
    for result in &failing {
        let _ = writeln!(out, "- {} {}", result.rule, result.rule.name());
        for reason in &result.reasons {
            let _ = writeln!(out, "  - {}", one_line(reason));
        }
    }
    out.push_str("\n## Requirements\n\n");
    for (n, result) in failing.iter().enumerate() {
        let name = result.rule.name();
        let _ = write!(
            out,
            "{}. **{} {name}**\n   **Given** the default branch of `{component}`\n   \
             **When** `loom audit` runs\n   **Then** `loom audit` passes {name}\n",
            n + 1,
            result.rule,
        );
    }
    out
}

/// Where story number `n` of `kind` lives in the planning repo.
#[must_use]
pub fn story_path(component: &str, kind: StoryKind, n: u32) -> String {
    format!(
        "components/{component}/backlog/story-compliance-{}-{n}.md",
        kind_name(kind)
    )
}

/// Whether `path` has the shape [`story_path`] makes, for a component that is one folder name.
#[must_use]
pub fn is_story_path(path: &str) -> bool {
    let parts: Vec<&str> = path.split('/').collect();
    let [root, component, backlog, file] = parts.as_slice() else {
        return false;
    };
    let numbered = file
        .strip_prefix("story-compliance-")
        .and_then(|f| f.strip_suffix(".md"))
        .is_some_and(|name| {
            [StoryKind::Files, StoryKind::Settings].iter().any(|kind| {
                name.strip_prefix(kind_name(*kind))
                    .and_then(|rest| rest.strip_prefix('-'))
                    .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
            })
        });
    *root == "components"
        && *backlog == "backlog"
        && !component.is_empty()
        && !matches!(*component, "." | "..")
        && numbered
}

/// `text` with `status: dropped` set in its front matter (an existing `status` is replaced).
#[must_use]
pub fn drop_story(text: &str) -> String {
    let mut lines: Vec<&str> = text.split_inclusive('\n').collect();
    if lines.first().map(|l| l.trim_end()) != Some("---") {
        return text.to_owned();
    }
    let Some(close) = lines
        .iter()
        .skip(1)
        .position(|l| l.trim_end() == "---")
        .map(|i| i + 1)
    else {
        return text.to_owned();
    };
    let existing = lines[1..close]
        .iter()
        .position(|l| l.starts_with("status:"))
        .map(|i| i + 1);
    match existing {
        Some(i) => lines[i] = "status: dropped\n",
        None => lines.insert(close, "status: dropped\n"),
    }
    lines.concat()
}
