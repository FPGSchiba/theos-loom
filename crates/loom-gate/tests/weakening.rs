//! The AC tag scan (R4) and R6's weakening engine: built-in rules, repo rules, the ratchet and
//! the thresholds.

#[expect(
    dead_code,
    reason = "this binary reads the fixtures' commits, not their fake GitHub facts"
)]
mod support;

use loom_gate::config::{LoomToml, RuleFile, Threshold, WeakeningConfig, Weaker, read_loom_files};
use loom_gate::repo::Checkout;
use loom_gate::tags::{Tag, scan_tags};
use loom_gate::weakening::{
    BUILTIN_IDS, Ratchet, RatchetDirection, RatchetOutcome, count, load_rules, threshold_moved,
};
use loom_run::git;
use support::Fixture;

// --- helpers -------------------------------------------------------------------------------------

type Res<T> = Result<T, Box<dyn std::error::Error>>;
type TestResult = Res<()>;

fn builtins() -> Res<Vec<Ratchet>> {
    load_rules(&WeakeningConfig::default()).map_err(|reasons| reasons.join("; ").into())
}

fn builtin(id: &str) -> Res<Ratchet> {
    builtins()?
        .into_iter()
        .find(|r| r.rule_id == id)
        .ok_or_else(|| format!("no built-in rule `{id}`").into())
}

/// The lines (from 1) where built-in rule `id` matches `text` as the file `path`.
fn lines(id: &str, path: &str, text: &str) -> Res<Vec<u32>> {
    Ok(builtin(id)?.matches(path, text))
}

fn config(rules: &[(&str, &str)], loom: &str) -> Res<WeakeningConfig> {
    Ok(WeakeningConfig {
        rules: rules
            .iter()
            .map(|(path, text)| RuleFile {
                path: (*path).to_owned(),
                text: (*text).to_owned(),
            })
            .collect(),
        loom: LoomToml::parse(loom)?,
    })
}

/// Writes `files` (path, bytes; `None` deletes) into the repository at `repo` and commits them
/// under a fixed identity; returns the new head.
async fn commit_files(repo: &std::path::Path, files: &[(&str, Option<&[u8]>)]) -> Res<String> {
    for (path, bytes) in files {
        let target = repo.join(path);
        match bytes {
            Some(bytes) => {
                if let Some(parent) = target.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::write(&target, bytes)?;
            }
            None => std::fs::remove_file(&target)?,
        }
    }
    git::run_str(Some(repo), &["add", "-A"]).await?;
    git::run_str(
        Some(repo),
        &[
            "-c",
            "user.name=Loom Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-q",
            "-m",
            "test: change",
        ],
    )
    .await?;
    Ok(git::run_str(Some(repo), &["rev-parse", "HEAD"]).await?)
}

/// Counts the built-in rules over a PR whose head changes `files` on the passing fixture.
async fn count_pr(files: &[(&str, Option<&[u8]>)]) -> Res<Vec<RatchetOutcome>> {
    let pr = Fixture::pr(&[], &[], &["test: change"]).await?;
    let head = commit_files(&pr.path, files).await?;
    let checkout = Checkout::at(&pr.path);
    let changes = checkout.changes(&pr.base, &head).await?;
    Ok(count(&checkout, &builtins()?, &changes, &pr.base, &head).await?)
}

fn outcome<'a>(outcomes: &'a [RatchetOutcome], id: &str) -> Res<&'a RatchetOutcome> {
    outcomes
        .iter()
        .find(|o| o.rule_id == id)
        .ok_or_else(|| format!("no outcome for `{id}`").into())
}

/// The passing fixture's `src/lib.rs`, read at run time: an `include_str!` would put its example
/// tag into the workspace view of `xtask ac-trace`.
fn lib() -> Res<String> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/repos/pass/src/lib.rs");
    Ok(std::fs::read_to_string(path)?)
}

// --- AC tags -------------------------------------------------------------------------------------

// AC: TU-06.3
#[test]
fn tags_one_and_several_ids() {
    let text =
        "// AC: TU-06.3\n#[test]\nfn a() {}\n\n  // AC: ED-12.3, ED-4.R2\nit('b', () => {});\n";
    assert_eq!(
        scan_tags("a.rs", text.as_bytes()),
        [
            Tag {
                path: "a.rs".to_owned(),
                line: 1,
                ids: vec!["TU-06.3".to_owned()]
            },
            Tag {
                path: "a.rs".to_owned(),
                line: 5,
                ids: vec!["ED-12.3".to_owned(), "ED-4.R2".to_owned()]
            }
        ]
    );
}

