# 0039 · Subagent starts are classified by each template's opening phrase

Date: 1 Dec 2026 · Decided by: Jann · Surfaced by: P04's live test (decision 0027)

## Decision

The implementer's pre-tool-use hook (R-u) tells which superpowers template a subagent prompt was
built from by one opening phrase per template, read from the kit's own copy: the first line of the
template's prompt block, cut at its first `:`, `.`, `,` or `;`, or at its first placeholder (a word
with `[`, or a single capital letter such as the `N` of "Task N"). A prompt matches when it
contains the phrase, ignoring case and line breaks. The four phrases must be distinct and none may
contain another; the kit is refused otherwise. They are "You are implementing Task", "You are
reviewing one task's implementation", "You are re-reviewing one task's fix round" and "You are a
Senior Code Reviewer with expertise in software architecture".

This replaces the marker lines (the first two distinct prose lines of each template, matched as
whole lines).

## Why

In the fourth live run the implementer worked as intended, a subagent per task and a review per
task, and loaded `loom-kit:subagent-driven-development`, yet all 8 starts were logged `other`. The
controller keeps each template's opening sentence and headings but condenses its prose; the
reviewer's marker was even a line hard-wrapped mid-sentence. Prose lines are what a controller
rewrites; the opening is what it keeps.

## Options considered

- **Opening plus two of the template's headings**: more tolerant of a rewritten first line, but
  headings like `## Context` are shared and generic.
- **The Agent call's `description`**: kept verbatim in the run, but not part of the prompt the
  subagent gets.

## Consequences

- A controller that rewrites a template's opening is logged `other`, and the implementer check
  (decision 0038) fails the run. The live test shows whether that happens.
- A re-copied superpowers that changes an opening is caught by the pinned-kit test, as before.
