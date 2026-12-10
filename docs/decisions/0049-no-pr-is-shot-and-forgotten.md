# 0049 · No pull request is shot and forgotten

Date: 9 Dec 2026 · Decided by: Jann · Surfaced by: P05 refinement (sessions in theos-editor, and
this one, opened PRs and left them red)

## Decision

- **In Loom (TU-07.6, P07).** A PR whose checks fail gets a fix run with the failing check's log,
  and its review loop starts only once CI is green. A check that fails the same way on the default
  branch is not the PR's: Loom opens one fix for the default branch, holds the affected PRs without
  counting it against them, and reruns their checks after the fix merges.
- **In the hand-run trial.** theos-editor's `cargo xtask pr-watch` is ported to theos-loom's
  `xtask`, and `CLAUDE.md` and the `loom-phase` skill make every session that opens or pushes to a
  PR watch it under Claude Code's Monitor until it is `GREEN`, `WAITING FOR JANN` or `MERGED`: it
  fixes the failures it caused, and a failure that also hits `main` gets one separate fix PR.
  (Jann: "steal from theos-editor and yank the monitor it built. It's quite effective.")

## Options considered

- **Jann types `/steward` after each PR**: it works, but only when he remembers to.
- **Leave it to §3.1's prose**: "fixes go back to the worker" had no AC, and failures that aren't a
  PR's own (an advisory, a yanked crate) had no rule at all.

## Consequences

- Umbrella: TU-07.6 in P07.
- A protected gate PR ports `pr-watch` and changes `CLAUDE.md` and `.claude/skills/loom-phase/`.
