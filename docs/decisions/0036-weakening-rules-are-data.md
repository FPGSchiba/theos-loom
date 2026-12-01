# 0036 · R6's weakening rules are data: ast-grep rules as ratchets

Date: 1 Dec 2026 · Decided by: Jann · Surfaced by: P06 refinement

## Decision

R6 is configurable, because Loom is open source and should work for other projects too. A
weakening rule is an ast-grep rule in ast-grep's own YAML format, with `metadata.loom-ratchet`:
`no-more` (a pattern such as a skipped test may not match more often at the PR's head than at its
base) or `no-fewer` (a pattern such as a test may not match less often). Loom reads the rules with
ast-grep's own crates. Thresholds are entries of a file, a JSON Pointer (RFC 6901) and the weaker
direction. Loom ships rules for Rust and TypeScript; a repo adds or disables rules in
`.loom/weakening/`, a protected path, read from the PR's base. A PR with fewer tests passes only
with Jann's approval, so a legitimate removal is never a dead end. Umbrella R6 is reworded to
match.

## Options considered

- **The repo declares a command that Loom runs**: Loom's service would execute code from the repo
  it judges, and the repo could game it.
- **Rule modules per language in Rust**: simple, but every new rule or language needs a Loom
  release.
- **Rego through the `regorus` crate**: powerful, but a second language for rule authors, and too
  much for counting matches.
- **TestSeal, Semgrep, Biome or ESLint rules**: Python-only, no Rust library, or controlled by the
  repo they judge.

## Consequences

- A new language is a YAML file and a grammar feature of `ast-grep-language`, not new code.
- What line patterns can't see (a weakened assertion) stays with the reviewer.
