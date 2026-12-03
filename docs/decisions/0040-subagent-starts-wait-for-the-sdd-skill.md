# 0040 · An implementer's subagent starts wait for the subagent-driven-development skill

Date: 1 Dec 2026 · Decided by: Jann · Surfaced by: P04's live test (decision 0027)

## Decision

In the implementer role, the pre-tool-use hook records a `Skill` call of
`loom-kit:subagent-driven-development` (in `.git/loom/skills.jsonl`, never committed) and denies
every `Agent`/`Task` start until that record exists, with the reason "load the skill
loom-kit:subagent-driven-development first (the Skill tool), then build each subagent's prompt
from its templates". A denied start is still logged as denied. After the skill is loaded, the
hook behaves as before: the final reviewer is denied, every other start is allowed and logged.
Refiner, slicer and planning sessions are unchanged.

## Why

In four of five live runs the implementer never loaded the skill. It improvised its subagent
prompts ("You are the task implementer for Task 1…"), which the hook rightly logs as `other`, and
the run failed the implementer check (decision 0038). In the one run that loaded the skill, the
prompts followed its templates and decision 0039's opening phrases recognise them. Whether the
skill is loaded is what decides the outcome, and the hook can see it. Directive 6: enforce it in
code, not in the overlay's wording.

## Options considered

- **The same gate plus overlay text** ("your first action is the Skill tool…"): needs a fork PR, a
  new kit tag and a pin bump; can follow if the gate alone isn't enough.
- **Stop and record**: the check already fails non-compliant runs; compliance would be left to P05.

## Consequences

- An implementer that writes code with `Bash`, `Edit` or `Write` before loading the skill is not
  stopped by this gate (directive 4: the gate is not a fortress); it is still failed by the check
  if no template-built task implementer and task review follow.
- One more file under `.git/loom/`.
