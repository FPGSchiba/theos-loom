//! Key assignment for sliced stories (TU-04.2).

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use loom_plan::keys::{self, KeysError};
use loom_plan::{Rule, check, read};

type TestResult = Result<(), Box<dyn std::error::Error>>;

const SHOP: &str = "components/app/initiative-shop/tickets";

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/keys")
        .join(name)
}

/// Copies a fixture tree into a temp dir; fixtures are never edited in place.
fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

fn work_copy(name: &str) -> Result<tempfile::TempDir, Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir()?;
    copy_tree(&fixture(name), dir.path())?;
    Ok(dir)
}

type FileBytes = Vec<(PathBuf, Vec<u8>)>;

fn files_of(root: &Path) -> Result<FileBytes, Box<dyn std::error::Error>> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
        for entry in fs::read_dir(dir)? {
            let path = entry?.path();
            if path.is_dir() {
                walk(&path, out)?;
            } else {
                out.push(path);
            }
        }
        Ok(())
    }
    let mut paths = Vec::new();
    walk(root, &mut paths)?;
    paths.sort();
    paths
        .into_iter()
        .map(|p| Ok((p.strip_prefix(root)?.to_owned(), fs::read(&p)?)))
        .collect()
}

// AC: TU-04.2
#[test]
fn new_stories_get_next_keys_in_build_order() -> TestResult {
    let dir = work_copy("new-stories")?;
    let assigned = keys::assign(dir.path(), None)?;
    let got: Vec<(&str, &str)> = assigned
        .iter()
        .map(|a| (a.path.as_str(), a.key.as_str()))
        .collect();
    // The table lists story-new-z before story-new-a: build order, not name order.
    assert_eq!(
        got,
        [
            (
                format!("{SHOP}/epic-cart/tickets/story-new-z.md").as_str(),
                "ED-8"
            ),
            (
                format!("{SHOP}/epic-cart/tickets/story-new-a.md").as_str(),
                "ED-9"
            ),
        ]
    );
    let z = fs::read_to_string(dir.path().join(&assigned[0].path))?;
    assert!(
        z.contains("covers: [\"R1\"]\nkey: ED-8\norigin: sliced\n---\n"),
        "{z}"
    );
    Ok(())
}

// AC: TU-04.2
#[test]
fn each_epic_prefix_counts_on_its_own() -> TestResult {
    let dir = work_copy("two-epics")?;
    let assigned = keys::assign(dir.path(), None)?;
    let keys: Vec<&str> = assigned.iter().map(|a| a.key.as_str()).collect();
    assert_eq!(keys, ["ED-5", "EN-3"]);
    Ok(())
}

// AC: TU-04.2
#[test]
fn keyed_stories_and_all_other_bytes_stay_as_they_were() -> TestResult {
    let dir = work_copy("new-stories")?;
    let before = files_of(dir.path())?;
    let assigned = keys::assign(dir.path(), None)?;
    let after = files_of(dir.path())?;
    assert_eq!(assigned.len(), 2);
    assert_eq!(before.len(), after.len());
    let touched: Vec<PathBuf> = assigned.iter().map(|a| PathBuf::from(&a.path)).collect();
    for ((path, old), (_, new)) in before.iter().zip(&after) {
        if let Some(item) = assigned.iter().find(|a| Path::new(&a.path) == path) {
            let inserted = format!("key: {}\norigin: sliced\n", item.key);
            let old = String::from_utf8(old.clone())?;
            let new = String::from_utf8(new.clone())?;
            assert_eq!(new.replacen(&inserted, "", 1), old, "{}", path.display());
            assert_ne!(new, old);
        } else {
            assert_eq!(old, new, "{} must be untouched", path.display());
            assert!(!touched.contains(path));
        }
    }
    Ok(())
}

// AC: TU-04.2
#[test]
fn crlf_files_get_crlf_lines() -> TestResult {
    let dir = work_copy("new-stories")?;
    let rel = format!("{SHOP}/epic-cart/tickets/story-new-z.md");
    let path = dir.path().join(&rel);
    let crlf = fs::read_to_string(&path)?.replace('\n', "\r\n");
    fs::write(&path, &crlf)?;
    keys::assign(dir.path(), None)?;
    let after = fs::read_to_string(&path)?;
    assert!(
        after.contains("key: ED-8\r\norigin: sliced\r\n---\r\n"),
        "{after:?}"
    );
    assert_eq!(
        after.replace("key: ED-8\r\norigin: sliced\r\n", ""),
        crlf,
        "only the two CRLF lines were added"
    );
    Ok(())
}

