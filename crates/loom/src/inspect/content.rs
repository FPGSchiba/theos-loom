//! What a push Loom makes may carry (spec P05 §10.10 H4).
//!
//! Loom pushes with its own token, so before every push from an inspection repository
//! ([`InspectRepo::push`]) the commit is checked against the run's base:
//!
//! - it descends from the base (`merge-base --is-ancestor`);
//! - the range `base..commit` holds no merge commit (`rev-list --merges`);
//! - every path that **any commit of the range** changes (`log --name-only`, not only the net diff:
//!   a commit that adds a workflow and a later one that deletes it would still be pushed) is on the
//!   role's list ([`PushPaths`]): the refiner's design and plan, the slicer's epic's `tickets/`.
//!
//! The listings are bounded (`InspectRepo::listing`): a range of more than
//! [`MAX_RANGE_COMMITS`] commits, a commit whose tree lists more paths than the cap (a tree bomb:
//! git's diff would queue every path), or git that runs past its time, is refused too.
//!
//! Anything else is [`InspectError::Refused`], naming what is wrong: the step blocks the item with
//! it, instead of failing and trying again.

use super::{InspectError, InspectRepo};
use std::collections::BTreeSet;

use loom_run::git::GitError;

/// The most commits one push may carry.
pub const MAX_RANGE_COMMITS: usize = 1000;

/// The paths a push may change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PushPaths<'a> {
    /// Exactly these repo-relative files (the refiner's design and plan).
    Files(Vec<&'a str>),
    /// Any file under this repo-relative folder (the slicer's epic's `tickets/`).
    Under(&'a str),
}

impl PushPaths<'_> {
    /// Whether `path` may change.
    #[must_use]
    pub fn allows(&self, path: &str) -> bool {
        match self {
            Self::Files(files) => files.contains(&path),
            Self::Under(folder) => {
                let folder = folder.trim_end_matches('/');
                !folder.is_empty()
                    && path
                        .strip_prefix(folder)
                        .is_some_and(|rest| rest.starts_with('/'))
            }
        }
    }

    /// The list, for a message.
    fn describe(&self) -> String {
        match self {
            Self::Files(files) if files.is_empty() => "no file at all".to_owned(),
            Self::Files(files) => {
                let named: Vec<String> = files.iter().map(|f| format!("`{f}`")).collect();
                named.join(", ")
            }
            Self::Under(folder) => format!("`{}/`", folder.trim_end_matches('/')),
        }
    }
}

/// What a push is checked against: the run's base commit and the role's paths.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushLimits<'a> {
    /// The commit the run started from.
    pub base: &'a str,
    /// The paths the push may change.
    pub paths: PushPaths<'a>,
}

impl InspectRepo {
    /// Checks the commit `rev` of this repository against `limits` (H4) and returns the paths the
    /// commits of `base..rev` change, sorted.
    ///
    /// # Errors
    /// [`InspectError::Refused`] when `rev` does not descend from the base, the range has a merge
    /// commit, a commit of it changes a path outside the role's list, or a listing is over its
    /// bound or its time; [`InspectError::Git`] when git fails.
    pub async fn check_push(
        &self,
        rev: &str,
        limits: &PushLimits<'_>,
    ) -> Result<Vec<String>, InspectError> {
        let base = limits.base;
        match self.git(&["merge-base", "--is-ancestor", base, rev]).await {
            Ok(_) => {}
            Err(GitError::Failed { status, .. }) if status.code() == Some(1) => {
                return Err(InspectError::Refused(format!(
                    "{rev} does not descend from the base {base}"
                )));
            }
            Err(GitError::TimedOut { limit, .. }) => {
                return Err(InspectError::Refused(format!(
                    "git could not tell within {limit:?} whether {rev} descends from {base}"
                )));
            }
            Err(other) => return Err(other.into()),
        }
        let range = format!("{base}..{rev}");
        let commits = self
            .listing(
                &["rev-list", "--parents", &range, "--"],
                b'\n',
                "the range's commits",
            )
            .await?;
        let commits = String::from_utf8_lossy(&commits);
        let commits: Vec<Vec<&str>> = commits
            .lines()
            .map(|l| l.split_whitespace().collect())
            .collect();
        if commits.len() > MAX_RANGE_COMMITS {
            return Err(InspectError::Refused(format!(
                "the range {range} has {} commits, more than the {MAX_RANGE_COMMITS} Loom pushes",
                commits.len()
            )));
        }
        let merges: Vec<&str> = commits
            .iter()
            .filter(|c| c.len() > 2)
            .filter_map(|c| c.first().copied())
            .collect();
        if !merges.is_empty() {
            return Err(InspectError::Refused(format!(
                "the range {range} has merge commits: {}",
                merges.join(", ")
            )));
        }
        // Every commit's tree is listed (bounded, streamed) before anything diffs it: git's diff
        // queues every path first, so a tree bomb must be refused before it gets there.
        for sha in commits.iter().filter_map(|c| c.first()) {
            let what = format!("the tree of {sha}");
            self.listing(&["ls-tree", "-r", "-z", "--name-only", sha], 0, &what)
                .await?;
        }
        let listing = self
            .listing(
                &[
                    "log",
                    "--format=",
                    "--name-only",
                    "-z",
                    "--no-renames",
                    &range,
                    "--",
                ],
                0,
                "the range's changed paths",
            )
            .await?;
        let changed: Vec<String> = String::from_utf8_lossy(&listing)
            .split('\0')
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(str::to_owned)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let outside: Vec<&str> = changed
            .iter()
            .map(String::as_str)
            .filter(|p| !limits.paths.allows(p))
            .collect();
        if !outside.is_empty() {
            return Err(InspectError::Refused(format!(
                "it changes paths outside {}: {}",
                limits.paths.describe(),
                outside.join(", ")
            )));
        }
        Ok(changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_role_s_list_decides_which_paths_may_change() {
        let files = PushPaths::Files(vec!["docs/design.md", "docs/plan.md"]);
        assert!(files.allows("docs/design.md"));
        assert!(!files.allows("docs/design.md.bak"));
        assert!(!files.allows("README.md"));
        let under = PushPaths::Under("epic/tickets/");
        assert!(under.allows("epic/tickets/story.md"));
        assert!(under.allows("epic/tickets/a/b.md"));
        assert!(!under.allows("epic/tickets"));
        assert!(!under.allows("epic/ticketsx/story.md"));
        assert!(!under.allows("README.md"));
        assert!(!PushPaths::Under("").allows("a.md"));
        assert_eq!(under.describe(), "`epic/tickets/`");
        assert_eq!(files.describe(), "`docs/design.md`, `docs/plan.md`");
        assert_eq!(PushPaths::Files(Vec::new()).describe(), "no file at all");
    }
}
