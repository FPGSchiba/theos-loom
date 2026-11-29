# 0026 · A run's clone does not hard-link the mirror's objects

Date: 28 Nov 2026 · Decided by: Jann · Surfaced by: P03 final review, round 1

## Decision

A run's local clone is made with `git clone --local --no-hardlinks`: it gets its own copies of
the mirror's object files. This amends decision 0012, which said "objects hard-linked".

## Why

With hard links, the clone's object and pack files are the mirror's files. The container runs as
the uid that owns them and mounts the clone read-write, so a run can `chmod` a pack and rewrite it
in place. Git does not re-hash objects on a normal read, so every later run of that repo would
check out the changed content, and nothing on GitHub would show it. Since decision 0013 opens
runs to the public web, a prompt-injected run is the threat this closes.

## Options considered

- Keep hard links and accept the risk (the plan's original ruling).
- Keep hard links in P03 and fix it later (a mirror owned by another uid, or a check before each
  clone).

## Consequences

Each run costs disk and copy time equal to the repo's object size. Decision 0012's isolation
("each container sees only its own clone") now also holds for the files on disk.
