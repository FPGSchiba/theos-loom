# 0043 · No stand-in decider in production; Loom v1.0.0 is all 20 phases

Date: 3 Dec 2026 · Decided by: Jann · Surfaced by: P05 refinement

## Decision

- **Loom never goes live without a decider.** The stand-in of TU-05 exists only in tests. P05
  builds the decider's interface and everything around it; with no decider configured, Loom's
  server starts no worker and says why. P11 brings the real decider.
- **Loom v1.0.0 is all 20 phases.** The editor is onboarded only after P00–P20 have merged: full
  functionality, no hacks or shortcuts to onboard it sooner. No work is done that later work
  throws away (Jann: "I don't want to waste resources on tasks which hold no benefit in later
  work").
- **Loom builds the rest of itself.** Stage 1 builds P00–P08 and P10–P12 by hand through the trial
  loop. Once those have merged, Loom has a real decider, budgets and a safe merge, and becomes its
  own first component: it builds P09 and P13–P20 through its own loop (stage 2). Then v1.0.0, then
  the editor (stage 3), then the engine and Tower of Theos (stage 4).

## Options considered

- **The umbrella as it was** (version 10): the stand-in stays the decider through stage 1 and the
  editor is onboarded on the first version. Rejected: the stand-in decides things for Jann that
  nothing supports and he can't trace (an anti-goal of §1.2), and a half-built Loom invites
  workarounds that later phases must undo.
- **All 20 phases by hand**: no real run before v1.0.0, and the UI phases designed without one;
  costs Jann's time on every phase.

## Consequences

- Umbrella: TU-05's preamble (the stand-in in tests only), §9's build order and stages, §10 (O0 and
  when O1–O9 come), §12's staged-build call. `CLAUDE.md`'s stage-1 order.
- P05's server refuses to start workers until P11 implements its `Decider` interface.
- The trial (O0) covers stages 1 and 2: stage 2's numbers come from Loom's own runs.