// AC: TU-06.3
#[test]
fn tags_after_hash_comment() {
    let tags = scan_tags("check.sh", b"#!/bin/sh\n# AC: TU-06.2\ntrue\n");
    assert_eq!(tags.len(), 1);
    assert_eq!(tags[0].line, 2);
    assert_eq!(tags[0].ids, ["TU-06.2"]);
}

// AC: TU-06.3
#[test]
fn tags_ignore_lines_that_are_no_tag() {
    let text =
        "/// AC: TU-06.3\n// ACs are criteria\n// AC: not an id\nlet x = 1; // AC: TU-06.3\n";
    assert_eq!(scan_tags("a.rs", text.as_bytes()), []);
}

// AC: TU-06.3
#[test]
fn tags_in_crlf_file() {
    let tags = scan_tags(
        "a.rs",
        b"// AC: TU-06.3, TU-06.4\r\n#[test]\r\nfn a() {}\r\n",
    );
    assert_eq!(tags.len(), 1);
    assert_eq!(tags[0].ids, ["TU-06.3", "TU-06.4"]);
}

// AC: TU-06.3
#[test]
fn tags_skip_non_utf8() {
    assert_eq!(scan_tags("a.bin", b"// AC: TU-06.3\n\xff\xfe\n"), []);
    assert_eq!(scan_tags("a.bin", b"// AC: TU-06.3\n\0binary\n"), []);
}

// --- built-in rules: Rust ------------------------------------------------------------------------

// AC: TU-06.3
#[test]
fn builtin_ids_are_the_loaded_ones() -> TestResult {
    let ids: Vec<String> = builtins()?.into_iter().map(|r| r.rule_id).collect();
    assert_eq!(ids, BUILTIN_IDS);
    Ok(())
}

// AC: TU-06.3
#[test]
fn rust_ignore_bare_matches() -> TestResult {
    let text = "#[test]\n#[ignore]\nfn slow() {}\n";
    assert_eq!(lines("rust-ignore-without-reason", "src/a.rs", text)?, [2]);
    let rule = builtin("rust-ignore-without-reason")?;
    assert_eq!(rule.direction, RatchetDirection::NoMore);
    assert!(format!("{rule:?}").contains("rust-ignore-without-reason"));
    assert_eq!(rule.source, "built-in rust.yml");
    assert_eq!(rule.message, "`#[ignore]` without a reason skips a test");
    Ok(())
}

// AC: TU-06.3
#[test]
fn rust_ignore_with_reason_does_not_match() -> TestResult {
    let text = "#[test]\n#[ignore = \"needs a GPU\"]\nfn slow() {}\nfn ignore() {}\n";
    assert_eq!(
        lines("rust-ignore-without-reason", "src/a.rs", text)?,
        [] as [u32; 0]
    );
    Ok(())
}

// AC: TU-06.3
#[test]
fn rust_allow_matches_outer_and_inner() -> TestResult {
    let text = "#![allow(dead_code)]\n\n#[allow(clippy::pedantic)]\nfn a() {}\n";
    assert_eq!(lines("rust-allow", "src/a.rs", text)?, [1, 3]);
    Ok(())
}

// AC: TU-06.3
#[test]
fn rust_allow_does_not_match_other_attributes() -> TestResult {
    let text = "#[expect(dead_code, reason = \"x\")]\n#[allowed]\n#[derive(Debug)]\nstruct A;\nfn allow() {}\n";
    assert_eq!(lines("rust-allow", "src/a.rs", text)?, [] as [u32; 0]);
    Ok(())
}

// AC: TU-06.3
#[test]
fn rust_expect_without_reason_matches() -> TestResult {
    let text = "#[expect(dead_code)]\nfn a() {}\n#![expect(unused)]\n";
    assert_eq!(
        lines("rust-expect-without-reason", "src/a.rs", text)?,
        [1, 3]
    );
    Ok(())
}

