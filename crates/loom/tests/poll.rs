//! Behaviour of the planning poller against a real git remote, and of the facts gathered from
//! its poll against a throwaway PostgreSQL (spec P05 R-q, R-o, R-d).

mod common;
#[path = "poll/gather.rs"]
mod gather;
#[path = "common/planning.rs"]
mod planning;

use common::{TestError, git};
use loom::poll::{PlanningError, Poll, PollConfig, PollError, Poller, clone_path};
use loom_core::reconcile::Mark;
use loom_core::state::ItemKind;
use planning::{ADD, CLEAR, EPIC, EPIC_DIR, Planning, REMOVE, WISHLIST};

type TestResult = Result<(), TestError>;

/// The epic's `tickets.toml` with the entry of its first story.
const ENTRY: &str = "[[entry]]
id = 1
type = \"story\"
title = \"Add an item\"
covers = [\"R1\"]
key = \"SH-2\"
";

fn poller(world: &Planning) -> Poller {
    Poller::new(PollConfig {
        project: "shop".into(),
        remote: world.remote(),
        branch: "main".into(),
        clone: clone_path(world.data()),
    })
}

/// The planned item with this key. A macro, so that the `expect` sits in the test.
macro_rules! find {
    ($poll:expr, $key:expr) => {
        $poll
            .items
            .iter()
            .find(|p| p.item.key == $key)
            .expect("the item is in the poll")
    };
}

fn keys(poll: &Poll) -> Vec<&str> {
    let mut keys: Vec<&str> = poll.items.iter().map(|p| p.item.key.as_str()).collect();
    keys.sort_unstable();
    keys
}

#[tokio::test]
async fn the_poller_clones_the_planning_repo_into_its_own_directory_and_reads_it() -> TestResult {
    let world = Planning::new()?;
    let poll = poller(&world).poll().await?;
    let clone = clone_path(world.data());
    assert!(clone.join(".git").exists());
    assert_eq!(clone, world.data().join("planning"));
    assert_eq!(poll.head, git(&clone, &["rev-parse", "HEAD"])?);
    assert_eq!(keys(&poll), ["SH-1", "SH-2", "SH-3", "SH-4", "SH-5"]);
    assert!(poll.skipped.is_empty(), "{:#?}", poll.skipped);

    let epic = find!(&poll, "SH-1");
    assert_eq!(epic.item.kind, ItemKind::Epic);
    assert_eq!(
        (epic.item.project.as_str(), epic.item.component.as_str()),
        ("shop", "web")
    );
    assert_eq!((epic.item.epic.as_deref(), epic.mark), (None, Mark::Ready));
    let story = find!(&poll, "SH-2");
    assert_eq!(story.item.kind, ItemKind::Story);
    assert_eq!(story.item.epic.as_deref(), Some("SH-1"));
    let backlog = find!(&poll, "SH-5");
    assert_eq!(backlog.item.epic, None);
    assert!(!backlog.compliance);
    assert_eq!(backlog.hash.len(), 64);
    Ok(())
}

#[tokio::test]
async fn a_clone_a_kill_left_half_made_is_cloned_again() -> TestResult {
    let world = Planning::new()?;
    let clone = clone_path(world.data());
    // A `git clone` killed half-way: a `.git` that does not open.
    std::fs::create_dir_all(clone.join(".git"))?;
    std::fs::write(clone.join(".git/HEAD"), "not a ref")?;

    let poll = poller(&world).poll().await?;

    assert_eq!(poll.head, git(&clone, &["rev-parse", "HEAD"])?);
    assert_eq!(keys(&poll), ["SH-1", "SH-2", "SH-3", "SH-4", "SH-5"]);
    Ok(())
}

// A git killed in the middle of a poll leaves its locks; the next server polls all the same.
#[tokio::test]
async fn locks_a_killed_git_left_do_not_stop_the_first_poll() -> TestResult {
    let world = Planning::new()?;
    poller(&world).poll().await?;
    let clone = clone_path(world.data());
    for lock in [".git/index.lock", ".git/refs/remotes/origin/main.lock"] {
        std::fs::write(clone.join(lock), "")?;
    }
    let text = world
        .read(WISHLIST)?
        .replace("Keep a wishlist", "Keep wishlists");
    world.write(WISHLIST, &text)?;
    let commit = world.push("docs: rename the wishlist story")?;

    let poll = poller(&world).poll().await?;

    assert_eq!(poll.head, commit);
    Ok(())
}

#[tokio::test]
async fn a_second_poll_fetches_what_jann_pushed() -> TestResult {
    let world = Planning::new()?;
    let poller = poller(&world);
    let before = poller.poll().await?;
    let text = world
        .read(WISHLIST)?
        .replace("Keep a wishlist", "Keep wishlists");
    world.write(WISHLIST, &text)?;
    let commit = world.push("docs: rename the wishlist story")?;
    let after = poller.poll().await?;
    assert_eq!(after.head, commit);
    assert_ne!(after.head, before.head);
    // Only the story that changed has another hash.
    for key in ["SH-1", "SH-2", "SH-3", "SH-4"] {
        assert_eq!(find!(&before, key).hash, find!(&after, key).hash, "{key}");
    }
    assert_ne!(find!(&before, "SH-5").hash, find!(&after, "SH-5").hash);
    Ok(())
}

#[tokio::test]
async fn an_epics_hash_covers_its_file_and_the_set_of_its_story_files() -> TestResult {
    let world = Planning::new()?;
    let poller = poller(&world);
    let base = poller.poll().await?;

    // A new story file changes the epic, and no other item.
    let story = world.read(CLEAR)?;
    let added = format!("{EPIC_DIR}/tickets/story-empty.md");
    world.write(
        &added,
        &story
            .replace("SH-4", "SH-9")
            .replace("id: 3", "id: 4")
            .replace("Clear the cart", "Empty the cart"),
    )?;
    world.push("docs: a new story")?;
    let with_story = poller.poll().await?;
    assert_eq!(
        keys(&with_story),
        ["SH-1", "SH-2", "SH-3", "SH-4", "SH-5", "SH-9"]
    );
    assert_ne!(find!(&base, "SH-1").hash, find!(&with_story, "SH-1").hash);
    assert_eq!(find!(&base, "SH-2").hash, find!(&with_story, "SH-2").hash);

    // Taking it away again gives the first hash back: the set counts, not the history.
    world.remove(&added)?;
    world.push("docs: drop the new story")?;
    let without = poller.poll().await?;
    assert_eq!(find!(&base, "SH-1").hash, find!(&without, "SH-1").hash);

    // Its own file counts.
    let text = world
        .read(EPIC)?
        .replace("A shopper adds items", "A shopper puts items");
    world.write(EPIC, &text)?;
    world.push("docs: reword the epic")?;
    let reworded = poller.poll().await?;
    assert_ne!(find!(&base, "SH-1").hash, find!(&reworded, "SH-1").hash);
    // A story's text is the story's content, not the epic's: the epic covers the set of its
    // stories, so rewording one sends no active epic back to intake (R-q).
    let text = world.read(ADD)?.replace("Add an item", "Put an item");
    world.write(ADD, &text)?;
    world.push("docs: reword a story")?;
    let story_changed = poller.poll().await?;
    assert_eq!(
        find!(&reworded, "SH-1").hash,
        find!(&story_changed, "SH-1").hash
    );
    assert_ne!(
        find!(&reworded, "SH-2").hash,
        find!(&story_changed, "SH-2").hash
    );
    assert_eq!(
        find!(&reworded, "SH-3").hash,
        find!(&story_changed, "SH-3").hash
    );
    Ok(())
}

#[tokio::test]
async fn an_epics_hash_covers_its_tickets_toml() -> TestResult {
    let world = Planning::new()?;
    let poller = poller(&world);
    let base = poller.poll().await?;
    let toml = format!("{EPIC_DIR}/tickets/tickets.toml");
    world.write(&toml, ENTRY)?;
    world.push("docs: list a story")?;
    let listed = poller.poll().await?;
    assert!(listed.skipped.is_empty(), "{:#?}", listed.skipped);
    assert_ne!(find!(&base, "SH-1").hash, find!(&listed, "SH-1").hash);
    world.write(&toml, &format!("{ENTRY}loom = \"ready\"\n"))?;
    world.push("docs: edit the list")?;
    let edited = poller.poll().await?;
    assert_ne!(find!(&listed, "SH-1").hash, find!(&edited, "SH-1").hash);
    Ok(())
}

#[tokio::test]
async fn the_commits_that_change_an_epic_are_its_files_and_its_set_of_stories() -> TestResult {
    let world = Planning::new()?;
    let poller = poller(&world);
    let seed = poller.poll().await?.head.clone();
    // A change elsewhere, and a story's text: neither is the epic's content (R-q).
    let text = world
        .read(WISHLIST)?
        .replace("Keep a wishlist", "Keep wishlists");
    world.write(WISHLIST, &text)?;
    world.push("docs: backlog")?;
    let text = world.read(ADD)?.replace("Add an item", "Put an item");
    world.write(ADD, &text)?;
    world.push("docs: reword a story")?;
    let head = poller.poll().await?.head.clone();
    assert_eq!(
        poller.content_changes(&seed, &head, EPIC_DIR).await?,
        Vec::<String>::new()
    );
    // The epic's own file, and a story added to it, are.
    let text = world
        .read(EPIC)?
        .replace("A shopper adds items", "A shopper puts items");
    world.write(EPIC, &text)?;
    let reworded = world.push("docs: reword the epic")?;
    let story = world.read(CLEAR)?;
    world.write(
        &format!("{EPIC_DIR}/tickets/story-empty.md"),
        &story.replace("SH-4", "SH-9").replace("id: 3", "id: 4"),
    )?;
    let added = world.push("docs: a new story")?;
    let head = poller.poll().await?.head.clone();
    assert_eq!(
        poller.content_changes(&seed, &head, EPIC_DIR).await?,
        [added, reworded]
    );
    assert!(poller.holds(&head, &seed).await?);
    assert!(!poller.holds(&seed, &head).await?);
    Ok(())
}

#[tokio::test]
async fn a_story_that_does_not_parse_is_left_out_and_the_rest_is_kept() -> TestResult {
    let world = Planning::new()?;
    let text = world.read(REMOVE)?.replace("type: story", "type: [story");
    world.write(REMOVE, &text)?;
    world.push("docs: break a story")?;
    let poll = poller(&world).poll().await?;
    assert_eq!(keys(&poll), ["SH-1", "SH-2", "SH-4", "SH-5"]);
    assert_eq!(poll.skipped.len(), 1, "{:#?}", poll.skipped);
    let skipped = &poll.skipped[0];
    assert_eq!(
        (skipped.key.as_deref(), skipped.path.as_str()),
        (None, REMOVE)
    );
    assert!(skipped.reason.contains("parse"), "{}", skipped.reason);
    Ok(())
}

#[tokio::test]
async fn an_item_with_a_check_error_is_left_out_with_its_rule_and_nothing_else_is() -> TestResult {
    let world = Planning::new()?;
    // Two stories with one key: `duplicate-id` is an error on both files.
    let text = world.read(CLEAR)?.replace("SH-4", "SH-2");
    world.write(CLEAR, &text)?;
    world.push("docs: a duplicate key")?;
    let poll = poller(&world).poll().await?;
    assert_eq!(keys(&poll), ["SH-1", "SH-3", "SH-5"]);
    assert_eq!(poll.skipped.len(), 2, "{:#?}", poll.skipped);
    assert!(
        poll.skipped
            .iter()
            .all(|s| s.key.as_deref() == Some("SH-2"))
    );
    let reasons: Vec<&str> = poll.skipped.iter().map(|s| s.reason.as_str()).collect();
    assert!(
        reasons.iter().any(|r| r.contains("duplicate-id")),
        "{reasons:?}"
    );
    assert!(
        reasons.iter().any(|r| r.contains("same key")),
        "{reasons:?}"
    );
    Ok(())
}

#[tokio::test]
async fn an_epic_that_does_not_parse_is_left_out_with_its_stories() -> TestResult {
    let world = Planning::new()?;
    let text = world.read(EPIC)?.replace("type: epic", "type: [epic");
    world.write(EPIC, &text)?;
    world.push("docs: break the epic")?;
    let poll = poller(&world).poll().await?;
    // The backlog story is not the epic's: it stays.
    assert_eq!(keys(&poll), ["SH-5"]);
    assert!(
        poll.skipped.iter().any(|s| s.path.ends_with("epic-cart")),
        "{:#?}",
        poll.skipped
    );
    let mut left_out: Vec<_> = poll
        .skipped
        .iter()
        .filter_map(|s| s.key.as_deref())
        .collect();
    left_out.sort_unstable();
    assert_eq!(left_out, ["SH-2", "SH-3", "SH-4"], "{:#?}", poll.skipped);
    Ok(())
}

#[tokio::test]
async fn a_story_with_origin_compliance_and_the_component_slicing_are_read() -> TestResult {
    let world = Planning::new()?;
    let text = world
        .read(WISHLIST)?
        .replace("loom: ready", "loom: ready\norigin: compliance");
    world.write(WISHLIST, &text)?;
    let component = "components/web/component.toml";
    world.write(
        component,
        &format!("{}slicing = \"review\"\n", world.read(component)?),
    )?;
    world.push("docs: compliance and review")?;
    let poll = poller(&world).poll().await?;
    assert!(find!(&poll, "SH-5").compliance);
    assert!(!find!(&poll, "SH-2").compliance);
    assert_eq!(
        find!(&poll, "SH-1").slicing,
        loom_core::reconcile::SlicingMode::Review
    );
    Ok(())
}

#[tokio::test]
async fn paused_and_dropped_items_are_marked() -> TestResult {
    let world = Planning::new()?;
    let text = world.read(REMOVE)?.replace("loom: ready", "loom: paused");
    world.write(REMOVE, &text)?;
    let text = world.read(CLEAR)?.replace("loom: ready", "status: dropped");
    world.write(CLEAR, &text)?;
    let text = world.read(WISHLIST)?.replace("loom: ready\n", "");
    world.write(WISHLIST, &text)?;
    world.push("docs: marks")?;
    let poll = poller(&world).poll().await?;
    assert_eq!(find!(&poll, "SH-3").mark, Mark::Paused);
    assert_eq!(find!(&poll, "SH-4").mark, Mark::Dropped);
    assert_eq!(find!(&poll, "SH-5").mark, Mark::Paused);
    assert_eq!(find!(&poll, "SH-2").mark, Mark::Ready);
    Ok(())
}

// P01 §5.4: a ready epic makes its unmarked stories ready; a story's own mark wins.
#[tokio::test]
async fn a_story_without_a_mark_is_ready_in_a_ready_epic_only() -> TestResult {
    let world = Planning::new()?;
    let unmarked = world.read(ADD)?.replace(
        "loom: ready
",
        "",
    );
    assert!(!unmarked.contains("loom:"));
    world.write(ADD, &unmarked)?;
    let paused = world.read(REMOVE)?.replace("loom: ready", "loom: paused");
    world.write(REMOVE, &paused)?;
    let dropped = world.read(CLEAR)?.replace("loom: ready", "status: dropped");
    world.write(CLEAR, &dropped)?;
    world.push("docs: marks")?;
    let poller = poller(&world);
    let poll = poller.poll().await?;
    assert_eq!(find!(&poll, "SH-2").mark, Mark::Ready);
    assert_eq!(find!(&poll, "SH-3").mark, Mark::Paused);
    assert_eq!(find!(&poll, "SH-4").mark, Mark::Dropped);

    let epic = world.read(EPIC)?.replace("loom: ready", "loom: paused");
    world.write(EPIC, &epic)?;
    world.push("docs: pause the epic")?;
    let poll = poller.poll().await?;
    assert_eq!(find!(&poll, "SH-2").mark, Mark::Paused);
    Ok(())
}

#[tokio::test]
async fn an_epic_knows_that_a_story_of_it_was_left_out() -> TestResult {
    let world = Planning::new()?;
    let poller = poller(&world);
    assert!(!find!(&poller.poll().await?, "SH-1").stories_left_out);

    // A story file that does not read at all: no item comes of it.
    let good = world.read(CLEAR)?;
    world.write(
        CLEAR,
        "---
type: [
---
",
    )?;
    world.push("docs: break a story")?;
    assert!(find!(&poller.poll().await?, "SH-1").stories_left_out);

    // A story without its key.
    world.write(
        CLEAR,
        &good.replace(
            "key: SH-4
",
            "",
        ),
    )?;
    world.push("docs: no key")?;
    let poll = poller.poll().await?;
    assert!(find!(&poll, "SH-1").stories_left_out);
    assert!(!find!(&poll, "SH-2").stories_left_out);
    Ok(())
}

#[tokio::test]
async fn a_story_waits_for_what_the_dependency_graph_says() -> TestResult {
    let world = Planning::new()?;
    let text = world.read(CLEAR)?.replace(
        "loom: ready",
        "loom: ready\nafter: [story-add, story-remove]",
    );
    world.write(CLEAR, &text)?;
    world.push("docs: dependencies")?;
    let poll = poller(&world).poll().await?;
    assert_eq!(find!(&poll, "SH-4").waits_for, ["SH-2", "SH-3"]);
    assert_eq!(find!(&poll, "SH-2").waits_for, Vec::<String>::new());
    Ok(())
}

#[tokio::test]
async fn two_polls_at_once_share_the_clone_without_trouble() -> TestResult {
    let world = Planning::new()?;
    let poller = poller(&world);
    let (a, b) = tokio::join!(poller.poll(), poller.poll());
    assert_eq!(a?.head, b?.head);
    Ok(())
}

#[tokio::test]
async fn a_remote_that_is_not_there_is_a_git_error_and_a_repo_without_loom_toml_a_read_error()
-> TestResult {
    let world = Planning::new()?;
    let gone = Poller::new(PollConfig {
        project: "shop".into(),
        remote: world.remote().replace("remote.git", "nowhere.git"),
        branch: "main".into(),
        clone: clone_path(world.data()),
    });
    assert!(matches!(gone.poll().await, Err(PollError::Git(_))));

    world.remove("loom.toml")?;
    world.push("docs: no loom.toml")?;
    let err = poller(&world).poll().await.unwrap_err();
    assert!(matches!(err, PollError::Read(_)), "{err:?}");
    Ok(())
}

#[tokio::test]
async fn a_component_that_does_not_read_leaves_out_its_items_and_a_story_without_a_key_is_noted()
-> TestResult {
    let world = Planning::new()?;
    let text = world.read(CLEAR)?.replace("key: SH-4\n", "");
    world.write(CLEAR, &text)?;
    world.push("docs: a story without a key")?;
    let poll = poller(&world).poll().await?;
    assert_eq!(keys(&poll), ["SH-1", "SH-2", "SH-3", "SH-5"]);
    assert_eq!(poll.skipped.len(), 1, "{:#?}", poll.skipped);
    assert_eq!(poll.skipped[0].key, None);

    world.write("components/web/component.toml", "format = 1\n[component]\n")?;
    world.push("docs: break the component")?;
    let poll = poller(&world).poll().await?;
    assert_eq!(keys(&poll), Vec::<&str>::new());
    assert!(
        poll.skipped
            .iter()
            .any(|s| s.reason.contains("component.toml")),
        "{:#?}",
        poll.skipped
    );
    Ok(())
}

// The poll reads the branch, whatever tag is named as git names the branch's copy.
#[tokio::test]
async fn a_tag_named_as_the_branch_does_not_change_what_is_read() -> TestResult {
    let world = Planning::new()?;
    let poller = poller(&world);
    let first = poller.poll().await?.head.clone();
    git(
        std::path::Path::new(&world.remote()),
        &["tag", "origin/main", &first],
    )?;
    let text = world.read(WISHLIST)?;
    world.write(WISHLIST, &format!("{text}\nMore.\n"))?;
    let second = world.push("docs: more")?;
    assert_eq!(poller.poll().await?.head, second);
    Ok(())
}

// Nobody sees the clone half at one commit and half at another: a poll waits for who reads it, and
// who reads it waits for the poll.
#[tokio::test(flavor = "multi_thread")]
async fn the_clone_does_not_change_under_a_reader() -> TestResult {
    let world = Planning::new()?;
    let poller = std::sync::Arc::new(poller(&world));
    let before = poller.planning().read().await;
    assert!(
        matches!(before, Err(PlanningError::NotWhole)),
        "nothing was polled yet: {before:?}"
    );
    poller.poll().await?;
    let old = world.read(WISHLIST)?;
    world.write(WISHLIST, &format!("{old}\nMore.\n"))?;
    world.push("docs: more")?;

    let (reading, seen) = std::sync::mpsc::channel();
    let planning = poller.planning();
    let reader = tokio::spawn(async move {
        planning
            .with(move |clone| {
                let first = std::fs::read_to_string(clone.join(WISHLIST));
                let told = reading.send(()).is_ok();
                // Long enough for the poll to fetch and reset, if nothing held it.
                std::thread::sleep(std::time::Duration::from_secs(2));
                let second = std::fs::read_to_string(clone.join(WISHLIST));
                (told, first.ok(), second.ok())
            })
            .await
    });
    tokio::task::spawn_blocking(move || seen.recv()).await??;
    poller.poll().await?;

    let (_, first, second) = reader.await??;
    assert_eq!(first.as_deref(), Some(old.as_str()));
    assert_eq!(first, second, "the poll reset the clone under its reader");
    let now = poller
        .planning()
        .with(|clone| std::fs::read_to_string(clone.join(WISHLIST)))
        .await??;
    assert!(now.contains("More."), "{now}");

    // A remote that is down keeps nobody from the commit the clone is at.
    std::fs::remove_dir_all(world.remote())?;
    assert!(poller.poll().await.is_err());
    poller.planning().read().await?;
    Ok(())
}

/// The initiative's folder in the planning fixture.
const INITIATIVE: &str = "components/web/initiative-shop";

// An epic is Loom's to run wherever its initiative stands in the tree.
#[tokio::test]
async fn the_epics_of_a_child_initiative_are_items_too() -> TestResult {
    let world = Planning::new()?;
    let table = format!("{INITIATIVE}/tickets/tickets.toml");
    let row = "\n[[initiative]]\nid = 9\nslug = \"initiative-gifts\"\ntitle = \"Gifts\"\n";
    world.write(&table, &format!("{}{row}", world.read(&table)?))?;
    let child = "components/web/initiative-gifts";
    let text = world
        .read(&format!("{INITIATIVE}/initiative-shop.md"))?
        .replace(
            "title: \"Shop\"",
            "title: \"Gifts\"\nparent: initiative-shop",
        );
    world.write(&format!("{child}/initiative-gifts.md"), &text)?;
    let epic = world
        .read(EPIC)?
        .replace("key: SH-1", "key: SH-20")
        .replace("parent: initiative-shop", "parent: initiative-gifts")
        .replace("\"Cart\"", "\"Wrapping\"");
    world.write(
        &format!("{child}/tickets/epic-wrapping/epic-wrapping.md"),
        &epic,
    )?;
    world.write(
        &format!("{child}/tickets/tickets.toml"),
        "[[epic]]\nid = 1\nslug = \"epic-wrapping\"\ntitle = \"Wrapping\"\ncovers = [\"R1\"]\n",
    )?;
    world.push("docs: a child initiative")?;

    let poll = poller(&world).poll().await?;

    assert_eq!(
        keys(&poll),
        ["SH-1", "SH-2", "SH-20", "SH-3", "SH-4", "SH-5"],
        "{:#?}",
        poll.skipped
    );
    assert_eq!(find!(&poll, "SH-20").mark, Mark::Ready);
    Ok(())
}

// A story that `tickets.toml` lists as not ready and nobody has written yet is told, and is no
// error: its epic is not held back for it. An error in the table itself leaves out the epic with all
// its stories.
#[tokio::test]
async fn a_listed_story_without_a_file_is_told_and_a_broken_table_leaves_out_its_epic() -> TestResult
{
    let world = Planning::new()?;
    let poller = poller(&world);
    let table = format!("{EPIC_DIR}/tickets/tickets.toml");
    let entry = "\n[[entry]]\nid = 9\ntype = \"story\"\ntitle = \"Later\"\ncovers = [\"R1\"]\n\
                 key = \"SH-9\"\nloom = \"paused\"\n";
    world.write(&table, &format!("{ENTRY}{entry}"))?;
    world.push("docs: a story to write")?;

    let poll = poller.poll().await?;

    let later = poll
        .skipped
        .iter()
        .find(|s| s.key.as_deref() == Some("SH-9"))
        .ok_or("the story is not told")?;
    assert_eq!(
        later.reason, "it has no story file yet",
        "{:#?}",
        poll.skipped
    );
    assert!(!later.error);
    assert!(!find!(&poll, "SH-1").stories_left_out);

    world.write(&table, &format!("{ENTRY}{entry}{entry}"))?;
    world.push("docs: the entry twice")?;
    let poll = poller.poll().await?;
    assert_eq!(keys(&poll), ["SH-5"], "{:#?}", poll.items);
    let epic = poll
        .skipped
        .iter()
        .find(|s| s.key.as_deref() == Some("SH-1"))
        .ok_or("the epic is not told")?;
    assert!(epic.reason.contains("duplicate-id"), "{}", epic.reason);
    assert!(epic.error);
    Ok(())
}

// A rebase copies the commits of a pull request: they are found by their patches, also when the
// pull request's branch is gone and only its head is left on the remote, as GitHub keeps it. A head
// that nobody has any more brings nothing, and no error: one intake too many, no lost change.
// AC: TU-05.6
#[tokio::test]
async fn the_commits_of_a_rebased_pull_request_are_found_without_its_branch() -> TestResult {
    let world = Planning::new()?;
    let poller = poller(&world);
    let base = poller.poll().await?.head.clone();
    let mut copies = Vec::new();
    for name in ["one", "two"] {
        let path = format!("{EPIC_DIR}/tickets/story-{name}.md");
        world.write(
            &path,
            &format!("---\ntype: story\ntitle: \"{name}\"\n---\n"),
        )?;
        copies.push(world.push(&format!("docs: {name}"))?);
    }
    let remote = std::path::PathBuf::from(world.remote());
    let mut head = base;
    for copy in &copies {
        let tree = format!("{copy}^{{tree}}");
        head = git(
            &remote,
            &[
                "-c",
                "user.name=slicer",
                "-c",
                "user.email=slicer@example.test",
                "commit-tree",
                &tree,
                "-p",
                &head,
                "-m",
                "as it was",
            ],
        )?;
    }
    git(&remote, &["update-ref", "refs/pull/7/head", &head])?;
    git(
        &remote,
        &["config", "uploadpack.allowAnySHA1InWant", "true"],
    )?;
    poller.poll().await?;

    let (first, merge) = (&copies[0], &copies[1]);
    assert_eq!(poller.merged_commits(merge, &head).await?, [first.as_str()]);
    let nowhere = "0123456789012345678901234567890123456789";
    let none = poller.merged_commits(merge, nowhere).await?;
    assert_eq!(none, Vec::<String>::new());
    Ok(())
}
