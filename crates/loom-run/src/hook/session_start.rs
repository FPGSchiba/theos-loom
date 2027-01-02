//! `SessionStart`: the kit's overlay, the brief's summary and the kit's version, as context.

use std::fs;
use std::path::Path;

use loom_core::kit::{Brief, Role};
use serde::Deserialize;

use super::input::{HookInput, read_brief};
use super::output::context;
use super::{HookEnv, HookOutput};

/// Claude Code caps `additionalContext` at this many characters.
const LIMIT: usize = 10_000;

/// The part of `.claude-plugin/plugin.json` the hook reads.
#[derive(Deserialize)]
struct Manifest {
    version: String,
}

pub(super) fn run(role: Role, env: &HookEnv, input: &Result<HookInput, String>) -> HookOutput {
    let text = build(role, env, input).unwrap_or_else(|e| format!("Loom workflow kit error: {e}"));
    context(&text)
}

fn build(role: Role, env: &HookEnv, input: &Result<HookInput, String>) -> Result<String, String> {
    input.as_ref().map_err(Clone::clone)?;
    let root = env
        .plugin_root
        .as_deref()
        .ok_or("CLAUDE_PLUGIN_ROOT is not set")?;
    let overlay = format!(
        "{}\n\n{}",
        read(&root.join("overlay/common.md"))?.trim_end(),
        read(&root.join(format!("overlay/{role}.md")))?.trim_end()
    );
    let summary = summary(&read_brief(env)?);
    let version = version(root)?;
    Ok(fit(&overlay, &format!("{summary}\n\n{version}")))
}

fn read(path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(|e| format!("cannot read {}: {e}", path.display()))
}

/// The version line from the kit's manifest.
fn version(root: &Path) -> Result<String, String> {
    let path = root.join(".claude-plugin/plugin.json");
    let manifest: Manifest = serde_json::from_str(&read(&path)?)
        .map_err(|e| format!("bad manifest {}: {e}", path.display()))?;
    Ok(format!("Loom workflow kit {}", manifest.version))
}

/// The brief in a few lines: key, paths or output directory, criterion ids.
fn summary(brief: &Brief) -> String {
    let mut lines = vec![format!("Your role: {}", brief.role)];
    if let Some(story) = &brief.story {
        lines.push(format!("Story: {} ({})", story.key, story.title));
        lines.push(format!(
            "Story file: {}/{}",
            brief.plan_root.trim_end_matches('/'),
            story.file
        ));
        let ids: Vec<&str> = story.criteria.iter().map(|c| c.id.as_str()).collect();
        lines.push(format!("Criteria: {}", ids.join(", ")));
    }
    for (label, value) in [
        ("Design", &brief.design_path),
        ("Plan", &brief.plan_path),
        ("Output directory", &brief.output_dir),
        ("Epic", &brief.epic),
    ] {
        if let Some(value) = value {
            lines.push(format!("{label}: {value}"));
        }
    }
    lines.join("\n")
}

/// `overlay` + `rest`, within [`LIMIT`]: a long overlay is cut and a line says so.
fn fit(overlay: &str, rest: &str) -> String {
    let whole = format!("{overlay}\n\n{rest}");
    if whole.chars().count() <= LIMIT {
        return whole;
    }
    let total = overlay.chars().count();
    let notice = |kept: usize| {
        format!(
            "[The kit overlay was cut to {kept} of {total} characters to fit the {LIMIT} character limit.]"
        )
    };
    let fixed = rest.chars().count() + notice(total).chars().count() + 4;
    let kept = LIMIT.saturating_sub(fixed);
    let cut: String = overlay.chars().take(kept).collect();
    let text = format!("{cut}\n{}\n\n{rest}", notice(kept));
    // A summary alone over the limit: keep the start of the whole, never past the limit.
    text.chars().take(LIMIT).collect()
}