// AC: TU-06.3
#[test]
fn rust_expect_with_reason_does_not_match() -> TestResult {
    let text = "#[expect(dead_code, reason = \"only the tests use it\")]\nfn a() {}\nfn b() { x.expect(\"y\"); }\n";
    assert_eq!(
        lines("rust-expect-without-reason", "src/a.rs", text)?,
        [] as [u32; 0]
    );
    Ok(())
}

// AC: TU-06.3
#[test]
fn rust_test_counts_test_and_tokio_test() -> TestResult {
    let text = "#[test]\nfn a() {}\n\n#[tokio::test]\nasync fn b() {}\n\n#[tokio::test(flavor = \"multi_thread\")]\nasync fn c() {}\n";
    assert_eq!(lines("rust-test", "src/a.rs", text)?, [1, 4, 7]);
    assert_eq!(builtin("rust-test")?.direction, RatchetDirection::NoFewer);
    Ok(())
}

// AC: TU-06.3
#[test]
fn rust_test_does_not_count_other_attributes() -> TestResult {
    let text = "#[cfg(test)]\nmod tests {}\n#[test_case(1)]\nfn a() {}\nfn test() {}\n";
    assert_eq!(lines("rust-test", "src/a.rs", text)?, [] as [u32; 0]);
    Ok(())
}

// AC: TU-06.3
#[test]
fn rust_rules_do_not_read_other_languages() -> TestResult {
    assert_eq!(
        lines("rust-allow", "web/a.ts", "// #[allow(x)]\n")?,
        [] as [u32; 0]
    );
    assert_eq!(
        lines("rust-allow", "notes.md", "#[allow(x)]\n")?,
        [] as [u32; 0]
    );
    Ok(())
}

// --- built-in rules: TypeScript ------------------------------------------------------------------

// AC: TU-06.3
#[test]
fn ts_eslint_disable_matches_every_form() -> TestResult {
    let text = "/* eslint-disable */\n// eslint-disable-next-line no-console\nconsole.log(1); // eslint-disable-line\n";
    assert_eq!(lines("ts-eslint-disable", "web/a.ts", text)?, [1, 2, 3]);
    Ok(())
}

// AC: TU-06.3
#[test]
fn ts_eslint_disable_ignores_other_comments() -> TestResult {
    let text = "// eslint is on\nconst s = \"eslint-disable\";\n/* eslint-enable */\n";
    assert_eq!(
        lines("ts-eslint-disable", "web/a.ts", text)?,
        [] as [u32; 0]
    );
    Ok(())
}

// AC: TU-06.3
#[test]
fn ts_skip_matches_it_test_and_describe() -> TestResult {
    let text =
        "it.skip('a', () => {});\ntest.skip('b', () => {});\ndescribe.skip('c', () => {});\n";
    assert_eq!(lines("ts-skip", "web/a.test.ts", text)?, [1, 2, 3]);
    Ok(())
}

// AC: TU-06.3
#[test]
fn ts_skip_does_not_match_other_objects() -> TestResult {
    let text = "list.skip(1);\nit('a', () => {});\nit.only('b', () => {});\n";
    assert_eq!(lines("ts-skip", "web/a.test.ts", text)?, [] as [u32; 0]);
    Ok(())
}

// AC: TU-06.3
#[test]
fn ts_only_matches_it_test_and_describe() -> TestResult {
    let text =
        "it.only('a', () => {});\ntest.only('b', () => {});\ndescribe.only('c', () => {});\n";
    assert_eq!(lines("ts-only", "web/a.test.ts", text)?, [1, 2, 3]);
    Ok(())
}

// AC: TU-06.3
#[test]
fn ts_only_does_not_match_other_objects() -> TestResult {
    let text = "options.only(1);\nit.skip('a', () => {});\n";
    assert_eq!(lines("ts-only", "web/a.test.ts", text)?, [] as [u32; 0]);
    Ok(())
}

// AC: TU-06.3
#[test]
fn ts_test_counts_it_and_test_calls() -> TestResult {
    let text = "it('a', () => {});\ntest('b', async () => {});\n";
    assert_eq!(lines("ts-test", "web/a.test.ts", text)?, [1, 2]);
    assert_eq!(builtin("ts-test")?.direction, RatchetDirection::NoFewer);
    Ok(())
}

