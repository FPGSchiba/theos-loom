//! The `.loom/` formats, the checkout and the fixture builder.

mod support;

use loom_gate::config::{CheckRole, ChecksToml, LoomToml, ProtectedToml, Weaker, read_loom_files};
use loom_gate::repo::{ChangeKind, Checkout, RepoId};
use support::Fixture;

const OWN_CHECKS: &str = include_str!("../../../.loom/checks.toml");
const OWN_PROTECTED: &str = include_str!("../../../.loom/protected.toml");

#[test]
fn checks_toml_reads_theos_loom_s_own_file() {
    let checks = ChecksToml::parse(OWN_CHECKS).expect("the file of this repository parses");
    let names: Vec<_> = checks.check.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["gate", "test", "coverage", "ui", "pr", "approval"]);
    assert_eq!(checks.check[1].command, "cargo xtask gate --only test");
    assert_eq!(checks.check[1].parts, ["test"]);
    assert_eq!(checks.scheduled.len(), 0);
    // `roles = ["secrets"]` lands on the gate check later; it is the only role there may be.
    assert!(
        checks
            .check
            .iter()
            .all(|c| c.roles.iter().all(|r| *r == CheckRole::Secrets))
    );
}

#[test]
fn checks_toml_reads_scheduled_entries_and_roles() {
    let text = r#"
        format = 1
        [[check]]
        name = "gpu-soft"
        command = "cargo test"
        roles = ["software-renderer"]
        [[scheduled]]
        name = "gpu"
        command = "cargo nextest run"
        hardware = "gpu"
    "#;
    let checks = ChecksToml::parse(text).expect("parses");
    assert_eq!(checks.check[0].roles, [CheckRole::SoftwareRenderer]);
    assert_eq!(checks.scheduled[0].hardware, "gpu");
}

#[test]
fn checks_toml_unknown_key_names_it() {
    let error = ChecksToml::parse("[[check]]\nname = \"a\"\ncommand = \"b\"\nbogus = 1\n")
        .expect_err("an unknown key is an error");
    let text = error.to_string();
    assert!(text.contains(".loom/checks.toml"), "{text}");
    assert!(text.contains("bogus"), "{text}");
    assert!(text.contains("line 4"), "{text}");
}

#[test]
fn checks_toml_rejects_another_format() {
    let error = ChecksToml::parse("format = 2\n").expect_err("only format 1 is known");
    assert!(error.to_string().contains("format"), "{error}");
}

#[test]
fn protected_matches_any_case_except_exactly() {
    let text = "protected = [\".github/**\", \"docs/**\"]\nexcept = [\"docs/plans/**\"]\n";
    let protected = ProtectedToml::parse(text).expect("parses");
    assert!(protected.is_protected(".GITHUB/x"));
    assert!(protected.is_protected("docs/a.md"));
    assert!(!protected.is_protected("docs/plans/a.md"));
    assert!(protected.is_protected("DOCS/PLANS/a.md"));
    assert!(!protected.is_protected("src/main.rs"));
}

#[test]
fn protected_star_stays_inside_a_folder() {
    let protected = ProtectedToml::parse("protected = [\"web/tsconfig*.json\"]\n").expect("parses");
    assert!(protected.is_protected("web/tsconfig.app.json"));
    assert!(!protected.is_protected("web/src/tsconfig.json"));
}

#[test]
fn protected_bad_glob_names_the_key() {
    let error = ProtectedToml::parse("protected = [\"a/[\"]\n").expect_err("not a glob");
    let text = error.to_string();
    assert!(
        text.contains(".loom/protected.toml") && text.contains("protected"),
        "{text}"
    );
}

#[test]
fn protected_reads_theos_loom_s_own_file() {
    let protected =
        ProtectedToml::parse(OWN_PROTECTED).expect("the file of this repository parses");
    assert!(protected.is_protected("CLAUDE.md"));
    assert!(protected.is_protected("xtask/src/main.rs"));
    assert!(!protected.is_protected("docs/plans/P06-x.md"));
    assert!(!protected.is_protected("crates/loom-gate/src/lib.rs"));
    assert_eq!(protected.tables().len(), 1);
    assert_eq!(protected.tables()[0].file, "Cargo.toml");
    assert_eq!(protected.tables()[0].table, "workspace.lints");
}

