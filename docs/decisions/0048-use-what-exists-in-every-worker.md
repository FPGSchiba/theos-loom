# 0048 · Every worker uses what exists before building anything

Date: 9 Dec 2026 · Decided by: Jann · Surfaced by: P05 refinement

## Decision

Not reinventing the wheel is a principle of everything Loom builds, not only of Loom's own build
(directive 2). Every worker researches what exists (standards, tools, libraries, state of the
art; the public web is open to it, decision 0013) before it designs, and uses it unless the design
states why not. The refiner's design has a section `## What exists` that names, for each part,
what it uses, with sources, or why custom work is needed; the refiner check fails a design
without it, and the decider's approval judges its content. The implementer uses what the plan
names and asks the decider before building its own version of something the plan didn't foresee.

It is built in P05: the kit's refiner and implementer rules (kit 1.1.0) and the refiner check (a
plan change Jann allowed).

## Options considered

- **A rule in the prompt only**: it would drift; directive 6 wants it in code.
- **A small phase of its own later**: P05 already changes the same files.

## Consequences

- Umbrella §4 states the principle.
- P05's plan: Task A1 (kit text) and Task B7 (refiner check) grow by one rule each.