// AC: TU-06.3
#[test]
fn ts_test_does_not_count_other_calls() -> TestResult {
    let text = "describe('a', () => {});\nit.skip('b', () => {});\nexpect(it).toBe(1);\n";
    assert_eq!(lines("ts-test", "web/a.test.ts", text)?, [] as [u32; 0]);
    Ok(())
}

// AC: TU-06.3
#[test]
fn ts_rules_apply_to_tsx_files() -> TestResult {
    let text = "it.skip('renders', () => {\n  render(<App />);\n});\nit('a', () => {});\n";
    assert_eq!(lines("ts-skip", "web/App.test.tsx", text)?, [1]);
    assert_eq!(lines("ts-test", "web/App.test.tsx", text)?, [4]);
    Ok(())
}

// --- loading rules -------------------------------------------------------------------------------

const REPO_RULE: &str = "id: rust-todo\nlanguage: rust\nmessage: no todo\nrule:\n  pattern: todo!()\nmetadata:\n  loom-ratchet: no-more\n";

// AC: TU-06.3
#[test]
fn repo_rule_yml_adds_a_rule() -> TestResult {
    let rules = load_rules(&config(
        &[(".loom/weakening/todo.yml", REPO_RULE)],
        "format = 1\n",
    )?)
    .expect("rules");
    assert_eq!(rules.len(), BUILTIN_IDS.len() + 1);
    let todo = rules
        .iter()
        .find(|r| r.rule_id == "rust-todo")
        .expect("rust-todo");
    assert_eq!(todo.direction, RatchetDirection::NoMore);
    assert_eq!(todo.message, "no todo");
    assert_eq!(todo.matches("src/a.rs", "fn a() {\n    todo!()\n}\n"), [2]);
    Ok(())
}

// AC: TU-06.3
#[test]
fn repo_rule_file_may_hold_several_rules() -> TestResult {
    let text = format!(
        "{REPO_RULE}---\nid: ts-any\nlanguage: typescript\nrule:\n  kind: predefined_type\n  regex: ^any$\nmetadata:\n  loom-ratchet: no-more\n"
    );
    let rules = load_rules(&config(
        &[(".loom/weakening/two.yaml", &text)],
        "format = 1\n",
    )?)
    .expect("rules");
    assert_eq!(rules.len(), BUILTIN_IDS.len() + 2);
    Ok(())
}

// AC: TU-06.3
#[tokio::test]
async fn rules_load_from_the_repo_s_weakening_folder() -> TestResult {
    let fixture = Fixture::build("pass", &["weakening-rules"])
        .await
        .expect("fixture");
    let checkout = Checkout::at(&fixture.path);
    let loom = read_loom_files(&checkout, &fixture.head)
        .await
        .expect("read");
    let rules = load_rules(&loom.weakening.expect("weakening parses")).expect("rules");
    let ids: Vec<&str> = rules.iter().map(|r| r.rule_id.as_str()).collect();
    assert!(!ids.contains(&"ts-skip"), "disabled: {ids:?}");
    for id in ["ts-any", "rust-todo", "ts-yaml"] {
        assert!(ids.contains(&id), "{id}: {ids:?}");
    }
    let any = rules
        .iter()
        .find(|r| r.rule_id == "ts-any")
        .expect("ts-any");
    assert_eq!(any.source, ".loom/weakening/a-any.yml");
    Ok(())
}

// AC: TU-06.3
#[test]
fn disable_removes_builtin() -> TestResult {
    let rules = load_rules(&config(
        &[],
        "format = 1\ndisable = [\"ts-skip\", \"rust-allow\"]\n",
    )?)
    .expect("rules");
    let ids: Vec<&str> = rules.iter().map(|r| r.rule_id.as_str()).collect();
    assert!(!ids.contains(&"ts-skip"), "{ids:?}");
    assert!(!ids.contains(&"rust-allow"), "{ids:?}");
    assert_eq!(ids.len(), BUILTIN_IDS.len() - 2);
    Ok(())
}