// AC: TU-04.2
#[test]
fn check_reports_no_missing_key_after_assign() -> TestResult {
    let dir = work_copy("new-stories")?;
    let missing = |root: &Path| -> Result<usize, Box<dyn std::error::Error>> {
        Ok(check(&read(root)?)
            .iter()
            .filter(|f| f.rule == Rule::MissingKey)
            .count())
    };
    assert_eq!(missing(dir.path())?, 2);
    keys::assign(dir.path(), None)?;
    assert_eq!(missing(dir.path())?, 0);
    Ok(())
}

// AC: TU-04.2
#[test]
fn epic_without_key_is_an_error() -> TestResult {
    let dir = work_copy("epic-without-key")?;
    let before = files_of(dir.path())?;
    let err = keys::assign(dir.path(), None)
        .err()
        .ok_or("assign must fail")?;
    assert!(
        matches!(&err, KeysError::EpicWithoutKey { epic } if epic == "epic-cart"),
        "{err}"
    );
    assert_eq!(files_of(dir.path())?, before, "nothing is written");
    Ok(())
}

// AC: TU-04.2
#[test]
fn highest_number_is_taken_across_the_whole_project() -> TestResult {
    // ED-20 sits in another epic, above anything in the slicing epic (ED-4).
    let dir = work_copy("other-epic-higher")?;
    let assigned = keys::assign(dir.path(), None)?;
    let keys: Vec<&str> = assigned.iter().map(|a| a.key.as_str()).collect();
    assert_eq!(keys, ["ED-21"]);
    Ok(())
}

// AC: TU-04.2
#[test]
fn epic_key_without_a_countable_number_is_an_error() -> TestResult {
    let dir = work_copy("bad-epic-key")?;
    let before = files_of(dir.path())?;
    let err = keys::assign(dir.path(), None)
        .err()
        .ok_or("assign must fail")?;
    assert!(
        matches!(&err, KeysError::BadEpicKey { epic, .. } if epic == "epic-cart"),
        "{err}"
    );
    assert_eq!(files_of(dir.path())?, before);
    Ok(())
}

const CART: &str = "components/app/initiative-shop/tickets/epic-cart";
const PAY_EPIC: &str = "components/app/initiative-shop/tickets/epic-pay/epic-pay.md";

/// The two-epics fixture with the epic-pay epic made a PO-style draft: no key, keyless story.
fn with_draft_epic() -> Result<tempfile::TempDir, Box<dyn std::error::Error>> {
    let dir = work_copy("two-epics")?;
    let path = dir.path().join(PAY_EPIC);
    let text = fs::read_to_string(&path)?.replace(
        "key: EN-2
",
        "",
    );
    fs::write(&path, text)?;
    Ok(dir)
}

// AC: TU-04.2
#[test]
fn scoped_assign_ignores_a_keyless_draft_epic_elsewhere() -> TestResult {
    let dir = with_draft_epic()?;
    let before = files_of(dir.path())?;
    let assigned = keys::assign(dir.path(), Some(CART))?;
    let keys: Vec<&str> = assigned.iter().map(|a| a.key.as_str()).collect();
    assert_eq!(keys, ["ED-5"]);
    let after = files_of(dir.path())?;
    for ((path, old), (_, new)) in before.iter().zip(&after) {
        if !path.starts_with(CART) {
            assert_eq!(old, new, "{} must be untouched", path.display());
        }
    }
    Ok(())
}

// AC: TU-04.2
#[test]
fn unscoped_assign_still_stops_at_a_keyless_epic() -> TestResult {
    let dir = with_draft_epic()?;
    let err = keys::assign(dir.path(), None)
        .err()
        .ok_or("assign must fail")?;
    assert!(
        matches!(&err, KeysError::EpicWithoutKey { epic } if epic == "epic-pay"),
        "{err}"
    );
    Ok(())
}

