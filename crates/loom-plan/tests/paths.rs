//! Behaviour tests of design and plan path patterns and the `bad-path-pattern` rule.

use std::path::{Path, PathBuf};

use loom_plan::paths::{DEFAULT_PLAN_PATH, DEFAULT_SPEC_PATH, PathPatternError, expand, slug_of};
use loom_plan::{Rule, Severity, check, read};

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

// AC: TU-04.6
#[test]
fn default_pattern_expands_to_the_story_name() -> TestResult {
    assert_eq!(
        expand(DEFAULT_SPEC_PATH, "ED-12", "add-item")?,
        "docs/specs/stories/ED-12-add-item.md"
    );
    assert_eq!(
        expand(DEFAULT_PLAN_PATH, "ED-12", "add-item")?,
        "docs/plans/ED-12-add-item.md"
    );
    Ok(())
}

// AC: TU-04.6
#[test]
fn key_and_slug_expand_alone() -> TestResult {
    assert_eq!(expand("x/{key}.md", "ED-12", "add-item")?, "x/ED-12.md");
    assert_eq!(expand("x/{slug}.md", "ED-12", "add-item")?, "x/add-item.md");
    Ok(())
}

// AC: TU-04.6
#[test]
fn editor_layout_expands() -> TestResult {
    assert_eq!(
        expand("docs/specs/phases/{story}.md", "ED-12", "add-item")?,
        "docs/specs/phases/ED-12-add-item.md"
    );
    Ok(())
}

// AC: TU-04.6
#[test]
fn unknown_placeholder_is_named() {
    let err = expand("docs/{nope}.md", "ED-12", "a").unwrap_err();
    assert_eq!(err, PathPatternError::UnknownPlaceholder("nope".to_owned()));
    assert!(err.to_string().contains("nope"));
}

// AC: TU-04.6
#[test]
fn unclosed_brace_is_an_error() {
    assert_eq!(
        expand("docs/{story.md", "ED-12", "a").unwrap_err(),
        PathPatternError::UnclosedBrace
    );
}

// AC: TU-04.6
#[test]
fn absolute_or_parent_results_are_errors() {
    for pattern in ["/etc/{key}.md", "\\x\\{key}.md", "C:/x/{key}.md", "{key}"] {
        let result = expand(pattern, "ED-12", "a");
        if pattern == "{key}" {
            assert!(result.is_ok());
        } else {
            assert_eq!(result, Err(PathPatternError::Absolute), "{pattern}");
        }
    }
    for pattern in ["../{key}.md", "a/../{key}.md", "a\\..\\b"] {
        assert_eq!(
            expand(pattern, "ED-12", "a"),
            Err(PathPatternError::ParentComponent),
            "{pattern}"
        );
    }
    assert!(expand("a/..b/{key}.md", "ED-12", "a").is_ok());
}

// AC: TU-04.6
#[test]
fn slug_of_strips_the_kind_prefix() {
    assert_eq!(slug_of("story-add-item"), "add-item");
    assert_eq!(slug_of("spike-try-it"), "try-it");
    assert_eq!(slug_of("bug-crash"), "crash");
    assert_eq!(slug_of("plain"), "plain");
}

// AC: TU-04.6
#[test]
fn bad_pattern_in_component_toml_is_one_error() -> TestResult {
    let findings = check(&read(&fixture("invalid/bad-path-pattern"))?);
    let errors: Vec<_> = findings
        .iter()
        .filter(|f| f.severity == Severity::Error)
        .collect();
    assert_eq!(errors.len(), 1, "{findings:#?}");
    assert_eq!(errors[0].rule, Rule::BadPathPattern);
    assert!(errors[0].path.ends_with("component.toml"), "{errors:#?}");
    assert!(errors[0].message.contains("nope"), "{errors:#?}");
    Ok(())
}

// AC: TU-04.6
#[test]
fn defaults_give_no_bad_path_pattern() -> TestResult {
    let findings = check(&read(&fixture("valid"))?);
    assert!(
        findings.iter().all(|f| f.rule != Rule::BadPathPattern),
        "{findings:#?}"
    );
    Ok(())
}
