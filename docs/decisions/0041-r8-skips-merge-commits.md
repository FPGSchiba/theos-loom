# 0041 · R8 skips merge commits

Date: 3 Dec 2026 · Decided by: Jann · Surfaced by: P06 final review, round 1

## Decision

The `loom-contract` check's R8 checks every commit between the merge base and the head except merge
commits (a commit with more than one parent). Their messages are neither checked as Conventional
Commits nor for Loom's trailers. The PR title is still checked.

## Options considered

- **Keep "every commit"**: R3 requires branches to be up to date, and the everyday way to update
  one is GitHub's "Update branch" or `git merge origin/main`, whose message ("Merge branch 'main'
  into …") isn't a Conventional Commit. Every such PR would fail, which directive 4 rules out.
- **Check only the PR title**: squash merging makes the title the only message that lands, but it
  drops the trailer check on the commits that carry the work.

## Consequences

- Merge commits never reach `main` anyway: R3 allows squash merges only.
- `docs/repo-contract.md` R8 says so; `loom-gate` lists commits with `--no-merges`.
