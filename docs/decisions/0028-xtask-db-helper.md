# 0028 · `cargo xtask db` starts a throwaway PostgreSQL for the local gate

Date: 29 Nov 2026 · Decided by: Jann · Surfaced by: P02 refinement

## Decision

`cargo xtask db up` and `db down` start and remove a throwaway `postgres:18` container in Docker
or Podman. When `LOOM_TEST_DATABASE_URL` isn't set, the gate's `test` and `coverage` parts start
one themselves and remove it afterwards, so the local gate gives CI's verdict without a manual
step. It is its own protected PR (`xtask/` and `gate/` are protected), before P02's
implementation. This builds what decision 0017 left to P02 and T4b names.

## Options considered

- **No helper**, a `docker run` line in the crate README: nothing waits for Jann, but a local
  gate fails until someone starts the database.

## Consequences

- One more PR that waits for Jann.
- CI is unchanged: it sets the variable and keeps its service container.
- With no container runtime and no variable, the part fails with a hint; it never skips tests.