#[test]
fn weakening_loom_toml_parses() {
    let text = r#"
        format = 1
        disable = ["ts-skip"]
        [[threshold]]
        file = "gate/thresholds.toml"
        pointer = "/floor/loom-core"
        weaker = "lower"
    "#;
    let loom = LoomToml::parse(text).expect("parses");
    assert_eq!(loom.disable, ["ts-skip"]);
    assert_eq!(loom.threshold[0].pointer, "/floor/loom-core");
    assert_eq!(loom.threshold[0].weaker, Weaker::Lower);
    let error = LoomToml::parse("disable = []\nextra = 1\n").expect_err("unknown key");
    assert!(error.to_string().contains("extra"), "{error}");
}

#[tokio::test]
async fn checkout_changes_report_rename_as_delete_and_add() {
    let pr = Fixture::pr(&[], &["rename-lib"], &["refactor: rename lib"])
        .await
        .expect("fixture");
    let checkout = Checkout::at(&pr.path);
    let changes = checkout.changes(&pr.base, &pr.head).await.expect("changes");
    let seen: Vec<_> = changes.iter().map(|c| (c.path.as_str(), c.kind)).collect();
    assert_eq!(
        seen,
        [
            ("src/lib.rs", ChangeKind::Deleted),
            ("src/renamed.rs", ChangeKind::Added)
        ]
    );
}

#[tokio::test]
async fn checkout_changes_report_modified() {
    let pr = Fixture::pr(&[], &["workspace-lints"], &["build: lints"])
        .await
        .expect("fixture");
    let checkout = Checkout::at(&pr.path);
    let changes = checkout.changes(&pr.base, &pr.head).await.expect("changes");
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].path, "Cargo.toml");
    assert_eq!(changes[0].kind, ChangeKind::Modified);
}

#[tokio::test]
async fn checkout_read_is_from_git_not_worktree() {
    let fixture = Fixture::build("pass", &[]).await.expect("fixture");
    let committed = std::fs::read(fixture.path.join("README.md")).expect("readme");
    std::fs::write(fixture.path.join("README.md"), "changed in the work tree\n").expect("write");
    std::fs::write(fixture.path.join("untracked.txt"), "x").expect("write");
    let checkout = Checkout::at(&fixture.path);

    let read = checkout
        .read(&fixture.head, "README.md")
        .await
        .expect("read");
    assert_eq!(
        read,
        Some(committed),
        "bytes as committed, trailing newline included"
    );
    assert_eq!(
        checkout
            .read(&fixture.head, "untracked.txt")
            .await
            .expect("read"),
        None
    );
    assert_eq!(
        checkout.read(&fixture.head, "src").await.expect("read"),
        None,
        "a folder"
    );
    assert!(
        checkout
            .blob_id(&fixture.head, "README.md")
            .await
            .expect("id")
            .is_some()
    );
    assert_eq!(
        checkout.blob_id(&fixture.head, "nope").await.expect("id"),
        None
    );
}

#[tokio::test]
async fn checkout_lists_files_and_commits() {
    let pr = Fixture::pr(
        &[],
        &["unstrict"],
        &["feat: one", "fix: two", "docs: three"],
    )
    .await
    .expect("fixture");
    let checkout = Checkout::at(&pr.path);

    let files = checkout.files(&pr.head).await.expect("files");
    assert!(
        files.contains(&"web/src/add.test.ts".to_owned()),
        "{files:?}"
    );
    assert!(!files.contains(&"github.toml".to_owned()));

    assert_eq!(checkout.resolve("head").await.expect("resolve"), pr.head);
    assert_eq!(
        checkout.merge_base(&pr.base, &pr.head).await.expect("mb"),
        pr.base
    );
    let commits = checkout.commits(&pr.base, &pr.head).await.expect("commits");
    let messages: Vec<_> = commits.iter().map(|c| c.message.as_str()).collect();
    assert_eq!(messages, ["feat: one", "fix: two", "docs: three"]);
    assert_eq!(commits[2].sha, pr.head);

    let last = checkout.last_commits("head", 2).await.expect("last");
    let last: Vec<_> = last.iter().map(|c| c.message.as_str()).collect();
    assert_eq!(last, ["docs: three", "fix: two"], "newest first");
    assert!(checkout.resolve("--upload-pack=x").await.is_err());
}

