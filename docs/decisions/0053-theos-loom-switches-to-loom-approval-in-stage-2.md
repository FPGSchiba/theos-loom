# 0053 · theos-loom switches to `loom-approval` in stage 2

Date: 22 Dec 2026 · Decided by: Jann · Surfaced by: P07 refinement (TU-00.4)

## Decision

- **P07 builds** `loom-approval`, `loom approve` and the App's posting, and proves them on the
  sandbox component repo (TU-07.2).
- **theos-loom keeps** its label-based `approval` check until Loom's server runs theos-loom's own
  repo in stage 2. Then a protected gate PR and Jann's branch-protection change switch it.
- **TU-00.4** says "until P07 replaces `approval` with `loom-approval`". It is read as: P07 brings
  the replacement.

## Why

With `loom-approval` required, every ordinary PR needs the App's post too, and whatever posts it
holds the App's key. Today nothing may hold it:
- Loom's server starts no part without a decider before P11 (decision 0043);
- CI never holds the key (T4a);
- Jann's PC is where Claude's sessions run, so a key there would let Claude approve its own
  protected PRs.

## Options considered

- **Switch now** (Jann's first answer, before the problem was found).
- **An approvals-only watcher on the home server now.** It means an early deployment, and an
  exception to "no part of the server runs without a decider".

## Consequences

- **`docs/gate.md` §6** says `loom-approval` comes with stage 2.
- **P07 spec:** D6.
