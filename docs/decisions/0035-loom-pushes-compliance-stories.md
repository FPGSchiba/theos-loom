# 0035 · Loom pushes compliance stories; automatic repair comes later

Date: 1 Dec 2026 · Decided by: Jann · Surfaced by: P06 refinement

## Decision

When the audit finds drift, Loom pushes a compliance story straight to the planning repo's `main`,
as a new file in the component's `backlog/`, with `origin: compliance`. A story a worker can carry
out (the repo's files) is `loom: ready`; a story only Jann can carry out (GitHub settings) is a
draft that says what he changes. Loom never writes over an existing file; like a sliced story, the
file stays Loom's until Jann edits it. Loom drops a story it pushed once the audit
passes, if he hasn't edited it and no run has started on it (P06 spec R-p). Built in P06, through
P02's state sync. This is an exception to umbrella §3.2, which is edited to say so.

Jann wants drift repaired automatically one day, GitHub settings included. That is recorded in
umbrella §11 (later, not planned).

## Options considered

- **A planning-repo PR that Jann merges**: needs a PR service P05 hasn't built yet, and adds a
  merge for every drift, though the fix's own PR already waits for him (it touches protected
  paths).
- **Build the exception later**: P06 would build the PR path now for nothing, or prove TU-06.4
  against a fake only.

## Consequences

- Umbrella §2.1, §3.2, §6.3, §11 and §12 are edited (version 10).
- `loom-plan` accepts `origin: compliance`; the BMad fork's schema follows from the generated one.
