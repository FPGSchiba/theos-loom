//! The TU-04 criteria, proven against the pinned workflow kit (spec §6).
//!
//! The kit is fetched from GitHub (decision 0014), see `support/pinned_kit.rs`. Nothing here reads
//! a local checkout of the kit.

#[path = "support/pinned_kit.rs"]
mod pinned_kit;

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use globset::GlobBuilder;
use loom_core::kit::{DECIDER_TOOL, LOOM_POINTER, REMOVED_SKILLS};
use loom_run::dispatch::{Openings, Template};
use loom_run::provision::{SHARED_SCRIPTS, provision};
use pinned_kit::{full_clone, git, is_plain_semver, pin, pinned_kit};
use serde_json::Value;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn read(kit: &Path, relative: &str) -> Result<String, Box<dyn std::error::Error>> {
    Ok(fs::read_to_string(kit.join(relative))?)
}

fn toml_of(kit: &Path, relative: &str) -> Result<toml::Table, Box<dyn std::error::Error>> {
    Ok(toml::from_str(&read(kit, relative)?)?)
}

/// Every file below `dir` (not `.git`), as paths relative to `root` with `/` separators.
fn files_below(root: &Path, dir: &Path, out: &mut Vec<String>) -> TestResult {
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.file_name().is_some_and(|n| n == ".git") {
            continue;
        }
        if path.is_dir() {
            files_below(root, &path, out)?;
        } else {
            let relative = path.strip_prefix(root)?;
            out.push(relative.to_string_lossy().replace('\\', "/"));
        }
    }
    Ok(())
}

// ---- TU-04.1 ----------------------------------------------------------------------------------

/// The globs of the README's "Changes from upstream" list: lines of the form `- `<glob>`: why`.
fn change_globs(readme: &str) -> Vec<String> {
    readme
        .lines()
        .skip_while(|line| line.trim() != "## Changes from upstream")
        .skip(1)
        .take_while(|line| !line.starts_with("## "))
        .filter_map(|line| line.strip_prefix("- `"))
        .filter_map(|rest| rest.split_once("`:").map(|(glob, _)| glob.to_owned()))
        .collect()
}

// AC: TU-04.1
#[test]
fn fork_is_based_on_a_stable_upstream_tag_and_every_change_is_listed() -> TestResult {
    let clone = full_clone();
    let kit_toml = toml_of(clone, "kit.toml")?;
    let tag = kit_toml
        .get("upstream")
        .and_then(|u| u.get("bmad"))
        .and_then(toml::Value::as_str)
        .ok_or("kit.toml has no [upstream] bmad")?;
    let version = tag
        .strip_prefix('v')
        .ok_or("upstream tag has no `v` prefix")?;
    assert!(
        is_plain_semver(version),
        "upstream tag {tag} is not a stable semver tag"
    );
    // `merge-base --is-ancestor` exits 0 for an ancestor and 1 otherwise.
    git(clone, &["merge-base", "--is-ancestor", tag, "HEAD"])
        .map_err(|e| format!("{tag} is not an ancestor of the kit's commit: {e}"))?;

    let changed: Vec<String> = git(
        clone,
        &[
            "diff",
            "--name-only",
            "--no-renames",
            &format!("{tag}..HEAD"),
        ],
    )?
    .lines()
    .map(str::to_owned)
    .collect();
    assert!(!changed.is_empty(), "a fork with no change from {tag}");
    let globs = change_globs(&read(clone, "README.md")?);
    assert!(!globs.is_empty(), "README has no change list");
    let matchers = globs
        .iter()
        .map(|g| {
            GlobBuilder::new(g)
                .literal_separator(true)
                .build()
                .map(|g| g.compile_matcher())
        })
        .collect::<Result<Vec<_>, _>>()?;
    let unlisted: Vec<&String> = changed
        .iter()
        .filter(|path| !matchers.iter().any(|m| m.is_match(path)))
        .collect();
    assert!(unlisted.is_empty(), "changed but not listed: {unlisted:?}");
    let unused: Vec<&String> = globs
        .iter()
        .zip(&matchers)
        .filter(|(_, m)| !changed.iter().any(|path| m.is_match(path)))
        .map(|(g, _)| g)
        .collect();
    assert!(unused.is_empty(), "listed but nothing changed: {unused:?}");
    Ok(())
}

// ---- TU-04.2 ----------------------------------------------------------------------------------

const PO_ASSETS: &str = "skills/method/bmad-agent-po/assets";

