//! `StoreRunLookup` against a throwaway PostgreSQL.

use loom::run_lookup::StoreRunLookup;
use loom_core::kit::{BRIEF_FORMAT, Brief, PLAN_ROOT, Role};
use loom_core::run::RunId;
use loom_core::state::{ItemKind, ItemRef};
use loom_gate::ports::RunLookup;
use loom_gate::repo::RepoId;
use loom_store::runs::{NewRun, RunInputs, RunRepo, RunStore};
use loom_store::testing::TestDb;

type Res<T> = Result<T, Box<dyn std::error::Error>>;

fn story() -> ItemRef {
    ItemRef {
        project: "theos".into(),
        kind: ItemKind::Story,
        key: "ED-1".into(),
        component: "core".into(),
        epic: None,
    }
}

fn run(role: Role) -> NewRun {
    let id = RunId::new();
    NewRun {
        id,
        item: story(),
        role,
        attempt: 1,
        kit_ref: "v1".into(),
        kit_version: "1".into(),
        branch: "b".into(),
        base_commit: "c".into(),
        inputs: RunInputs {
            prompt: String::new(),
            brief: Brief {
                format: BRIEF_FORMAT,
                role,
                run_id: id,
                story_runs: vec![id],
                plan_root: PLAN_ROOT.into(),
                story: None,
                design_path: None,
                plan_path: None,
                output_dir: None,
                epic: None,
                decider_tool: "t".into(),
            },
            repo: RunRepo {
                url: "https://example.test/o/r".into(),
                slug: "o/r".into(),
                default_branch: "main".into(),
            },
            mounts: vec![],
            plan_files: Vec::new(),
        },
    }
}

#[tokio::test]
async fn a_pr_maps_to_its_story_and_every_run_of_it() -> Res<()> {
    let db = TestDb::create().await?;
    let store = RunStore::new(db.pool().clone());
    let refiner = run(Role::Refiner);
    let implementer = run(Role::Implementer);
    store.start(&refiner).await?;
    store.start(&implementer).await?;
    store.pr("o/n", 5, &story(), implementer.id).await?;
    let lookup = StoreRunLookup::new(store);
    let repo: RepoId = "o/n".parse()?;
    let record = lookup.run_for_pr(&repo, 5).await?.ok_or("no record")?;
    assert_eq!(record.story, "ED-1");
    assert_eq!(record.runs, vec![refiner.id, implementer.id]);
    assert_eq!(lookup.run_for_pr(&repo, 6).await?, None);
    db.drop_db().await?;
    Ok(())
}

#[tokio::test]
async fn an_unreachable_store_is_unavailable() -> Res<()> {
    let db = TestDb::create().await?;
    let pool = db.pool().clone();
    let lookup = StoreRunLookup::new(RunStore::new(pool.clone()));
    pool.close().await;
    let repo: RepoId = "o/n".parse()?;
    let err = lookup.run_for_pr(&repo, 5).await.expect_err("closed pool");
    assert!(
        matches!(err, loom_gate::ports::PortError::Unavailable(_)),
        "{err:?}"
    );
    db.drop_db().await?;
    Ok(())
}
