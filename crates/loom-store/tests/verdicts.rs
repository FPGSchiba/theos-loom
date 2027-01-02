//! Behaviour of the persisted decider verdicts against a throwaway PostgreSQL.

use loom_core::decider::{IntakeVerdict, SlicingVerdict};
use loom_core::state::ItemKind;
use loom_store::StoreError;
use loom_store::testing::TestDb;
use loom_store::verdicts::VerdictStore;

const PROJECT: &str = "theos";
const REPO: &str = "jann/planning";

#[tokio::test]
async fn an_intake_verdict_belongs_to_the_content_it_judged() {
    let db = TestDb::create().await.unwrap();
    let store = VerdictStore::new(db.pool().clone());
    let none = store
        .intake(PROJECT, ItemKind::Epic, "E-1", "h1")
        .await
        .unwrap();
    assert_eq!(none, None);
    let questions = IntakeVerdict::Questions {
        questions: vec!["which currency?".into()],
    };
    store
        .record_intake(PROJECT, ItemKind::Epic, "E-1", "h1", "c1", &questions)
        .await
        .unwrap();
    let got = store
        .intake(PROJECT, ItemKind::Epic, "E-1", "h1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(got.verdict, questions);
    assert_eq!(got.commit.as_deref(), Some("c1"));
    // Other content, other kind, other key, other project: no verdict.
    for (kind, key, hash) in [
        (ItemKind::Epic, "E-1", "h2"),
        (ItemKind::Story, "E-1", "h1"),
        (ItemKind::Epic, "E-2", "h1"),
    ] {
        assert_eq!(store.intake(PROJECT, kind, key, hash).await.unwrap(), None);
    }
    assert_eq!(
        store
            .intake("other", ItemKind::Epic, "E-1", "h1")
            .await
            .unwrap(),
        None
    );
    db.drop_db().await.unwrap();
}

#[tokio::test]
async fn recording_again_replaces_the_verdict_and_renews_its_time() {
    let db = TestDb::create().await.unwrap();
    let store = VerdictStore::new(db.pool().clone());
    store
        .record_intake(
            PROJECT,
            ItemKind::Story,
            "S-1",
            "h",
            "c1",
            &IntakeVerdict::Escalated {
                reason: "unclear".into(),
            },
        )
        .await
        .unwrap();
    let first = store
        .intake(PROJECT, ItemKind::Story, "S-1", "h")
        .await
        .unwrap()
        .unwrap();
    store
        .record_intake(
            PROJECT,
            ItemKind::Story,
            "S-1",
            "h",
            "c2",
            &IntakeVerdict::AcceptedWithNotes {
                notes: "mind the cart".into(),
            },
        )
        .await
        .unwrap();
    let second = store
        .intake(PROJECT, ItemKind::Story, "S-1", "h")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        second.verdict,
        IntakeVerdict::AcceptedWithNotes {
            notes: "mind the cart".into()
        }
    );
    assert_eq!(second.commit.as_deref(), Some("c2"));
    assert!(second.at >= first.at);
    db.drop_db().await.unwrap();
}

#[tokio::test]
async fn a_slicing_verdict_and_its_merge_commit_round_trip() {
    let db = TestDb::create().await.unwrap();
    let store = VerdictStore::new(db.pool().clone());
    assert_eq!(store.slicing(REPO, 7).await.unwrap(), None);
    store
        .record_slicing(REPO, 7, &SlicingVerdict::Approved)
        .await
        .unwrap();
    let stored = store.slicing(REPO, 7).await.unwrap().unwrap();
    assert_eq!(stored.verdict, SlicingVerdict::Approved);
    assert_eq!(stored.merge_commit(), None);
    assert_eq!(store.slicing_merges(REPO).await.unwrap().len(), 0);

    store.record_slicing_merge(REPO, 7, "abc123").await.unwrap();
    // A later verdict on the same pull request keeps the merge commit.
    store
        .record_slicing(
            REPO,
            7,
            &SlicingVerdict::Returned {
                reasons: vec!["too big".into()],
            },
        )
        .await
        .unwrap();
    let stored = store.slicing(REPO, 7).await.unwrap().unwrap();
    assert_eq!(stored.merge_commit(), Some("abc123"));
    store
        .record_slicing(REPO, 8, &SlicingVerdict::Approved)
        .await
        .unwrap();
    store.record_slicing_merge(REPO, 8, "def456").await.unwrap();
    assert_eq!(
        store.slicing_merges(REPO).await.unwrap(),
        vec!["abc123", "def456"]
    );
    assert_eq!(store.slicing_merges("other/repo").await.unwrap().len(), 0);
    db.drop_db().await.unwrap();
}

#[tokio::test]
async fn a_merge_can_leave_several_commits_in_the_order_they_were_recorded() {
    let db = TestDb::create().await.unwrap();
    let store = VerdictStore::new(db.pool().clone());
    store
        .record_slicing(REPO, 9, &SlicingVerdict::Approved)
        .await
        .unwrap();
    store.record_slicing_merge(REPO, 9, "merge").await.unwrap();
    store.record_slicing_merge(REPO, 9, "head").await.unwrap();
    // The same commit twice is recorded once.
    store.record_slicing_merge(REPO, 9, "head").await.unwrap();
    let stored = store.slicing(REPO, 9).await.unwrap().unwrap();
    assert_eq!(stored.commits, ["merge", "head"]);
    assert_eq!(stored.merge_commit(), Some("head"));
    assert_eq!(store.slicing_merges(REPO).await.unwrap(), ["merge", "head"]);
    db.drop_db().await.unwrap();
}

#[tokio::test]
async fn a_merge_without_a_verdict_is_refused() {
    let db = TestDb::create().await.unwrap();
    let store = VerdictStore::new(db.pool().clone());
    let err = store
        .record_slicing_merge(REPO, 3, "abc")
        .await
        .unwrap_err();
    assert!(matches!(err, StoreError::Corrupt { .. }), "{err:?}");
    db.drop_db().await.unwrap();
}

#[tokio::test]
async fn a_pull_request_number_beyond_bigint_is_refused() {
    let db = TestDb::create().await.unwrap();
    let store = VerdictStore::new(db.pool().clone());
    let err = store
        .record_slicing(REPO, u64::MAX, &SlicingVerdict::Approved)
        .await
        .unwrap_err();
    assert!(matches!(err, StoreError::Corrupt { .. }), "{err:?}");
    db.drop_db().await.unwrap();
}