#[tokio::test]
async fn checkout_clones_and_fetches() {
    let fixture = Fixture::build("pass", &[]).await.expect("fixture");
    let data = tempfile::tempdir().expect("tempdir");
    let url = fixture.path.to_str().expect("utf-8 path");

    let checkout = Checkout::open_or_clone(
        data.path(),
        "pass",
        url,
        &loom_run::git_auth::GitAuth::ambient(),
    )
    .await
    .expect("clone");
    assert!(data.path().join("clones/pass").is_dir());
    assert_eq!(
        checkout.resolve("main").await.expect("resolve"),
        fixture.head
    );

    // A second open reuses the clone; a fetch brings what the remote has gained.
    let again = Checkout::open_or_clone(
        data.path(),
        "pass",
        url,
        &loom_run::git_auth::GitAuth::ambient(),
    )
    .await
    .expect("open");
    loom_run::git::run_str(Some(&fixture.path), &["switch", "-q", "-c", "more"])
        .await
        .expect("branch");
    loom_run::git::run_str(
        Some(&fixture.path),
        &[
            "-c",
            "user.name=a",
            "-c",
            "user.email=a@example.invalid",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "feat: more",
        ],
    )
    .await
    .expect("commit");
    let tip = loom_run::git::run_str(Some(&fixture.path), &["rev-parse", "HEAD"])
        .await
        .expect("sha");
    again
        .fetch(&["+refs/heads/more:refs/heads/more"])
        .await
        .expect("fetch");
    assert_eq!(again.resolve("more").await.expect("resolve"), tip);
}

#[tokio::test]
async fn touched_tables_compare_the_parsed_table() {
    let protected = ProtectedToml::parse(OWN_PROTECTED).expect("parses");

    // The table appears: a missing table and a present one differ.
    let added = Fixture::pr(&[], &["workspace-lints"], &["build: lints"])
        .await
        .expect("fixture");
    let checkout = Checkout::at(&added.path);
    let touched = protected
        .touched_tables(&checkout, &added.base, &added.head)
        .await
        .expect("tables");
    assert_eq!(touched, ["Cargo.toml#workspace.lints"]);

    // The table is written another way: parsed it is the same, so nothing is touched.
    let same = Fixture::pr(
        &["workspace-lints"],
        &["workspace-lints-reformatted"],
        &["style: lints"],
    )
    .await
    .expect("fixture");
    let checkout = Checkout::at(&same.path);
    let touched = protected
        .touched_tables(&checkout, &same.base, &same.head)
        .await
        .expect("tables");
    assert!(touched.is_empty(), "{touched:?}");
}

// AC: TU-06.2
#[tokio::test]
async fn fixture_pass_builds() {
    let fixture = Fixture::build("pass", &[]).await.expect("fixture");
    let checkout = Checkout::at(&fixture.path);
    let files = checkout.files(&fixture.head).await.expect("files");
    for expected in [
        "README.md",
        "CLAUDE.md",
        ".loom/checks.toml",
        ".loom/protected.toml",
        "Cargo.toml",
        "Cargo.lock",
        "rust-toolchain.toml",
        "web/package.json",
        "web/pnpm-lock.yaml",
    ] {
        assert!(
            files.iter().any(|f| f == expected),
            "{expected} missing in {files:?}"
        );
    }
    assert!(
        !files.iter().any(|f| f == "github.toml"),
        "the facts are not committed"
    );

    let loom = read_loom_files(&checkout, &fixture.head)
        .await
        .expect("loom files");
    let checks = loom.checks.expect("checks parse");
    assert_eq!(checks.check.len(), 2);
    assert!(
        loom.protected
            .expect("protected parses")
            .is_protected("CLAUDE.md")
    );
    assert_eq!(loom.weakening.expect("weakening parses").rules.len(), 0);

    assert_eq!(fixture.facts.protection.required_checks.len(), 5);
    assert!(fixture.facts.protection.strict);
    assert_eq!(fixture.facts.check_runs.len(), 2);
}