// AC: TU-04.2
#[test]
fn scoped_assign_to_an_unknown_epic_is_an_error() -> TestResult {
    let dir = work_copy("two-epics")?;
    let before = files_of(dir.path())?;
    let err = keys::assign(dir.path(), Some("components/app/nope"))
        .err()
        .ok_or("assign must fail")?;
    assert!(matches!(err, KeysError::EpicNotFound(_)), "{err}");
    assert_eq!(files_of(dir.path())?, before);
    Ok(())
}

// AC: TU-04.2
#[test]
fn a_story_already_saying_origin_sliced_gets_only_its_key() -> TestResult {
    let dir = work_copy("new-stories")?;
    let rel = format!("{SHOP}/epic-cart/tickets/story-new-z.md");
    let path = dir.path().join(&rel);
    let text = fs::read_to_string(&path)?;
    fs::write(
        &path,
        text.replacen(
            "covers: [\"R1\"]\n",
            "covers: [\"R1\"]\norigin: sliced\n",
            1,
        ),
    )?;
    keys::assign(dir.path(), None)?;
    let after = fs::read_to_string(&path)?;
    assert!(
        after.contains("covers: [\"R1\"]\norigin: sliced\nkey: ED-8\n---\n"),
        "{after}"
    );
    assert_eq!(after.matches("origin:").count(), 1, "{after}");
    let parse_errors = check(&read(dir.path())?)
        .iter()
        .filter(|f| f.rule == Rule::Parse)
        .count();
    assert_eq!(parse_errors, 0);
    Ok(())
}

// AC: TU-04.2
#[test]
fn a_story_with_another_origin_is_left_alone_and_check_reports_it() -> TestResult {
    // `origin` only knows `sliced`: another value makes the file unreadable, so the story is not
    // a new story to number (`loom plan check` reports the parse error) and its file is not touched.
    let dir = work_copy("new-stories")?;
    let rel = format!("{SHOP}/epic-cart/tickets/story-new-z.md");
    let path = dir.path().join(&rel);
    let text = fs::read_to_string(&path)?;
    let edited = text.replacen(
        "covers: [\"R1\"]
",
        "covers: [\"R1\"]
origin: manual
",
        1,
    );
    fs::write(&path, &edited)?;
    keys::assign(dir.path(), None)?;
    assert_eq!(fs::read_to_string(&path)?, edited);
    assert!(
        check(&read(dir.path())?)
            .iter()
            .any(|f| f.rule == Rule::Parse)
    );
    Ok(())
}

const NEW_A: &str = "components/app/initiative-shop/tickets/epic-cart/tickets/story-new-a.md";
const NEW_Z: &str = "components/app/initiative-shop/tickets/epic-cart/tickets/story-new-z.md";

// AC: TU-04.2
#[test]
fn assign_only_leaves_keyless_stories_outside_the_set_untouched() -> TestResult {
    let all = work_copy("new-stories")?;
    let first = keys::assign(all.path(), None)?
        .into_iter()
        .next()
        .ok_or("nothing assigned")?;
    let dir = work_copy("new-stories")?;
    let before = files_of(dir.path())?;
    let only = BTreeSet::from([NEW_Z.to_owned()]);
    let assigned = keys::assign_only(dir.path(), None, &only)?;
    assert_eq!(assigned.len(), 1);
    assert_eq!(assigned[0].path, NEW_Z);
    // Numbering counts the whole project: z takes the first free number, as the first new story would unrestricted.
    assert_eq!(assigned[0].key, first.key);
    let a = Path::new(NEW_A);
    let z = Path::new(NEW_Z);
    for ((path, old), (_, new)) in before.iter().zip(files_of(dir.path())?.iter()) {
        let path = path.to_string_lossy().replace('\\', "/");
        if Path::new(&path) == a {
            assert_eq!(old, new, "{path} must be untouched");
        }
        if Path::new(&path) == z {
            let text = String::from_utf8(new.clone())?;
            assert!(
                text.contains(&format!("key: {}", first.key)) && text.contains("origin: sliced"),
                "{text}"
            );
        }
    }
    Ok(())
}