// AC: TU-06.3
#[test]
fn unknown_language_is_a_reason() -> TestResult {
    let text = REPO_RULE.replace("language: rust", "language: cobol");
    let reasons = load_rules(&config(
        &[(".loom/weakening/c.yml", &text)],
        "format = 1\n",
    )?)
    .expect_err("cobol is not built in");
    assert_eq!(reasons.len(), 1, "{reasons:?}");
    assert!(reasons[0].contains(".loom/weakening/c.yml"), "{reasons:?}");
    assert!(reasons[0].contains("cobol"), "{reasons:?}");
    Ok(())
}

// AC: TU-06.3
#[test]
fn bad_yaml_is_a_reason() -> TestResult {
    let reasons = load_rules(&config(
        &[
            (".loom/weakening/a.yml", "id: [unclosed\n"),
            (".loom/weakening/b.yml", REPO_RULE),
        ],
        "format = 1\n",
    )?)
    .expect_err("a.yml does not parse");
    assert_eq!(reasons.len(), 1, "{reasons:?}");
    assert!(
        reasons[0].starts_with(".loom/weakening/a.yml"),
        "{reasons:?}"
    );
    Ok(())
}

// AC: TU-06.3
#[test]
fn missing_or_wrong_ratchet_is_a_reason() -> TestResult {
    let missing = REPO_RULE.replace("metadata:\n  loom-ratchet: no-more\n", "");
    let wrong = REPO_RULE.replace("no-more", "sometimes");
    let reasons = load_rules(&config(
        &[
            (".loom/weakening/a.yml", &missing),
            (".loom/weakening/b.yml", &wrong),
        ],
        "format = 1\n",
    )?)
    .expect_err("both are bad");
    assert_eq!(reasons.len(), 2, "{reasons:?}");
    assert!(reasons[0].contains("loom-ratchet"), "{reasons:?}");
    assert!(reasons[1].contains("sometimes"), "{reasons:?}");
    Ok(())
}

// AC: TU-06.3
#[test]
fn a_rule_without_a_kind_or_a_bad_glob_is_a_reason() -> TestResult {
    let no_kind = REPO_RULE.replace("pattern: todo!()", "regex: todo");
    let bad_glob = format!("{REPO_RULE}files:\n  - \"src/[\"\n");
    let reasons = load_rules(&config(
        &[
            (".loom/weakening/a.yml", &no_kind),
            (".loom/weakening/b.yml", &bad_glob),
        ],
        "format = 1\n",
    )?)
    .expect_err("both are bad");
    assert_eq!(reasons.len(), 2, "{reasons:?}");
    Ok(())
}

// AC: TU-06.3
#[test]
fn a_repo_rule_may_not_reuse_an_enabled_id() -> TestResult {
    let text = REPO_RULE.replace("id: rust-todo", "id: rust-allow");
    let reasons = load_rules(&config(
        &[(".loom/weakening/a.yml", &text)],
        "format = 1\n",
    )?)
    .expect_err("rust-allow is built in");
    assert!(reasons[0].contains("rust-allow"), "{reasons:?}");
    let disabled = load_rules(&config(
        &[(".loom/weakening/a.yml", &text)],
        "format = 1\ndisable = [\"rust-allow\"]\n",
    )?)
    .expect("a disabled built-in's id is free");
    assert_eq!(disabled.len(), BUILTIN_IDS.len());
    Ok(())
}

// AC: TU-06.3
#[test]
fn files_and_ignores_select_paths() -> TestResult {
    let text = format!("{REPO_RULE}files:\n  - \"src/**\"\nignores:\n  - \"src/gen/**\"\n");
    let rules = load_rules(&config(
        &[(".loom/weakening/a.yml", &text)],
        "format = 1\n",
    )?)
    .expect("rules");
    let todo = rules
        .iter()
        .find(|r| r.rule_id == "rust-todo")
        .expect("rust-todo");
    let body = "fn a() { todo!() }\n";
    assert_eq!(todo.matches("src/a.rs", body), [1]);
    assert_eq!(todo.matches("tests/a.rs", body), [] as [u32; 0]);
    assert_eq!(todo.matches("src/gen/a.rs", body), [] as [u32; 0]);
    Ok(())
}

// --- the ratchet ---------------------------------------------------------------------------------

