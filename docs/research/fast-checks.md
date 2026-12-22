# Fast checks: research for "checks run inside the worker"

Date: 2026-12-22. Repo state read: worktree `phase/P07-merge-pipeline` (HEAD 424fc66). Read-only;
no repo file was changed. CI data from `gh run list` / `gh run view` on FPGSchiba/theos-loom
(public repo, so standard runners are 4 vCPU / 16 GB, `ubuntu-latest` = ubuntu-26.04 image here).

## (a) Measured baseline

### How CI is built today (`.github/workflows/ci.yml`, `.github/actions/*`)

- Four parallel jobs: `gate` (fmt, lints, commit-msg, secrets, clippy, docs, deny, ac-trace),
  `test` (nextest `--profile ci` + `cargo test --doc`), `coverage` (`cargo llvm-cov nextest`,
  per-crate floors + max 1.0 pt drop vs. merge-base baseline), `ui` (pnpm tsc/eslint/vitest).
  Plus `pr` and `approval` workflows.
- Each Rust job: `rustup toolchain install` -> Swatinem/rust-cache v2.9.3 (key = job id; only
  `main` saves) -> **builds xtask** (`cargo xtask tools --print-install-spec`) -> taiki-e
  install-action for pinned tools -> gitleaks/uv -> the check.
- `test` and `coverage` each compile the whole workspace separately (normal vs. instrumented)
  and each run the full test suite. `gate` compiles it a third time (`cargo check` for `lints`,
  then clippy, then rustdoc).
- Already in place: `concurrency` cancel-in-progress for PRs; docs-only rule in xtask (not
  `paths:` filters, which is correct for required checks); deps at `opt-level = 1` in dev;
  coverage baseline cached by merge-base sha; xtask binary cached by exact input hash.
- Toolchain 1.99.1 on x86_64 Linux already links with rust-lld by default (since 1.90).

### Two representative runs (job wall time, then the big steps)

| | Run 51128854041 — PR, lockfile = main ("warm") | Run 51134606174 — P05 phase branch, lockfile changed ("lukewarm") |
|---|---|---|
| Run wall clock | 4.7 min | 9.5 min |
| `gate` | 1.0 min: setup 31 s, `cargo check` (lints) 7.8 s, clippy 8 s, docs 3.7 s | 5.0 min: setup 92 s (xtask build 70 s), **`cargo check` 2 m 22 s**, clippy 16 s, docs 36 s |
| `test` | 4.1 min: containers 18 s, setup 48 s, **compile 59 s**, **nextest 116 s** (1637 tests), doctests 1 s | 8.8 min: setup 109 s (xtask build 52 s), **compile 4 m 30 s**, **nextest 121 s** (1962 tests), doctests 1 s |
| `coverage` | 4.5 min: setup 41 s, compile 60 s, tests 143 s | 9.4 min: setup 101 s, **compile 4 m 38 s**, tests 153 s |
| `ui` | 1.7 min, of which ~60–85 s is building xtask on an xtask-cache miss | 1.3 min, xtask build 49 s |

Details:

- rust-cache restores **~965 MB** per Rust job (download 8–25 s depending on throughput, plus
  ~18 s unpacking). On a changed `Cargo.lock` it is a prefix match (`full match: false`) and a
  large part of the dependency graph recompiles (2–4.5 min), because rust-cache never caches
  workspace crates and changed feature unification invalidates shared deps.
- Test execution: sum of test times 449–471 s, wall 116–121 s on 4 cores, so the suite is
  throughput-bound, not critical-path-bound. Slowest tests (run 51134606174):
  `loom::crash killed_at_every_point_ends_like_the_reference` 46–64 s (critical-path floor),
  `loom::serve production_builds...` 31 s, `loom-run::containers *` 12–17 s each (Podman),
  `xtask::db up_then_down` 8–10 s, `loom-run::egress *` ~4.5 s each. Per binary:
  `loom-run::containers` 60 s, `loom::crash` 46 s, `loom::steps` 46 s,
  `loom-gate::audit_rules_protection` 38 s, `loom::serve` 34 s, `loom::audit_task` 33 s.
