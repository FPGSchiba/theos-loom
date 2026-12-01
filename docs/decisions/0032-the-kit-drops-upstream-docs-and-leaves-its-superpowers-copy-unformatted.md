# 0032 · The kit drops upstream's docs site and leaves its superpowers copy unformatted

Date: 29 Nov 2026 · Decided by: Jann · Surfaced by: P04 implementation (Task A3)

## Decision

- The kit (`FPGSchiba/bmad-method`) deletes upstream's `docs/` and `docs-site/` trees and the
  `docs-site` job of its CI. They document upstream BMad, including the six implementation skills
  the kit removes (about 290 mentions, with tutorial pages built around them), and the docs build
  validates links into those skills. The kit's README is its documentation. `CHANGELOG.md` stays as
  upstream's history.
- `vendor/superpowers/` is excluded from the fork's pre-commit formatters. It is a byte-for-byte
  copy of superpowers at its pinned tag, checked by `scripts/superpowers.sh check` in its own CI job
  (decision 0028); a formatter rewriting it would break that check.

## Options considered

- **Keep the docs as upstream content**, fixing only the dead links: the site would still describe
  skills the kit doesn't have.
- **Rewrite the docs** to remove or redirect the build content: large, and every upstream pull
  would conflict with it.
- **Format the vendored copy** and make the sync script apply the formatters too: more moving
  parts, and the copy would no longer match upstream's bytes.

## Consequences

Pulling a new upstream release deletes `docs/` and `docs-site/` again in the same story. The
superpowers copy stays checked byte-for-byte; formatting rules don't apply to it.