// AC: TU-06.3
#[tokio::test]
async fn ratchet_no_more_fails_on_more() -> TestResult {
    let lib = lib()?;
    let ignored = format!(
        "{lib}
#[test]
#[ignore]
fn slow() {{}}
"
    );
    let outcomes = count_pr(&[("src/lib.rs", Some(ignored.as_bytes()))]).await?;
    let ignore = outcome(&outcomes, "rust-ignore-without-reason")?;
    assert_eq!((ignore.base, ignore.head), (0, 1));
    assert!(ignore.weakened());
    assert_eq!(ignore.direction, RatchetDirection::NoMore);
    let line = u32::try_from(lib.lines().count() + 3).expect("line");
    assert_eq!(ignore.lines, [("src/lib.rs".to_owned(), line)]);
    let test = outcome(&outcomes, "rust-test")?;
    assert_eq!((test.base, test.head), (1, 2));
    Ok(())
}

// AC: TU-06.3
#[tokio::test]
async fn ratchet_no_fewer_fails_on_fewer() -> TestResult {
    let without = "//! The passing fixture's library.\n\n/// Adds two numbers.\npub fn add(a: u32, b: u32) -> u32 {\n    a + b\n}\n";
    let outcomes = count_pr(&[("src/lib.rs", Some(without.as_bytes()))]).await?;
    let test = outcome(&outcomes, "rust-test")?;
    assert_eq!((test.base, test.head), (1, 0));
    assert!(test.weakened());
    assert_eq!(test.direction, RatchetDirection::NoFewer);
    // Line 13: the fixture's `#[test]`, below its `// AC:` tag.
    assert_eq!(test.lines, [("src/lib.rs".to_owned(), 13)]);
    Ok(())
}

// AC: TU-06.3
#[tokio::test]
async fn ratchet_moved_test_nets_zero() -> TestResult {
    let pr = Fixture::pr(&[], &["rename-lib"], &["refactor: rename lib"])
        .await
        .expect("fixture");
    let checkout = Checkout::at(&pr.path);
    let changes = checkout.changes(&pr.base, &pr.head).await.expect("changes");
    assert_eq!(changes.len(), 2, "a delete and an add");
    let outcomes = count(&checkout, &builtins()?, &changes, &pr.base, &pr.head)
        .await
        .expect("count");
    let test = outcome(&outcomes, "rust-test")?;
    assert_eq!((test.base, test.head), (1, 1));
    assert!(!test.weakened(), "a moved test nets zero");
    Ok(())
}

// AC: TU-06.3
#[tokio::test]
async fn ratchet_counts_crlf_file_like_lf() -> TestResult {
    let lf = "#[test]\n#[ignore]\nfn a() {}\n\n#[tokio::test]\nasync fn b() {}\n";
    let crlf = lf.replace('\n', "\r\n");
    let outcomes = count_pr(&[
        ("src/lf.rs", Some(lf.as_bytes())),
        ("src/crlf.rs", Some(crlf.as_bytes())),
    ])
    .await?;
    let test = outcome(&outcomes, "rust-test")?;
    assert_eq!((test.base, test.head), (0, 4));
    let ignore = outcome(&outcomes, "rust-ignore-without-reason")?;
    assert_eq!(
        ignore.lines,
        [("src/crlf.rs".to_owned(), 2), ("src/lf.rs".to_owned(), 2)]
    );
    Ok(())
}

// AC: TU-06.3
#[tokio::test]
async fn ratchet_skips_non_utf8_and_binary_files() -> TestResult {
    let outcomes = count_pr(&[
        (
            "src/latin1.rs",
            Some(b"#[test]\nfn caf\xe9() {}\n".as_slice()),
        ),
        ("src/zero.rs", Some(b"#[test]\nfn a() {}\n\0".as_slice())),
    ])
    .await?;
    let test = outcome(&outcomes, "rust-test")?;
    assert_eq!((test.base, test.head), (0, 0));
    Ok(())
}

// AC: TU-06.3
#[tokio::test]
async fn ratchet_counts_only_changed_files_and_deleted_ones_at_base() -> TestResult {
    let outcomes = count_pr(&[
        ("src/lib.rs", None),
        (
            "web/src/extra.test.ts",
            Some(b"it('x', () => {});\n".as_slice()),
        ),
    ])
    .await?;
    let rust = outcome(&outcomes, "rust-test")?;
    assert_eq!((rust.base, rust.head), (1, 0));
    let ts = outcome(&outcomes, "ts-test")?;
    assert_eq!(
        (ts.base, ts.head),
        (0, 1),
        "add.test.ts is unchanged and not counted"
    );
    assert_eq!(outcomes.len(), BUILTIN_IDS.len());
    Ok(())
}