- 66 integration-test files (`crates/*/tests/*.rs`, `xtask/tests`) -> 77–94 test binaries, each
  linked separately.
- Doctests: one real doctest; `cargo test --doc` costs ~1 s. Not a target.
- Outliers of 22–33 min run wall time are cancelled/queued runs; no job exceeded 11.5 min.

### Green on first push (the target metric)

- 44 PR branches with CI runs 2026-11-27 .. 2026-12-22: first run success 31, failure 8,
  cancelled 5 -> **70 % (79 % if cancelled runs are excluded)**. 2.9 CI runs per PR branch on
  average. Phase branches were additionally iterated with `workflow_dispatch` (P03, P04, P05: many
  red runs).
- Failed jobs over all failed runs (~50): `gate` 33, `coverage` 21, `test` 10.
- Sampled causes: rustdoc `-D warnings` (public docs linking a private item) — several times;
  clippy errors seen only on Linux (`function ... is never used` for unix-only test helpers,
  pedantic lints); **coverage drop > 1.0 pt on `loom`** (e.g. 98.5 -> 96.0 %) — repeatedly on P05;
  test failures in Linux-only (Podman/socket) tests. Almost all are deterministic and would be
  caught by running the same `cargo xtask gate` on Linux before pushing. The local runs that
  missed them were on Windows (Podman tests and `cfg(unix)` code are invisible there) or skipped
  `coverage`.

**Conclusion of the baseline:** the quickest win for the ≥ 90 % first-push target is not speed
but *coverage of the verdict*: every check, including `coverage` and the Linux-only tests, run on
Linux inside the worker before push. The quickest win for speed is a warm dependency build
(lockfile-keyed) and not compiling the workspace three times.

## (b) Techniques, ranked

Gain = expected time saved for the worker's full local gate run, unless stated. "Verdict" =
whether it can change a verdict or the "same verdict locally and in CI" property.

