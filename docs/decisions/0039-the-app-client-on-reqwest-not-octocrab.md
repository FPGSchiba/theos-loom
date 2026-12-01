# 0039 · The App client is built on `reqwest` and `jsonwebtoken` 9, not `octocrab`

Date: 1 Dec 2026 · Decided by: Jann · Surfaced by: P06 implementation (plan risk 2)

## Decision

The Loom GitHub App client (P06 spec §5.10) is built on `reqwest` (rustls on `ring`) with typed
`serde` models for the few REST calls it makes, and signs the App's JWTs with `jsonwebtoken` 9,
whose RS256 signing runs on `ring`. This replaces P06's ruling R-q (`octocrab`). Everything else
in §5.10 stays: the calls, the permissions, the setup guide, the live test.

`octocrab` failed `cargo deny`, P06's risk 2:

- its `jsonwebtoken` 10 pulls `rsa` 0.9 (RUSTSEC-2023-0071, the Marvin timing attack, no fixed
  release), and `crypto-bigint` 0.5 and `curve25519-dalek` 4 (advisories in code Loom never uses);
- it always depends on `chrono`, now flagged unmaintained, which decision 0031 already keeps out.

## Options considered

- **Ignore the four advisories in `deny.toml`**: quickest, but accepts `chrono` against decision
  0031, and every new advisory in `octocrab`'s tree would be another protected PR.
- **`octocrab` with Loom's own RS256 signer on `ring`**: removes the crypto advisories, but
  `chrono` still needs an ignore and Loom would own signing code.

## Consequences

- No `deny.toml` change. Loom writes about seven typed REST calls itself; JWT signing and TLS
  stay in well-known crates.
- P07 posts `loom-review` and `loom-approval` with the same client.
