use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use loom_core::kit::Role;

use super::*;

const ALL: [Template; 4] = [
    Template::TaskImplementer,
    Template::TaskReviewer,
    Template::ReReview,
    Template::FinalReviewer,
];

fn kit() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/kit-min")
}

fn template_file(template: Template) -> PathBuf {
    let skills = kit().join("vendor/superpowers/skills");
    match template {
        Template::TaskImplementer => {
            skills.join("subagent-driven-development/implementer-prompt.md")
        }
        Template::TaskReviewer => {
            skills.join("subagent-driven-development/task-reviewer-prompt.md")
        }
        Template::ReReview => skills.join("subagent-driven-development/re-review-prompt.md"),
        Template::FinalReviewer => skills.join("requesting-code-review/code-reviewer.md"),
        Template::Other => unreachable!("no file"),
    }
}

/// What a controller sends: the template's prompt block with every `[PLACEHOLDER]` filled.
fn filled(template: Template) -> String {
    let text = fs::read_to_string(template_file(template)).unwrap();
    let mut out = String::new();
    let mut in_block = false;
    let mut in_prompt = false;
    for line in text.lines() {
        if line == "```" {
            if in_block {
                break;
            }
            in_block = true;
        } else if in_block && !in_prompt {
            in_prompt = line.trim() == "prompt: |";
        } else if in_prompt {
            let mut rest = line;
            while let Some(open) = rest.find('[') {
                let Some(close) = rest[open..].find(']') else {
                    break;
                };
                out.push_str(&rest[..open]);
                out.push_str("filled in");
                rest = &rest[open + close + 1..];
            }
            out.push_str(rest);
            out.push('\n');
        }
    }
    out
}

fn markers() -> Markers {
    Markers::from_kit(&kit()).unwrap()
}

#[test]
fn each_filled_template_classifies_to_itself() {
    let markers = markers();
    for template in ALL {
        assert_eq!(classify(&filled(template), &markers), template);
    }
}

#[test]
fn the_markers_are_distinct_and_fixed_lines() {
    let markers = markers();
    for template in ALL {
        let own = markers.of(template);
        assert_eq!(own.len(), 2, "{template:?}");
        assert!(
            own.iter()
                .all(|m| !m.starts_with("description:") && !m.starts_with('-'))
        );
        for marker in own {
            assert!(!marker.contains('['), "{marker}");
            for other in ALL.into_iter().filter(|o| *o != template) {
                assert!(!markers.of(other).contains(marker), "{marker}");
            }
        }
    }
    assert_eq!(markers.of(Template::Other), &[] as &[String]);
}

#[test]
fn crlf_and_extra_indentation_do_not_matter() {
    let markers = markers();
    for template in ALL {
        let prompt = filled(template)
            .lines()
            .map(|line| format!("      {line}"))
            .collect::<Vec<_>>()
            .join("\r\n");
        assert_eq!(classify(&prompt, &markers), template);
    }
}

#[test]
fn the_final_reviewer_wins_when_a_prompt_holds_two_templates() {
    let prompt = format!(
        "{}\n{}",
        filled(Template::TaskReviewer),
        filled(Template::FinalReviewer)
    );
    assert_eq!(classify(&prompt, &markers()), Template::FinalReviewer);
}

#[test]
fn an_unrelated_prompt_is_other() {
    let markers = markers();
    assert_eq!(classify("", &markers), Template::Other);
    assert_eq!(
        classify("Review the whole branch and report problems.", &markers),
        Template::Other
    );
}

#[test]
fn a_missing_template_is_an_error() {
    let kit_dir = tempfile::tempdir().unwrap();
    let err = Markers::from_kit(kit_dir.path()).unwrap_err();
    assert!(matches!(err, DispatchError::Read { .. }), "{err}");
}

/// A kit dir where every template file is `body`.
fn kit_with(body: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for template in ALL {
        let relative = template_file(template);
        let relative = relative.strip_prefix(kit()).unwrap();
        let path = dir.path().join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, body).unwrap();
    }
    dir
}

#[test]
fn identical_templates_have_no_distinct_marker() {
    let dir =
        kit_with("```\n  prompt: |\n    This line is long enough to be a marker line.\n```\n");
    let err = Markers::from_kit(dir.path()).unwrap_err();
    assert!(matches!(err, DispatchError::NoMarker(_)), "{err}");
}

#[test]
fn a_template_without_a_prompt_block_is_an_error() {
    let dir = kit_with("No fence in here.\n");
    let err = Markers::from_kit(dir.path()).unwrap_err();
    assert!(matches!(err, DispatchError::NoPrompt(_)), "{err}");
}

fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

/// A repository with one commit.
fn repo() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "-q"]);
    git(
        dir.path(),
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.com",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "init",
        ],
    );
    dir
}

#[test]
fn append_then_read_round_trips_two_entries() {
    let work = repo();
    let first = Entry::now(Role::Implementer, Template::TaskReviewer, true).unwrap();
    let second = Entry::now(Role::Implementer, Template::FinalReviewer, false).unwrap();
    append(work.path(), &first).unwrap();
    append(work.path(), &second).unwrap();
    assert_eq!(read(work.path()).unwrap(), vec![first, second]);
}

#[test]
fn the_log_is_json_lines_with_kebab_case_names_and_an_rfc3339_time() {
    let work = repo();
    append(
        work.path(),
        &Entry::now(Role::Implementer, Template::FinalReviewer, false).unwrap(),
    )
    .unwrap();
    let text = fs::read_to_string(work.path().join(".git/loom/dispatches.jsonl")).unwrap();
    let value: serde_json::Value = serde_json::from_str(text.trim_end()).unwrap();
    assert_eq!(value["role"], "implementer");
    assert_eq!(value["template"], "final-reviewer");
    assert_eq!(value["allowed"], false);
    let at = value["at"].as_str().unwrap();
    time::OffsetDateTime::parse(at, &time::format_description::well_known::Rfc3339).unwrap();
    for (template, name) in [
        (Template::TaskImplementer, "task-implementer"),
        (Template::TaskReviewer, "task-reviewer"),
        (Template::ReReview, "re-review"),
        (Template::Other, "other"),
    ] {
        assert_eq!(serde_json::to_value(template).unwrap(), name);
    }
}

#[test]
fn reading_a_missing_log_is_empty() {
    let work = repo();
    assert_eq!(read(work.path()).unwrap(), Vec::new());
}

#[test]
fn the_log_goes_to_the_real_git_dir_of_a_linked_worktree() {
    let main = repo();
    let linked = tempfile::tempdir().unwrap();
    let path = linked.path().join("wt");
    git(
        main.path(),
        &["worktree", "add", "-q", "--detach", path.to_str().unwrap()],
    );
    assert!(path.join(".git").is_file());
    let entry = Entry::now(Role::Implementer, Template::Other, true).unwrap();
    append(&path, &entry).unwrap();
    assert_eq!(read(&path).unwrap(), vec![entry]);
}