#[tokio::test]
async fn overlays_remove_files_and_patch_the_facts() {
    let fixture = Fixture::build("pass", &["no-readme", "unstrict"])
        .await
        .expect("fixture");
    let checkout = Checkout::at(&fixture.path);
    assert_eq!(
        checkout
            .read(&fixture.head, "README.md")
            .await
            .expect("read"),
        None
    );
    assert!(!fixture.facts.protection.strict);
    assert!(
        fixture.facts.protection.pull_request_required,
        "the rest of the facts stays"
    );
    assert!(Fixture::build("pass", &["no-such-overlay"]).await.is_err());
}

#[tokio::test]
async fn a_missing_loom_file_is_an_error_of_that_file_only() {
    let pr = Fixture::pr(&[], &["no-loom"], &["chore: drop .loom"])
        .await
        .expect("fixture");
    let checkout = Checkout::at(&pr.path);
    assert_eq!(pr.pr.number, 1);
    assert_eq!(
        (pr.pr.base_sha.as_str(), pr.pr.head_sha.as_str()),
        (pr.base.as_str(), pr.head.as_str())
    );
    assert!(pr.facts.protection.exists);

    let at_base = read_loom_files(&checkout, &pr.base)
        .await
        .expect("loom files");
    assert!(at_base.checks.is_ok());
    let at_head = read_loom_files(&checkout, &pr.head)
        .await
        .expect("loom files");
    let error = at_head.checks.expect_err("no checks.toml");
    assert!(error.to_string().contains(".loom/checks.toml"), "{error}");
    assert!(at_head.protected.is_err());
    assert_eq!(
        at_head
            .weakening
            .expect("no weakening folder is an empty config")
            .rules
            .len(),
        0
    );
}

#[tokio::test]
async fn weakening_folder_gives_rule_files_and_loom_toml() {
    let fixture = Fixture::build("pass", &["weakening-rules"])
        .await
        .expect("fixture");
    let checkout = Checkout::at(&fixture.path);
    let loom = read_loom_files(&checkout, &fixture.head)
        .await
        .expect("loom files");
    let weakening = loom.weakening.expect("weakening parses");
    let paths: Vec<_> = weakening.rules.iter().map(|r| r.path.as_str()).collect();
    assert_eq!(
        paths,
        [
            ".loom/weakening/a-any.yml",
            ".loom/weakening/b-todo.yml",
            ".loom/weakening/c-ext.yaml"
        ],
        "sorted, direct children, only .yml"
    );
    assert!(weakening.rules[0].text.contains("id: ts-any"));
    assert_eq!(weakening.loom.disable, ["ts-skip"]);

    let bad = Fixture::build("pass", &["bad-loom-toml"])
        .await
        .expect("fixture");
    let loom = read_loom_files(&Checkout::at(&bad.path), &bad.head)
        .await
        .expect("loom files");
    let error = loom.weakening.expect_err("disable must be a list");
    assert!(
        error.to_string().contains(".loom/weakening/loom.toml"),
        "{error}"
    );
    assert!(loom.checks.is_ok(), "the other files are read on their own");
}

#[test]
fn weakening_loom_toml_requires_its_format() {
    let error = LoomToml::parse(
        "disable = []
",
    )
    .expect_err("format is required here");
    let text = error.to_string();
    assert!(
        text.contains("loom.toml") && text.contains("format"),
        "{text}"
    );
}

#[tokio::test]
async fn checkout_refuses_option_like_refspecs_and_odd_component_names() {
    let data = tempfile::tempdir().expect("tempdir");
    for bad in ["", ".", "..", "a/b", "a\\b", "C:x", "a:b"] {
        let error = Checkout::open_or_clone(
            data.path(),
            bad,
            "unused",
            &loom_run::git_auth::GitAuth::ambient(),
        )
        .await;
        assert!(error.is_err(), "{bad:?}");
    }
    for (owner, name) in [("..", "x"), ("a", ".."), (".", "x"), ("a", ".")] {
        let repo = RepoId {
            owner: owner.to_owned(),
            name: name.to_owned(),
        };
        let error = Checkout::open_or_clone_repo(
            data.path(),
            &repo,
            "unused",
            &loom_run::git_auth::GitAuth::ambient(),
        )
        .await;
        assert!(error.is_err(), "{repo}");
    }
    assert!(!data.path().join("clones").exists(), "nothing was made");
    assert!(!data.path().join("github").exists(), "nothing was made");
    let checkout = Checkout::at(data.path());
    assert!(checkout.fetch(&["--upload-pack=x"]).await.is_err());
    assert!(checkout.fetch(&[""]).await.is_err());
}