// --- thresholds ----------------------------------------------------------------------------------

fn threshold(file: &str, pointer: &str, weaker: Weaker) -> Threshold {
    Threshold {
        file: file.to_owned(),
        pointer: pointer.to_owned(),
        weaker,
    }
}

// AC: TU-06.3
#[test]
fn threshold_lower_floor_is_weaker() {
    let t = threshold("gate/thresholds.toml", "/floor/core", Weaker::Lower);
    let base = b"[floor]\ncore = 80\n".as_slice();
    let lower = threshold_moved(Some(base), Some(b"[floor]\ncore = 79.5\n"), &t).expect("ok");
    let reason = lower.expect("a lower floor is weaker");
    assert!(reason.contains("gate/thresholds.toml"), "{reason}");
    assert!(reason.contains("/floor/core"), "{reason}");
    assert_eq!(
        threshold_moved(Some(base), Some(b"[floor]\ncore = 85\n"), &t),
        Ok(None),
        "a higher floor is stronger"
    );
    assert_eq!(threshold_moved(Some(base), Some(base), &t), Ok(None));
}

// AC: TU-06.3
#[test]
fn threshold_higher_max_drop_is_weaker() {
    let t = threshold("limits.json", "/max_drop", Weaker::Higher);
    let base = br#"{"max_drop": 2}"#.as_slice();
    assert!(
        threshold_moved(Some(base), Some(br#"{"max_drop": 3}"#), &t)
            .expect("ok")
            .is_some()
    );
    assert_eq!(
        threshold_moved(Some(base), Some(br#"{"max_drop": 1}"#), &t),
        Ok(None)
    );
}

// AC: TU-06.3
#[test]
fn threshold_pointer_gone_is_weaker() {
    let t = threshold("gate/thresholds.toml", "/floor/core", Weaker::Lower);
    let base = b"[floor]\ncore = 80\n".as_slice();
    assert!(
        threshold_moved(Some(base), Some(b"[floor]\nother = 80\n"), &t)
            .expect("ok")
            .is_some(),
        "the key is gone"
    );
    assert!(
        threshold_moved(Some(base), None, &t).expect("ok").is_some(),
        "the file is gone"
    );
    assert!(
        threshold_moved(Some(base), Some(b"[floor]\ncore = \"80\"\n"), &t)
            .expect("ok")
            .is_some(),
        "no longer a number"
    );
    assert_eq!(
        threshold_moved(None, Some(base), &t),
        Ok(None),
        "nothing to weaken at the base"
    );
}

// AC: TU-06.3
#[test]
fn threshold_reads_toml_json_yaml() {
    for (file, base, head) in [
        ("t.toml", "a = { b = [1, 2] }\n", "a = { b = [1, 1] }\n"),
        (
            "t.json",
            r#"{"a": {"b": [1, 2]}}"#,
            r#"{"a": {"b": [1, 1]}}"#,
        ),
        ("t.yaml", "a:\n  b: [1, 2]\n", "a:\n  b: [1, 1]\n"),
        (
            "t.yml",
            "a:\n  b:\n    - 1\n    - 2\n",
            "a:\n  b:\n    - 1\n    - 1\n",
        ),
    ] {
        let t = threshold(file, "/a/b/1", Weaker::Lower);
        assert!(
            threshold_moved(Some(base.as_bytes()), Some(head.as_bytes()), &t)
                .expect(file)
                .is_some(),
            "{file}"
        );
    }
}

// AC: TU-06.3
#[test]
fn threshold_that_cannot_be_read_is_an_error_reason() {
    let t = threshold("t.ini", "/a", Weaker::Lower);
    let error = threshold_moved(Some(b"a=1"), Some(b"a=1"), &t).expect_err("no ini");
    assert!(error.contains("t.ini"), "{error}");
    let t = threshold("t.toml", "/a", Weaker::Lower);
    let error = threshold_moved(Some(b"a = [\n"), Some(b"a = 1\n"), &t).expect_err("bad toml");
    assert!(error.contains("t.toml"), "{error}");
}
