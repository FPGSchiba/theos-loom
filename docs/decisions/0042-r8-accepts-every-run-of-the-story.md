# 0042 · R8 accepts every run of the story, by typed run id

Date: 3 Dec 2026 · Decided by: Jann · Surfaced by: P05 refinement, answered in P06's final review

## Decision

A story PR holds commits from several runs: the refiner's design and plan, the implementer's code,
and a retry's. P06's run record therefore names the story and all its runs:
`RunRecord { story, runs: Vec<RunId> }`, with `loom_core::run::RunId`. R8 passes a Loom PR when
every commit's and the body's `Loom-Story` is the record's story and every `Loom-Run` is one of its
runs. A `Loom-Run` that isn't a run id fails with that reason. P06 makes the change in its final
review, so P05 builds on it and doesn't change P06's rule.

## Options considered

- **One run per PR, as P06 was written**: every P05 story PR would fail R8.
- **P05 changes P06's rule later**: two phases editing one rule, and every Loom PR fails R8 in
  between.
- **Keep the run id a `String`**: a badly formed id would just never match, instead of failing
  with a clear reason.

## Consequences

- P05 implements `RunLookup` by returning the story of the PR and every run recorded for it.
- `docs/repo-contract.md` R8 and P06's spec (R-k) say so.