/// A commit on a new branch `name` of the repository at `path`.
async fn commit_on(path: &std::path::Path, name: &str) -> Result<(), loom_run::git::GitError> {
    loom_run::git::run_str(Some(path), &["switch", "-q", "-c", name]).await?;
    loom_run::git::run_str(
        Some(path),
        &[
            "-c",
            "user.name=a",
            "-c",
            "user.email=a@example.invalid",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "feat: moved",
        ],
    )
    .await?;
    Ok(())
}

// AC: TU-06.4
#[tokio::test]
async fn a_reused_clone_follows_the_repository_when_it_moves() {
    let old = Fixture::build("pass", &[]).await.expect("fixture");
    let new = Fixture::build("pass", &[]).await.expect("fixture");
    commit_on(&new.path, "moved").await.expect("commit");
    let data = tempfile::tempdir().expect("tempdir");
    let old_url = old.path.to_str().expect("utf-8 path");
    let new_url = new.path.to_str().expect("utf-8 path");
    Checkout::open_or_clone(
        data.path(),
        "pass",
        old_url,
        &loom_run::git_auth::GitAuth::ambient(),
    )
    .await
    .expect("clone");

    // The component's repository moved: the clone is pointed at the new one and fetches it.
    let moved = Checkout::open_or_clone(
        data.path(),
        "pass",
        new_url,
        &loom_run::git_auth::GitAuth::ambient(),
    )
    .await
    .expect("open");
    let origin = loom_run::git::run_str(Some(moved.path()), &["remote", "get-url", "origin"])
        .await
        .expect("origin");
    assert_eq!(origin, new_url);
    moved
        .fetch(&["+refs/heads/*:refs/heads/*"])
        .await
        .expect("fetch");
    assert!(
        moved.resolve("moved").await.is_ok(),
        "the new repository's branch"
    );
}

// AC: TU-06.2
#[tokio::test]
async fn clones_of_repositories_and_components_never_share_a_folder() {
    let one = Fixture::build("pass", &[]).await.expect("fixture");
    let two = Fixture::build("pass", &[]).await.expect("fixture");
    commit_on(&two.path, "two").await.expect("commit");
    let data = tempfile::tempdir().expect("tempdir");
    let one_url = one.path.to_str().expect("utf-8 path");
    let two_url = two.path.to_str().expect("utf-8 path");
    // `a-b/c` and `a/b-c` once both became `a-b-c`; `a-b-c` is also a component id.
    let first = RepoId {
        owner: "a-b".to_owned(),
        name: "c".to_owned(),
    };
    let second = RepoId {
        owner: "a".to_owned(),
        name: "b-c".to_owned(),
    };
    let first = Checkout::open_or_clone_repo(
        data.path(),
        &first,
        one_url,
        &loom_run::git_auth::GitAuth::ambient(),
    )
    .await
    .expect("clone");
    let second = Checkout::open_or_clone_repo(
        data.path(),
        &second,
        two_url,
        &loom_run::git_auth::GitAuth::ambient(),
    )
    .await
    .expect("clone");
    let component = Checkout::open_or_clone(
        data.path(),
        "a-b-c",
        one_url,
        &loom_run::git_auth::GitAuth::ambient(),
    )
    .await
    .expect("clone");
    let folders = [first.path(), second.path(), component.path()];
    for (i, a) in folders.iter().enumerate() {
        for b in &folders[i + 1..] {
            assert!(!a.starts_with(b) && !b.starts_with(a), "{a:?} and {b:?}");
        }
    }
    second
        .fetch(&["+refs/heads/*:refs/heads/*"])
        .await
        .expect("fetch");
    assert!(second.resolve("two").await.is_ok(), "its own repository");
    assert!(first.resolve("two").await.is_err(), "not the other's");
}
