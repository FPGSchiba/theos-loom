use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use loom_core::kit::Role;

use super::*;

const ALL: [Template; 5] = [
    Template::TaskImplementer,
    Template::TaskReviewer,
    Template::ReReview,
    Template::FinalReviewer,
    Template::BuilderCheck,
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
        Template::BuilderCheck => skills.join("brainstorming/builder-check-prompt.md"),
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
            in_prompt = !text.contains("prompt: |");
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

fn openings() -> Openings {
    Openings::from_kit(&kit()).unwrap()
}

// AC: TU-04.6
#[test]
fn the_four_phrases_are_derived_from_the_templates() {
    let openings = openings();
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
        (Template::BuilderCheck, "you are a talented"),
    ] {
        assert_eq!(openings.of(template), Some(phrase), "{template:?}");
    }
    assert_eq!(openings.of(Template::Other), None);
}

/// A template text whose prompt block starts with `first`.
fn template_text(first: &str) -> String {
    format!(
        "```
Subagent:
  prompt: |

    {first}
    more text
```
"
    )
}

// AC: TU-04.6
#[test]
fn the_phrase_is_cut_at_punctuation_a_placeholder_or_a_single_capital() {
    for (first, phrase) in [
        ("You are doing a thing: and more", "You are doing a thing"),
        ("You are doing a thing. And more", "You are doing a thing"),
        ("You are doing a thing, and more", "You are doing a thing"),
        ("You are doing a thing; and more", "You are doing a thing"),
        ("You are doing [the thing] now", "You are doing"),
        ("You are doing Task N: x", "You are doing Task"),
        ("You are doing Task N now", "You are doing Task"),
        ("You are doing IT work", "You are doing IT work"),
    ] {
        assert_eq!(
            openings::opening_phrase(&template_text(first), false).as_deref(),
            Some(phrase),
            "{first}"
        );
    }
}

// AC: TU-04.6
#[test]
fn a_phrase_of_fewer_than_three_words_is_refused() {
    let dir = kit_with(&template_text("You are: here"));
    let err = Openings::from_kit(dir.path()).unwrap_err();
    assert!(matches!(err, DispatchError::TooShort { .. }), "{err}");
}

// AC: TU-04.6
#[test]
fn equal_or_containing_phrases_are_refused() {
    let dir = kit_with(&template_text("You are doing a thing."));
    let err = Openings::from_kit(dir.path()).unwrap_err();
    assert!(matches!(err, DispatchError::Overlap { .. }), "{err}");

    let dir = kit_with(&template_text("You are doing a thing."));
    let path = dir.path().join(
        template_file(Template::FinalReviewer)
            .strip_prefix(kit())
            .unwrap(),
    );
    fs::write(path, template_text("You are doing a thing and more.")).unwrap();
    let err = Openings::from_kit(dir.path()).unwrap_err();
    assert!(matches!(err, DispatchError::Overlap { .. }), "{err}");
}

// AC: TU-04.6
#[test]
fn each_filled_template_classifies_to_itself() {
    let openings = openings();
    for template in ALL {
        assert_eq!(classify(&filled(template), &openings), template);
    }
}

#[test]
fn a_builder_check_prompt_is_told_from_the_other_four() {
    let openings = openings();
    let prompt = "You are a talented software engineer. You've been handed a design document and asked to plan the build.

Read /plan/docs/design.md.";
    assert_eq!(classify(prompt, &openings), Template::BuilderCheck);
    assert_eq!(
        serde_json::to_value(Template::BuilderCheck).unwrap(),
        "builder-check"
    );
}

// AC: TU-04.6
#[test]
fn real_condensed_prompts_are_matched() {
    let openings = openings();
    let implementer = "You are implementing Task 1: `cart.sh add ITEM`

        ## Task
Read the brief at /tmp/brief.md and implement it.
";
    let reviewer = "You are reviewing one task's implementation: first spec compliance, then code         quality. Task-scoped gate, not a merge review.

Brief: /tmp/brief.md
Diff: /tmp/d.diff
";
    assert_eq!(classify(implementer, &openings), Template::TaskImplementer);
    assert_eq!(classify(reviewer, &openings), Template::TaskReviewer);
}

// AC: TU-04.6
#[test]
fn a_line_break_inside_the_phrase_and_other_case_still_match() {
    let openings = openings();
    assert_eq!(
        classify(
            "YOU ARE reviewing one
   task's
implementation: go",
            &openings
        ),
        Template::TaskReviewer
    );
    assert_eq!(
        classify("you are RE-REVIEWING one task's fix round.", &openings),
        Template::ReReview
    );
    // CRLF line ends and extra indentation, as a prompt written on Windows or indented in YAML.
    assert_eq!(
        classify(
            "  You are\r\n      implementing Task 2: count\r\n",
            &openings
        ),
        Template::TaskImplementer
    );
}

// AC: TU-04.6
#[test]
fn the_final_reviewer_wins_when_a_prompt_holds_two_templates() {
    let prompt = format!(
        "{}
{}",
        filled(Template::TaskReviewer),
        filled(Template::FinalReviewer)
    );
    assert_eq!(classify(&prompt, &openings()), Template::FinalReviewer);
}

// AC: TU-04.6
#[test]
fn an_unrelated_prompt_is_other() {
    let openings = openings();
    assert_eq!(classify("", &openings), Template::Other);
    assert_eq!(
        classify("Review the whole branch and report problems.", &openings),
        Template::Other
    );
}

#[test]
fn a_missing_template_is_an_error() {
    let kit_dir = tempfile::tempdir().unwrap();
    let err = Openings::from_kit(kit_dir.path()).unwrap_err();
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
fn a_template_without_a_prompt_block_is_an_error() {
    let dir = kit_with("No fence in here.\n");
    let err = Openings::from_kit(dir.path()).unwrap_err();
    assert!(matches!(err, DispatchError::NoPrompt(_)), "{err}");
}

// AC: TU-04.6
#[test]
fn only_the_builder_check_may_have_a_block_without_a_prompt_line() {
    // Every other template sends the text under its `prompt: |` line; without one it is an error.
    let bare = "```\nYou are doing a bare thing\n```\n";
    let dir = kit_with(bare);
    let err = Openings::from_kit(dir.path()).unwrap_err();
    assert!(
        matches!(&err, DispatchError::NoPrompt(path) if path.ends_with("implementer-prompt.md")),
        "{err}"
    );
    assert_eq!(
        openings::opening_phrase(bare, true).as_deref(),
        Some("You are doing a bare thing")
    );
    assert_eq!(openings::opening_phrase(bare, false), None);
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
