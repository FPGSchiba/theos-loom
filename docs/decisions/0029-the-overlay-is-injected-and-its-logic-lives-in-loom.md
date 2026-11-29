# 0029 · The overlay is injected per role, and its logic lives in Loom's binary

Date: 29 Nov 2026 · Decided by: Jann · Surfaced by: P04 refinement

## Decision

- The copied BMad and superpowers skills stay as upstream wrote them (apart from decision 0028's
  rename). Loom starts each worker with a role in the environment (`slicer`, `refiner`,
  `implementer`). Only then does a kit hook load that role's rules at session start, like the
  overrides in theos-editor's `CLAUDE.md`. Jann's planning sessions, which set no role, are
  unchanged.
- The kit's hooks are one-line shims that call `loom kit hook <event>`. The logic (hook decisions,
  end-of-run checks, keys for sliced stories) is Rust in Loom and reuses `loom-plan`. P05's worker
  image carries the `loom` binary.
- The implementer's final whole-branch review is blocked in code: the hook denies a subagent start
  built from superpowers' whole-branch reviewer template and logs every subagent start, and
  Loom's check reports from that log (Jann, after the spec draft: "Can we have it present some
  evidence?").

## Options considered

- **Patched copies of the skill texts:** the rules sit right in the skill, but every upstream
  update means re-fitting patches, and planning sessions would get worker behaviour.
- **Python scripts in the fork:** a self-contained kit, but the story parsing and the plan check
  would be written a second time beside `loom-plan`, and the tests would span two languages.

## Consequences

The kit only works in worker mode inside Loom. The final-review block depends on recognising a
template; a test fails when a re-copied superpowers changes it.