| # | Technique | Gain | Effort | Risk / verdict | Where | Fits constraints? |
|---|---|---|---|---|---|---|
| 1 | **Run the full `cargo xtask gate` (all parts incl. coverage, Linux tests) in the worker container before push**; CI only confirms | First-push green from ~70–79 % toward ≥ 90 % (most sampled failures are deterministic, Linux-visible) | M (image with pinned tools, nested Podman, DB) | None for verdicts; it *is* the same command (`.loom/checks.toml`) | local | Yes; no secrets needed for any part except `pr`/`approval` (GitHub) |
| 2 | **Warm, read-only dependency build mounted into each worker**: Loom builds `main` after every merge into a target dir keyed by (toolchain, `Cargo.lock`, `.cargo/config.toml`, tool pins), and mounts it with Podman's overlay volume `-v snap:/work/target:O` (lower read-only, writes in a throwaway upper) | Cold compile of deps 2–4.5 min -> only workspace crates rebuild (~60 s for test, ~8 s check, measured on CI with warm deps) | M | Cargo fingerprints decide freshness, so correctness is cargo's own; must keep absolute paths (repo path, `CARGO_HOME`) identical in every container | local | Yes; no network, no secrets; lockfile-keyed so `--locked` unaffected |
| 3 | **Shared read-only `CARGO_HOME` registry/git cache** (pre-fetched per `Cargo.lock`) + `--frozen`/`--offline` for builds | Removes crates.io download through the egress proxy (seconds–tens of s) and a network dependency | S | None (`--locked` still enforced; `--frozen` is stricter) | local | Yes; fewer egress destinations |
| 4 | **Shared coverage baseline** cache (`target/xtask/coverage/cache/<sha>-…json`, tiny files) on a Loom volume, written by a post-merge run on `main` | Avoids measuring the merge base in every fresh clone: saves one full instrumented build + test run (~4–7 min) | S | None (same cache key as CI: sha + rustc hash + llvm-cov version) | local | Yes |
| 5 | **One instrumented run feeds both `test` and `coverage` locally** (`cargo llvm-cov nextest --no-report` once, then `report`; doctests stay a separate 1 s `cargo test --doc`) | Saves one full workspace build + one full suite run (~3–6 min local, ~1 job of CI minutes) | M (xtask change, protected path) | Small: instrumented binaries are slower and could flip timing-sensitive tests; verdict-equivalence needs Jann's ruling. CI can keep both jobs | local first; CI later | Yes |
| 6 | **Avoid compiling 3x in `gate`**: `lints` runs `cargo check --all-targets`, clippy runs again, rustdoc again. Clippy produces check-equivalent metadata; if `lints` could read clippy's `--message-format=json` artifacts, one pass goes away | ~8 s warm, ~2 min on lockfile changes (the 2 m 22 s was paid by `cargo check`, clippy then took 16 s) | M (xtask, protected) | Low: same artifacts, same rustc | both | Yes |
| 7 | **Fewer test binaries** (one `tests/it/main.rs` per crate with modules, matklad pattern) | Link time and disk: Cargo's own suite went ~3x faster to compile, ~5x smaller ([matklad](https://matklad.github.io/2021/02/27/delete-cargo-integration-tests.html)). Here 66 integration binaries -> ~8; estimate 20–40 s of the 59 s warm test compile | M (mechanical moves; `ac-trace` paths change) | None for verdicts; tests unchanged | both | Yes |
| 8 | **Split the long sequential tests** (`loom::crash` 46–64 s iterates every kill point; `loom::serve` 31 s) into parallel cases, or nextest `threads-required`/test groups for Podman tests | Lowers the critical-path floor; matters once machines have more cores than 4 (worker VM) | S–M | None if the cases stay the same | both | Yes |
| 9 | **`debug = "line-tables-only"` for the test/dev profile of workspace crates, `debug = false` for deps** | Cargo guide recommends it; reports: ~20 % clean builds (6m12->5m02, 4m51->3m46 anecdotal) and 30–40 % faster incremental rebuilds when debuginfo is off ([Cargo guide](https://doc.rust-lang.org/cargo/guide/build-performance.html), [Kobzol 2025](https://kobzol.github.io/rust/rustc/2025/05/20/disable-debuginfo-to-improve-rust-compile-times), [internals](https://internals.rust-lang.org/t/feedback-request-performance-improvements-from-reducing-debug-info/21825/1)); also shrinks the 965 MB cache | S (Cargo.toml profile; protected? root `Cargo.toml` is not listed, check P00 list) | None: backtraces keep file:line; coverage does not use DWARF | both | Yes |
| 10 | **Impacted-test selection for the inner loop**: nextest `-E 'rdeps(=crate)'` for changed crates ([nextest filtersets](https://nexte.st/docs/filtersets/reference/)); xtask maps changed paths -> crates (non-Rust inputs like `gate/*.toml`, fixtures, docs map to "all") | Inner loop 2 min -> seconds (the 65-test/26 s stopgap is this idea) | M | **Changes verdict coverage** — only for iteration, never the final pre-push run; coverage for unchanged, non-dependent crates is unchanged in principle, but don't rely on it for the gate | local (inner loop only) | Yes |
| 11 | **More nextest threads than cores for I/O-bound tests** (Podman, DB, sleeps), e.g. `test-threads = "num-cpus * 2"` or per-group limits | Sum 471 s vs. 4 cores; tests are partly waiting. Unmeasured; try 1.5–2x | S (`gate/nextest.toml`, protected) | Can surface flakiness (DB connection limits, ports) — that is a real bug, not a weakening, but needs care | both | Yes |
| 12 | **PostgreSQL template database**: migrate once into `loom_test_template`, then `CREATE DATABASE ... TEMPLATE` per test instead of create+migrate (today: `loom-store/src/testing.rs` creates `loom_test_<uuid>` and migrates) | 1.2–1.6x for the DB part up to tens of ms per DB ([pgdbtemplate](https://dev.to/andrei-polukhin/pgdbtemplate-fast-postgresql-test-databases-in-go-using-templates-138n), [pgtestdb](https://brandur.org/fragments/pgtestdb)); likely seconds total here, not minutes | S | None; template must have no open connections | both | Yes (throwaway DB, T4b) |
| 13 | **Warm Podman images in the worker**: pre-pulled `postgres:18@digest` and test images in a read-only `additionalimagestores` ([Red Hat](https://www.redhat.com/en/blog/image-stores-podman), [containers-storage.conf](https://man.archlinux.org/man/containers-storage.conf.5.en)) | Pull 3.5–7 s per image per run; removes registry egress | S | None (digest-pinned) | local | Yes; rootless needs world-readable store |
| 14 | **CI: build xtask once, not in every job** — today `setup` builds xtask in each job before tools install (52–70 s on a cache miss, i.e. every phase branch that touches xtask/Cargo.lock) | ~1 min per job on misses | S (`.github/`, protected) | None | CI | Yes |
| 15 | **CI: sccache (GHA backend) instead of / in addition to rust-cache**, so workspace crates and partially-changed graphs are cached per crate ([sccache GHA](https://github.com/mozilla/sccache/blob/main/docs/GHA.md), [sccache Rust](https://github.com/mozilla/sccache/blob/main/docs/Rust.md)) | Lockfile-change runs: deps that did not change hit; expect 4.5 min -> ~1–2 min compile; no gain on warm runs | M | Needs `CARGO_INCREMENTAL=0` (already); no caching of bin/proc-macro link steps by default; GHA rate limits | CI | Yes (token is the runner's own, CI only) |
| 16 | **cargo-hakari workspace-hack** to stop feature-unification rebuilds between `check`/`clippy`/`test` and across crates | 1.1–1.7x cumulative on larger workspaces ([hakari docs](https://docs.rs/cargo-hakari/latest/cargo_hakari/about/index.html)) | M; a new member crate (needs a class in `thresholds.toml`) | Can hide missing feature declarations; `cargo deny` sees an extra crate | both | Yes, but cost/benefit is unclear at 9 crates; measure first |
| 17 | **nextest archive + partitions** (`--partition slice:m/n`) across CI jobs ([archiving](https://nexte.st/docs/ci-features/archiving/), [partitioning](https://nexte.st/docs/ci-features/partitioning/)) | Test wall 2 min -> ~1 min with 2 shards, but each extra job costs ~1 min setup | M | None | CI | Low value now: compile dominates, not tests |
| 18 | **mold linker** | lld is already default on this target (1.90+: ~7x faster linking than bfd, ~20 % clean builds) ([Rust blog](https://blog.rust-lang.org/2025/09/01/rust-lld-on-1.90.0-stable/)); mold over lld is a small extra | S | Low | both | Not worth it |
| 19 | Cranelift backend, parallel frontend (`-Zthreads`), `feature-unification = "workspace"` | Real gains, but **nightly only** ([Cargo guide](https://doc.rust-lang.org/cargo/guide/build-performance.html)); cranelift also loses coverage | — | Conflicts with T1 (pinned stable) | — | **No** |
| 20 | Larger GitHub runners / merge queue | Larger runners: organizations on Team/Enterprise only ([docs](https://docs.github.com/en/actions/concepts/runners/larger-runners)); merge queue: org-owned public repos or Enterprise Cloud ([docs](https://docs.github.com/en/pull-requests/how-tos/merge-and-close-pull-requests/merging-a-pull-request-with-a-merge-queue)). Repo is user-owned | — | — | CI | **Not available** without moving the repo to an org |
| 21 | Self-hosted runner on the home server | Warm caches, more cores | M | GitHub advises against self-hosted runners on public repos (fork PRs run code); conflicts with T4 isolation | CI | **No** |
| 22 | `paths:` filters on required workflows | — | — | A skipped required workflow stays "Expected — Waiting for status" and blocks merge ([docs](https://docs.github.com/en/pull-requests/how-tos/merge-and-close-pull-requests/troubleshooting-required-status-checks)); the xtask docs-only rule is the right design already | CI | Keep as is |

Notes on sharing build state between concurrent workers:

- **Do not share one writable target dir** between parallel workers: cargo takes a lock on the
  build dir and the others wait. Stable cargo has `build.build-dir` (split from target-dir in
  1.91), but a cross-workspace build cache is only a 2026 project goal, nightly-first
  ([goal](https://rust-lang.github.io/rust-project-goals/2026/cargo-cross-workspace-cache.html),
  [build cache reference](https://doc.rust-lang.org/cargo/reference/build-cache.html)).
- **Do not share one sccache local-disk dir** between concurrent sccache servers: "The local
  storage only supports a single sccache server at a time. Multiple concurrent servers will race
  and cause spurious build failures" ([sccache Local.md](https://github.com/mozilla/sccache/blob/main/docs/Local.md)).
  A read-only shared dir (`SCCACHE_LOCAL_RW_MODE=READ_ONLY`) or a network backend would work, but
  a backend on Loom's VM is a private address, which T4 forbids for workers.
- The **overlay mount of a read-only snapshot** (technique 2) avoids both: each worker writes to
  its own throwaway upper layer; "Modifications to the mount point are destroyed when the
  container finishes executing" ([podman run](https://docs.podman.io/en/latest/markdown/podman-run.1.html)).
  Cargo fingerprints include absolute paths, so the clone must sit at the same path in every
  container (e.g. `/work/repo`) and `CARGO_HOME` must be identical. Fresh-clone mtimes make
  workspace crates rebuild (correct and cheap); dependencies stay fresh.

## (c) Recommendation

### Phase 1 — "checks run inside the worker" (correctness of the local verdict first)

1. Worker image carries the pinned toolchain (`rust-toolchain.toml`) and every pin of
   `gate/tools.toml` (nextest, deny, llvm-cov, gitleaks, uv, node, pnpm); `cargo xtask tools`
   already fails on drift, so the local and CI verdicts use the same tools.
2. The worker runs **`cargo xtask gate`** (all parts, Linux) and must be green before it pushes;
   Loom enforces this in code (directive 6), e.g. by reading xtask's verdict rather than trusting
   the model. `pr` runs too (title/body are local files). Only `approval` stays GitHub-only.
3. Inside the worker: throwaway PostgreSQL via the existing `cargo xtask db` path (nested rootless
   Podman), Podman tests run there too — the Linux-only failures that dominate today's red runs.
4. Warm state, all read-only mounts, no secrets, no new network routes:
   dependency-build snapshot via `:O` overlay (2), registry cache (3), coverage-baseline cache (4),
   pre-pulled images (13). Loom refreshes them after each merge to `main`, keyed by toolchain +
   `Cargo.lock` + tool pins.
5. Record per-check durations from xtask (it already times parts) in the run log, to hold the
   budgets below.

Rough target times for a full local `cargo xtask gate` on a warm snapshot (4–8 cores):

| Check | Today, CI (warm / lockfile changed) | Phase-1 local budget |
|---|---|---|
| `gate` (fmt … deny, ac-trace) | 1.0 / 5.0 min | ≤ 1.5 min |
| `test` | 4.1 / 8.8 min | ≤ 3.5 min (≈ 1 min compile + 2 min tests) |
| `coverage` | 4.5 / 9.4 min | ≤ 4 min (baseline from cache) |
| `ui` | 1.7 / 1.3 min | ≤ 1 min (pnpm store warm, xtask already built) |
| Whole gate, sequential | — | ≤ 10 min; ≤ 7 min if `test`+`coverage` run in parallel |

Expected effect: first-push green ≥ 90 % (the sampled failures were all reproducible on Linux).

### Phase 2 — "faster checks"

In order of value per effort: (5) one instrumented run for test + coverage locally; (7) one
integration-test binary per crate; (8) split `loom::crash` and the Podman tests so the critical
path drops below 30 s; (9) `line-tables-only`; (6) drop the duplicate `cargo check` in `lints`;
(11) more nextest threads for I/O-bound tests; (12) template DBs; (10) impacted-test selection
for the inner loop only (never the pre-push run). In CI: (14) build xtask once; (15) sccache GHA
for lockfile-changing PRs; keep (16) hakari and (17) partitioning as measured experiments.

Rough phase-2 targets: full local gate ≤ 5 min warm; inner-loop impacted tests ≤ 30 s; CI
confirmation ≤ 4 min warm (meets `docs/gate.md` §1.3's 3-minute-per-job budget for `gate`
already; `test`/`coverage` need 6/7/15 to get under 3 min), ≤ 6 min on a lockfile change.

## (d) Open questions (for Jann)

1. **Nested Podman in the worker**: are the Podman tests (`loom-run::containers`, `egress`,
   `decider_socket_container`, `xtask::db`) allowed to start containers *inside* a worker
   container (needs `/dev/fuse`, subuids, maybe `--userns=keep-id`)? If not, they can only run in
   CI and the ≥ 90 % target is at risk.
2. **Egress tests** need network shapes (proxy, blocked private ranges) — do they behave the same
   behind the worker's own egress proxy, or do they need their own network namespace?
3. **Same verdict with technique 5**: may the local `test` verdict come from the instrumented
   (coverage) run? Or must locally both run exactly as in CI?
4. **Advisory DB for `deny`**: workers fetch it through the proxy at run time; CI fetches its own.
   A new advisory between the two runs can flip the verdict — accept, or pin the DB snapshot per
   run?
5. **Who builds the warm snapshot** and where (Loom service after each merge? a dedicated
   builder container?), and how much disk per key (CI cache is ~1 GB per job type).
6. **Worker VM cores/RAM**: the test suite is throughput-bound (471 s CPU-ish); 4 cores give
   ~2 min, 8 cores ~1 min, but the crash test caps the floor at ~50 s.
7. **Which of the phase-2 items touch protected paths** (`xtask/`, `gate/`, `.github/`): most do
   (5, 6, 11, 14, 15) and need their own PRs (hard rule 3).
8. Should CI keep running everything (pure confirmation), or may CI later trust a signed local
   verdict? The latter conflicts with T4a/T11 (workers never post checks) — recommend CI keeps
   running everything.

## Sources

- Rust blog, rust-lld default on x86_64 Linux in 1.90 (2025-09-01): https://blog.rust-lang.org/2025/09/01/rust-lld-on-1.90.0-stable/
- Cargo build performance guide: https://doc.rust-lang.org/cargo/guide/build-performance.html
- Cargo build cache / build-dir reference: https://doc.rust-lang.org/cargo/reference/build-cache.html
- Rust project goal 2026, cross-workspace cache: https://rust-lang.github.io/rust-project-goals/2026/cargo-cross-workspace-cache.html
- Kobzol, disable debuginfo (2025-05-20): https://kobzol.github.io/rust/rustc/2025/05/20/disable-debuginfo-to-improve-rust-compile-times
- internals.rust-lang.org debuginfo feedback thread: https://internals.rust-lang.org/t/feedback-request-performance-improvements-from-reducing-debug-info/21825/1
- matklad, Delete Cargo Integration Tests (2021): https://matklad.github.io/2021/02/27/delete-cargo-integration-tests.html
- nextest filtersets: https://nexte.st/docs/filtersets/reference/ ; archiving: https://nexte.st/docs/ci-features/archiving/ ; partitioning: https://nexte.st/docs/ci-features/partitioning/
- sccache Rust: https://github.com/mozilla/sccache/blob/main/docs/Rust.md ; Local: https://github.com/mozilla/sccache/blob/main/docs/Local.md ; GHA: https://github.com/mozilla/sccache/blob/main/docs/GHA.md
- Swatinem/rust-cache README: https://github.com/Swatinem/rust-cache
- cargo-llvm-cov README: https://github.com/taiki-e/cargo-llvm-cov
- cargo-hakari about: https://docs.rs/cargo-hakari/latest/cargo_hakari/about/index.html
- sqlx::test: https://docs.rs/sqlx/latest/sqlx/attr.test.html
- Template DBs: https://brandur.org/fragments/pgtestdb , https://dev.to/andrei-polukhin/pgdbtemplate-fast-postgresql-test-databases-in-go-using-templates-138n
- Podman run (`:O` overlay volumes): https://docs.podman.io/en/latest/markdown/podman-run.1.html ; additional image stores: https://www.redhat.com/en/blog/image-stores-podman
- GitHub: runner specs https://docs.github.com/en/actions/reference/runners/github-hosted-runners ; larger runners https://docs.github.com/en/actions/concepts/runners/larger-runners ; merge queue https://docs.github.com/en/pull-requests/how-tos/merge-and-close-pull-requests/merging-a-pull-request-with-a-merge-queue ; required checks and skipped workflows https://docs.github.com/en/pull-requests/how-tos/merge-and-close-pull-requests/troubleshooting-required-status-checks
