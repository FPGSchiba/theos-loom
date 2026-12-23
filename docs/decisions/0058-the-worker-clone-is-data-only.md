# 0058 · Loom treats a worker's clone as data only

Date: 23 Dec 2026 · Decided by: Jann · Surfaced by: P05's final review, round 1

## Decision

**Loom never runs `git` or `gh` inside a worker's clone on the host, and reads nothing from it
directly.** The trust line between a worker and Loom carries only data.

- **Capture in the sandbox.** When a run ends, a throwaway container from the worker image, with no
  secrets and no network, turns the clone into data in a folder Loom owns:
  - a git bundle of the run's commits;
  - a snapshot commit of the work tree, including uncommitted files;
  - the clone's status;
  - the run's logs, as regular files with a size cap.

  Anything the worker's git configuration does then runs inside that container, not on the host.
- **Loom's own repository.** Loom fetches the bundle into a repository it owns and configures, and
  checks the objects as it fetches them (`transfer.fsckObjects`). Every host-side check reads only
  that repository: the verdict, the approvals, the slicer's finish and the pushes.
- **Untrusted files.** Loom reads the capture folder as untrusted too: regular files only, no
  following of links, and a size cap.
- **`gh` never runs in a clone.** It always runs with `--repo <owner/name>`, an explicit branch or
  number, a neutral working folder and a cleared environment. Planning-repo calls use the
  planning token; workers never hold one (umbrella §3.2).
- **Approvals are bound to content.** An approval records a hash of the document's bytes when it
  is asked for. The verdict compares that hash with the document in the captured snapshot. Commit
  history is no longer used for this.

## Why

P05's first review round found six ways for a worker to reach the host through its clone:
- `gh` running in the clone with Loom's secrets in its environment;
- `gh pr view` judging a PR the worker picked;
- a nested repository whose configuration runs on Loom's `git status`;
- `upload-pack` reading the clone's raw configuration;
- the verdict's `git` bypassing `clone_git`;
- logs read through symlinks with no limit.

P05's implementation had already patched earlier variants. Engineering directive 3 applies: when
fixes keep leaking, change the approach. A list of overrides can never cover the next git feature
or configuration key. A boundary that carries only data can.

## Options considered

- **Patch each variant** in `clone_git`'s override list. Faster, but the next git feature or key
  can open a new hole.
- **Stop and redesign later.** P05 would then ship with known host escapes.

## Consequences

- **P05:** the spec gets a section for the boundary and the plan gets its tasks. They are written in
  a refine session and built in a fresh implementation session, inside PR #50. The review loop
  then resumes.
- **Round-1 fixes:** the `gh` rules and the untrusted-file reader do not depend on the capture
  container, so they go into round 1's fixes.
- **`clone_git`:** its override list stays only where Loom still has to run git on a clone it did
  not make, and every such use is named in the spec.