/// The text with Loom's commented lines (`# key: `, `# loom: `, ...) turned into live ones; the
/// header comment of that block stays a comment.
fn uncomment(text: &str, pattern: &[&str]) -> String {
    text.lines()
        .map(|line| match line.strip_prefix("# ") {
            Some(rest) if pattern.iter().any(|p| rest.starts_with(p)) => rest,
            _ => line,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn schema_value(name: &str) -> Result<Value, Box<dyn std::error::Error>> {
    let (_, schema) = loom_plan::schema::schemas()
        .into_iter()
        .find(|(n, _)| *n == name)
        .ok_or("no such schema")?;
    Ok(serde_json::to_value(&schema)?)
}

fn property_names(schema: &Value) -> Result<BTreeSet<String>, Box<dyn std::error::Error>> {
    let properties = schema["properties"]
        .as_object()
        .ok_or("schema has no properties")?;
    Ok(properties.keys().cloned().collect())
}

// AC: TU-04.2
#[test]
fn po_templates_use_only_keys_loom_plan_knows() -> TestResult {
    let kit = pinned_kit().path();
    let leaf = property_names(&schema_value("leaf")?)?;
    let epic = property_names(&schema_value("epic")?)?;
    for template in ["ticket-template.md", "bug-template.md", "spike-template.md"] {
        let text = read(kit, &format!("{PO_ASSETS}/{template}"))?;
        let live = uncomment(&text, &["key: ", "loom: ", "needs: ", "origin: "]);
        let front = loom_plan::schema::front_matter_json(&live)?
            .ok_or_else(|| format!("{template} has no front matter"))?;
        let keys: BTreeSet<String> = front
            .as_object()
            .ok_or("front matter is not a mapping")?
            .keys()
            .cloned()
            .collect();
        // The ticket template serves epics and stories; a key of a container alone is in `epic`.
        let unknown: Vec<&String> = keys
            .iter()
            .filter(|k| !leaf.contains(*k) && !epic.contains(*k))
            .collect();
        assert!(
            unknown.is_empty(),
            "{template}: not in the schema: {unknown:?}"
        );
        for loom_key in ["key", "loom", "needs", "origin"] {
            assert!(keys.contains(loom_key), "{template} lacks `{loom_key}`");
        }
    }
    Ok(())
}

// AC: TU-04.2
#[test]
fn tickets_template_entries_use_only_keys_loom_plan_knows() -> TestResult {
    let kit = pinned_kit().path();
    let text = read(kit, &format!("{PO_ASSETS}/tickets-template.toml"))?;
    let table: toml::Table = toml::from_str(&uncomment(&text, &["loom = "]))?;
    let schema = schema_value("tickets-toml")?;
    let mut checked = 0;
    for (kind, row) in [
        ("entry", "EntryRow"),
        ("epic", "EpicRow"),
        ("initiative", "InitiativeRow"),
    ] {
        let known = property_names(&schema["$defs"][row])?;
        for item in table
            .get(kind)
            .and_then(toml::Value::as_array)
            .into_iter()
            .flatten()
        {
            for key in item.as_table().ok_or("row is not a table")?.keys() {
                assert!(
                    known.contains(key),
                    "[[{kind}]] key `{key}` is not in the schema"
                );
                checked += 1;
            }
        }
    }
    assert!(checked > 0, "the template has no entries");
    let entries = table
        .get("entry")
        .and_then(toml::Value::as_array)
        .ok_or("no entries")?;
    assert!(
        entries.iter().any(|e| e.get("loom").is_some()),
        "no [[entry]] shows the `loom` key"
    );
    Ok(())
}

/// Runs the kit's `tickets.py`. The arguments in the test below come from `tickets.py add --help`
/// and `pull --help` of the pinned kit: `add <dir>` reads one JSON entry on stdin, and
/// `pull <dir> <id>` writes the leaf file; `--project-root` is the planning repo.
fn tickets(
    root: &Path,
    args: &[&str],
    stdin: Option<&str>,
) -> Result<Value, Box<dyn std::error::Error>> {
    use std::io::Write;
    use std::process::Stdio;
    let script = root.join("_bmad/method/scripts/tickets.py");
    let mut child = Command::new("uv")
        .arg("run")
        .arg(script)
        .arg("--project-root")
        .arg(root)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("uv is required (gate/tools.toml): {e}"))?;
    let mut pipe = child.stdin.take().ok_or("no stdin")?;
    if let Some(input) = stdin {
        pipe.write_all(input.as_bytes())?;
    }
    drop(pipe);
    let out = child.wait_with_output()?;
    assert!(
        out.status.success(),
        "tickets.py {args:?}: {}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(serde_json::from_slice(&out.stdout)?)
}

fn copy_tree(from: &Path, to: &Path) -> TestResult {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

/// Two numbered Given/When/Then criteria, as the slicer's refine step would write them.
const CRITERIA: &str = "1. **Item is added** (R1)\n   **Given** an empty cart\n   **When** the \
    shopper adds one product\n   **Then** the cart shows that product once\n\
    2. **Total follows** (R1)\n   **Given** a cart with one product\n   **When** the shopper \
    adds another\n   **Then** the total is the sum of both prices\n";

/// Puts [`CRITERIA`] at the end of the `## Requirements` section of a pulled story.
fn add_criteria(text: &str) -> Result<String, Box<dyn std::error::Error>> {
    let (head, tail) = text
        .split_once("\n## References")
        .ok_or("no References heading")?;
    Ok(format!("{head}\n{CRITERIA}\n## References{tail}"))
}

// AC: TU-04.2
#[test]
fn kit_scripts_write_stories_that_pass_the_plan_check() -> TestResult {
    let sandbox =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../loom-plan/tests/fixtures/kit-sandbox");
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    copy_tree(&sandbox, root)?;
    provision(root, pinned_kit().path())?;

    let epic = root.join("components/app/initiative-shop/tickets/epic-cart");
    let epic_arg = epic.to_str().ok_or("epic path is not UTF-8")?;
    for title in ["Shoppers add an item", "Shoppers remove an item"] {
        let entry = serde_json::json!({
            "type": "story", "title": title, "description": "A shopper changes the cart.",
            "verify": "The cart shows the change.", "covers": ["R1"], "risk": "low",
            "refine": true,
        });
        tickets(root, &["add", epic_arg], Some(&entry.to_string()))?;
    }
    for id in ["1", "2"] {
        tickets(root, &["pull", epic_arg, id], None)?;
    }

    let mut stories: Vec<PathBuf> = Vec::new();
    for entry in fs::read_dir(epic.join("tickets"))? {
        let path = entry?.path();
        if path.extension().is_some_and(|x| x == "md") {
            stories.push(path);
        }
    }
    assert_eq!(stories.len(), 2);
    for story in &stories {
        fs::write(story, add_criteria(&fs::read_to_string(story)?)?)?;
    }

    let assigned = loom_plan::keys::assign(root, None)?;
    assert_eq!(assigned.len(), 2, "both stories get a key");
    for story in &stories {
        let text = fs::read_to_string(story)?;
        assert!(
            text.contains("origin: sliced"),
            "{}: no origin",
            story.display()
        );
    }
    let repo = loom_plan::read(root)?;
    let errors: Vec<_> = loom_plan::check(&repo)
        .into_iter()
        .filter(|f| f.severity == loom_plan::Severity::Error)
        .collect();
    assert!(errors.is_empty(), "plan check errors: {errors:#?}");
    Ok(())
}

// AC: TU-04.2
#[test]
fn provisioned_shared_scripts_equal_setup_pys_list() -> TestResult {
    let setup = read(
        pinned_kit().path(),
        "skills/core-tools/bmad/scripts/setup.py",
    )?;
    // A fixed Python literal (`SHARED_SCRIPTS = frozenset({...})`): no Python parser is at hand in
    // Rust, and the names are the quoted strings of that one assignment.
    let (_, after) = setup
        .split_once("SHARED_SCRIPTS = frozenset(")
        .ok_or("no SHARED_SCRIPTS")?;
    let (literal, _) = after
        .split_once('}')
        .ok_or("SHARED_SCRIPTS is not closed")?;
    let found: BTreeSet<&str> = literal.split('"').skip(1).step_by(2).collect();
    let ours: BTreeSet<&str> = SHARED_SCRIPTS.iter().copied().collect();
    assert_eq!(ours, found);
    Ok(())
}

// ---- TU-04.3 ----------------------------------------------------------------------------------

fn strings(value: Option<&toml::Value>) -> Vec<String> {
    value
        .and_then(toml::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect()
}

/// Every `update_source` and `source` string anywhere in a TOML document.
fn update_sources(value: &toml::Value, out: &mut Vec<String>) {
    match value {
        toml::Value::Table(t) => {
            for (key, v) in t {
                match (key.as_str(), v.as_str()) {
                    ("update_source" | "source", Some(s)) => out.push(s.to_owned()),
                    _ => update_sources(v, out),
                }
            }
        }
        toml::Value::Array(items) => items.iter().for_each(|v| update_sources(v, out)),
        _ => {}
    }
}

// AC: TU-04.3
#[test]
fn removed_skills_are_gone_from_the_kit() -> TestResult {
    let kit = pinned_kit().path();
    for name in REMOVED_SKILLS {
        assert!(
            !kit.join("skills/method").join(name).exists(),
            "{name} is still a folder"
        );
    }
    let manifest: Value = serde_json::from_str(&read(kit, ".claude-plugin/plugin.json")?)?;
    let skill_paths = manifest["skills"]
        .as_array()
        .ok_or("manifest has no skills")?;
    assert!(!skill_paths.is_empty(), "the manifest lists no skills");
    for path in skill_paths {
        let path = path.as_str().ok_or("skills path is not a string")?;
        for name in REMOVED_SKILLS {
            assert!(!path.contains(name), "manifest path {path} reaches {name}");
            assert!(
                !kit.join(path).join(name).exists(),
                "manifest path {path} reaches {name}"
            );
        }
    }
    let retired = toml_of(kit, "skills/method/bmod-method/retired.toml")?;
    let removed = strings(retired.get("removed"));
    for name in REMOVED_SKILLS {
        assert!(
            removed.iter().any(|r| r == name),
            "retired.toml does not remove {name}"
        );
    }
    let roster = read(kit, "skills/method/bmod-method/roster.toml")?;
    assert!(
        !roster.contains("bmad-agent-dev"),
        "the roster still names bmad-agent-dev"
    );
    let bmod = toml_of(kit, "skills/method/bmod-method/bmod.toml")?;
    let skills = strings(bmod["bmod"].get("skills"));
    for name in REMOVED_SKILLS {
        assert!(!skills.iter().any(|s| s == name), "bmod.toml lists {name}");
    }
    let modules = toml_of(kit, "skills/core-tools/bmad/assets/modules.toml")?;
    for (file, table) in [("bmod.toml", bmod), ("modules.toml", modules)] {
        let mut sources = Vec::new();
        update_sources(&toml::Value::Table(table), &mut sources);
        for source in sources {
            assert!(
                !source.contains("bmad-code-org"),
                "{file}: update source {source}"
            );
        }
    }
    Ok(())
}

// AC: TU-04.3
#[test]
fn bmad_agent_routes_building_to_loom_and_no_removed_skill_is_named() -> TestResult {
    let kit = pinned_kit().path();
    let help = "skills/method/bmod-method/help";
    assert!(read(kit, &format!("{help}/routing.toml"))?.contains(LOOM_POINTER));
    assert!(read(kit, &format!("{help}/implementation-skills.md"))?.contains(LOOM_POINTER));

    // `overlay/common.md` names them on purpose: it tells a worker which skills are denied.
    let allowed = [
        "overlay/common.md",
        "skills/method/bmod-method/retired.toml",
        "README.md",
        "CHANGELOG.md",
    ];
    let mut files = Vec::new();
    files_below(kit, kit, &mut files)?;
    for file in files.iter().filter(|f| !allowed.contains(&f.as_str())) {
        // Binary files (images) are not text; a name inside one is not a mention.
        let Ok(text) = fs::read_to_string(kit.join(file)) else {
            continue;
        };
        for name in REMOVED_SKILLS {
            assert!(
                !text.contains(name),
                "{file} names the removed skill {name}"
            );
        }
    }
    Ok(())
}

// ---- TU-04.4 ----------------------------------------------------------------------------------

/// Runs the shim for `event` with a cleared environment: what bash needs, a `PATH` without
/// `loom`, and `LOOM_ROLE` only when given.
fn shim(
    event: &str,
    role: Option<&str>,
) -> Result<std::process::Output, Box<dyn std::error::Error>> {
    let script = pinned_kit().path().join("hooks/run-hook.cmd");
    let path: Vec<PathBuf> = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .filter(|dir| !dir.join("loom").exists() && !dir.join("loom.exe").exists())
        .collect();
    let mut command = Command::new("bash");
    command
        .env_clear()
        .env("PATH", std::env::join_paths(path)?)
        .arg(script.to_string_lossy().replace('\\', "/"))
        .arg(event);
    if let Some(system_root) = std::env::var_os("SYSTEMROOT") {
        command.env("SYSTEMROOT", system_root);
    }
    if let Some(role) = role {
        command.env("LOOM_ROLE", role);
    }
    Ok(command.output()?)
}

// AC: TU-04.4
#[test]
#[cfg_attr(not(unix), ignore = "needs bash; runs in CI on Linux")]
fn shims_are_silent_without_a_role() -> TestResult {
    for event in ["session-start", "pre-tool-use", "stop"] {
        let out = shim(event, None)?;
        assert!(out.status.success(), "{event}: {:?}", out.status);
        assert!(
            out.stdout.is_empty(),
            "{event}: {}",
            String::from_utf8_lossy(&out.stdout)
        );
        assert!(
            out.stderr.is_empty(),
            "{event}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    Ok(())
}

// AC: TU-04.4
#[test]
#[cfg_attr(not(unix), ignore = "needs bash; runs in CI on Linux")]
fn shims_deny_block_or_say_so_when_loom_is_missing() -> TestResult {
    let deny: Value = serde_json::from_slice(&shim("pre-tool-use", Some("refiner"))?.stdout)?;
    assert_eq!(deny["hookSpecificOutput"]["permissionDecision"], "deny");
    let block: Value = serde_json::from_slice(&shim("stop", Some("refiner"))?.stdout)?;
    assert_eq!(block["decision"], "block");
    let start = shim("session-start", Some("refiner"))?;
    assert!(start.status.success());
    assert!(String::from_utf8_lossy(&start.stdout).contains("loom is missing"));
    Ok(())
}

// AC: TU-04.4
#[test]
fn hook_matchers_and_overlay_files_meet_the_overlay_contract() -> TestResult {
    let kit = pinned_kit().path();
    let hooks: Value = serde_json::from_str(&read(kit, "hooks/hooks.json")?)?;
    let entries = hooks["hooks"]["PreToolUse"]
        .as_array()
        .ok_or("no PreToolUse entries")?;
    let matcher = entries
        .iter()
        .filter_map(|e| e["matcher"].as_str())
        .collect::<Vec<_>>()
        .join("|");
    let covered: Vec<&str> = matcher.split('|').collect();
    for tool in [
        "AskUserQuestion",
        "EnterPlanMode",
        "ExitPlanMode",
        "Skill",
        "Agent",
    ] {
        assert!(
            covered.contains(&tool),
            "the matcher {matcher} misses {tool}"
        );
    }
    let mut overlays = Vec::new();
    for entry in fs::read_dir(kit.join("overlay"))? {
        let path = entry?.path();
        if path.extension().is_some_and(|x| x == "md") {
            let chars = fs::read_to_string(&path)?.chars().count();
            assert!(chars < 8_000, "{} has {chars} characters", path.display());
            overlays.push(path);
        }
    }
    assert!(overlays.len() >= 4, "overlay files: {overlays:?}");
    let common = read(kit, "overlay/common.md")?;
    for phrase in [DECIDER_TOOL, "kind: question", "kind: approval"] {
        assert!(common.contains(phrase), "common.md lacks {phrase}");
    }
    Ok(())
}

// ---- TU-04.5 ----------------------------------------------------------------------------------

// AC: TU-04.5
#[test]
fn manifest_version_is_semver_and_matches_a_kit_tag_when_pinned_to_one() -> TestResult {
    let kit = pinned_kit();
    let manifest: Value = serde_json::from_str(&read(kit.path(), ".claude-plugin/plugin.json")?)?;
    let version = manifest["version"].as_str().ok_or("no version")?;
    assert!(is_plain_semver(version), "{version} is not semver");
    assert_eq!(kit.manifest_version(), version);
    // Live once the pin is a release tag (`kit-v1.0.0`); `Kit::prepare` already refuses a mismatch.
    if let Some(tag_version) = pin().version.strip_prefix("kit-v") {
        assert_eq!(tag_version, version);
    }
    Ok(())
}

// ---- TU-04.6 ----------------------------------------------------------------------------------

// AC: TU-04.6
#[test]
fn openings_match_the_pinned_kit() -> TestResult {
    let openings = Openings::from_kit(pinned_kit().path())?;
    for (template, phrase) in [
        (Template::TaskImplementer, "you are implementing task"),
        (
            Template::TaskReviewer,
            "you are reviewing one task's implementation",
        ),
        (
            Template::ReReview,
            "you are re-reviewing one task's fix round",
        ),
        (
            Template::FinalReviewer,
            "you are a senior code reviewer with expertise in software architecture",
        ),
    ] {
        assert_eq!(openings.of(template), Some(phrase), "{template:?}");
    }
    Ok(())
}

// AC: TU-04.6
#[test]
fn implementer_overlay_skips_the_final_review_and_finishes_with_a_pr() -> TestResult {
    let text = read(pinned_kit().path(), "overlay/implementer.md")?;
    for sentence in [
        "Skip the final whole-branch review of subagent-driven-development: Loom's review service runs it.",
        "Finish with finishing-a-development-branch's option to push and create a pull request; do not enable auto-merge.",
    ] {
        assert!(text.contains(sentence), "implementer.md lacks: {sentence}");
    }
    Ok(())
}
