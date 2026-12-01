# 0038 · `cargo deny` ignores the rsa timing advisory for the App's JWTs

Date: 1 Dec 2026 · Decided by: Jann · Surfaced by: P06 implementation (plan risk 2)

## Decision

The Loom GitHub App client uses `octocrab` as P06's spec says (R-q). `octocrab` signs the App's
JWTs through `jsonwebtoken` 10 with its `rust_crypto` backend, which pulls in `rsa` 0.9.
`rsa` 0.9 carries RUSTSEC-2023-0071 (the "Marvin attack", a timing side channel in RSA
decryption), and no fixed release exists. `deny.toml` ignores that advisory, with its reason.

The attack needs an attacker who can time many RSA operations of the victim, usually over the
network. Loom only signs its own JWTs with its own key, locally, in its own service; nothing an
attacker sends makes Loom decrypt or sign. TLS stays on `ring`, as for `sqlx`.

## Options considered

- **`jsonwebtoken`'s `aws_lc_rs` backend for signing only**: no advisory, but a second crypto
  stack and a C and CMake build dependency, which P06's risk 2 rules out.
- **Loom's own RS256 signer on `ring`**, with `octocrab`'s plain `jwt` feature: no `deny.toml`
  change, but Loom would own security-sensitive signing code (directive 2).

## Consequences

- One protected PR (`deny.toml` and this record), before P06's implementation PR, whose CI needs
  it.
- When `rsa` ships a fixed release, or `jsonwebtoken` moves off `rsa` 0.9, the ignore is removed;
  `cargo deny` reports an ignore that no longer matches.
