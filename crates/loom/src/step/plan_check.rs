//! `loom plan check` on a state of the planning repo that only Loom's inspection repository holds:
//! a slicing as its worker left it, or as its merge would make it. Its content is told from Loom's own
//! failures everywhere: the one blocks the epic, the other is tried again.
//!
//! A slicing is judged by the errors it brings ([`loom_plan::new_errors`]): one the planning repo
//! had before is not the slicer's to fix, and must not hold its work back.

use std::path::Path;

use loom_plan::ReadError;
use loom_plan::keys::KeysError;
use loom_plan::repo::PlanningRepo;

use super::StepError;

/// Gives the new stories of `epic` in the planning tree at `tree` their keys. The inner `Err` is why
/// the tree's content takes none.
pub(super) async fn assign_keys(tree: &Path, epic: &str) -> Result<Result<(), String>, StepError> {
    let (tree, epic) = (tree.to_path_buf(), epic.to_owned());
    let keyed =
        tokio::task::spawn_blocking(move || loom_plan::keys::assign(&tree, Some(&epic)).map(drop))
            .await
            .map_err(not_done)?;
    match keyed {
        Ok(()) => Ok(Ok(())),
        Err(KeysError::Read(error)) => of_read(error).map(Err),
        // A file that is no text is the tree's content; every other failure is the disk's.
        Err(KeysError::Io { source, .. }) if source.kind() != std::io::ErrorKind::InvalidData => {
            Err(StepError::io("cannot give the new stories their keys")(
                source,
            ))
        }
        Err(content) => Ok(Err(content.to_string())),
    }
}

/// Judges the planning tree in `now` against the one in `base`. The inner `Err` is the first error
/// that is new, or why `now` does not read at all.
pub(super) async fn judge(base: &Path, now: &Path) -> Result<Result<(), String>, StepError> {
    let (base, now) = (base.to_path_buf(), now.to_path_buf());
    tokio::task::spawn_blocking(move || compare(&base, &now))
        .await
        .map_err(not_done)?
}

/// The thread that read a tree did not get to its end.
fn not_done(error: tokio::task::JoinError) -> StepError {
    StepError::io("cannot check a planning tree")(error.into())
}

fn compare(base: &Path, now: &Path) -> Result<Result<(), String>, StepError> {
    let (now, base) = match (read(now)?, read(base)?) {
        (Ok(now), Ok(base)) => (now, base),
        (Err(why), _) | (_, Err(why)) => return Ok(Err(why)),
    };
    Ok(match loom_plan::new_errors(&base, &now).first() {
        None => Ok(()),
        Some(f) => Err(format!("{}: {}", f.path, f.message)),
    })
}

/// The planning tree in `folder`; the inner `Err` is why its content is none.
fn read(folder: &Path) -> Result<Result<PlanningRepo, String>, StepError> {
    match loom_plan::read(folder) {
        Ok(repo) => Ok(Ok(repo)),
        Err(error) => of_read(error).map(Err),
    }
}

/// Why an exported tree does not read: what its content lacks, or a folder of Loom's that the disk
/// does not give.
fn of_read(error: ReadError) -> Result<String, StepError> {
    let what = "cannot read an exported planning tree";
    match error {
        ReadError::NoLoomToml(_) => Ok(error.to_string()),
        ReadError::NotADirectory(_) => Err(StepError::io(what)(std::io::Error::other(error))),
        ReadError::Io { source, .. } => Err(StepError::io(what)(source)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // AC: TU-05.4
    #[tokio::test]
    async fn a_thread_that_dies_while_it_reads_is_the_machine_s_fault() {
        let reading = tokio::spawn(std::future::pending::<()>());
        reading.abort();
        let error = reading.await.expect_err("it was aborted");
        assert!(matches!(not_done(error), StepError::Io { .. }));
    }

    // A scratch folder that is gone is the disk's: it must not block an epic for ever.
    // AC: TU-05.4
    #[tokio::test]
    async fn a_tree_that_loom_cannot_read_is_told_from_one_that_is_no_planning_tree() {
        let empty = tempfile::tempdir().expect("tempdir");
        let gone = empty.path().join("gone");

        let content = judge(empty.path(), empty.path()).await;
        assert!(
            matches!(&content, Ok(Err(why)) if why.contains("loom.toml")),
            "{content:?}"
        );
        let content = assign_keys(empty.path(), "e").await;
        assert!(
            matches!(&content, Ok(Err(why)) if why.contains("loom.toml")),
            "{content:?}"
        );
        for disk in [
            judge(empty.path(), &gone).await,
            assign_keys(&gone, "e").await,
        ] {
            assert!(matches!(&disk, Err(StepError::Io { .. })), "{disk:?}");
        }
    }
}
