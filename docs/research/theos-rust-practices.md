# Rust test practices for Theos: input for P22 "Checks inside the worker"

Research date: 2026-12-22. I read theos-editor, theos-engine and tower-of-theos only for code, build
and test setup (no lore, content or design). Web facts carry the source, and the version where the
source gives one. Anything I could not confirm is marked **(unverified)**.

## (a) What theos-editor already does well (the model to copy)

| Practice | Where | Why it matters for P22 |
|---|---|---|
| **Two test tiers, chosen by name.** A test is slow when a path segment starts with `slow_`. The nextest profiles `default`/`ci` use `default-filter = 'not test(/(^|::)slow_/)'` and the profile `slow` runs only those tests. Every test runs in exactly one tier. | `.config/nextest.toml` (copy of `gate/nextest.toml`), `docs/gate.md` §1 "Slow tests" | This is P22's tier model as it stands. |
| **Slow tests run only when a change can affect them.** The decision uses `syn`-parsed detection of slow members, the dependency closure, literal `include_*!`/`#[path]`, toolchain and nextest files, and a resolved-graph diff from `cargo metadata`. A SHA-256 input hash lets a pass be reused from the cache. | `xtask/src/checks/slow/{graph,hash,manifest}.rs` | P22 can lift this as is, as the "affected" rule for the slow tier. |
| **Heavy tests run alone.** Multi-minute tests form the test group `slow-heavy`, with `max-threads = 1` and `threads-required = 'num-test-threads'`. In CI each one gets its own shard. | nextest.toml, `xtask/src/shards/` | Stops heavy tests from oversubscribing the worker's CPU. |
| **Big runs are split into parts.** There are `slow_golden_part_<k>` tests, plus a compile-time assert that the number of parts matches the number of tests. There is one `slow_parity_<recipe>` test per recipe. | `crates/theos-maps/tests/maps/golden.rs`, `parity.rs` | This is how "split it" looks in practice. |
| **Determinism is designed in.** Each stage gets its own RNG stream: `StageRng` (PCG-64 from `rand_pcg`), seeded from the run seed and the stage key through SplitMix64/FNV-1a. A stream never depends on what other stages drew. | `crates/theos-maps/src/rng.rs` | Seeded and portable, so it can be tested. |
| **Floats are the same bits on every platform.** Clippy `disallowed-methods` bans `f32::sin`, `f64::powf` and the like ("use libm (G20)"). `tiny-skia` is built without `simd` (approximate reciprocals differ by CPU), and `skrifa` uses `libm`. | `gate/clippy.toml`, root `Cargo.toml` comments | The rule is enforced in code, not in a prompt. This is what makes byte-exact goldens possible. |
| **Golden files hold hashes, one file per generator version.** There is one `tests/fixtures/golden/<VERSION>.toml` with hashes per run, per stage and per layer. Files of earlier versions stay. A separate `bless` example records them in another process, which also proves determinism across processes. One test checks that the file holds exactly `GOLDEN_RUNS`. | `theos-maps/tests/maps/golden.rs`, `examples/bless.rs` | Goldens are small, easy to review and can only be added to. |
| **Determinism tests catch state that leaks.** Run A, then B, then A again, and compare the hashes of every layer. They also assert that A ≠ B, so the test cannot pass vacuously. | `tests/maps/determinism.rs` | A model for writing trustworthy tests. |
| **Parity against a reference.** Fixed reference values are taken from the spec (`tests/fixtures/parity/*.toml`), and a test checks that the fixture equals the spec's table. Tolerance comes from the reference's own spread over seeds 1–8. On failure the whole table goes to stderr. | `tests/maps/parity.rs` | Statistical parity with a written tolerance, and failure output that helps diagnose. |
| **Scaled-down recipe.** `fixture-small` sits beside the real recipes. | theos-maps recipes | Gives the fast tier a cheap input. |
| **One integration-test binary per crate** (`tests/maps/main.rs` with `mod …;`), with shared helpers in `support.rs`. | most crates | Fewer link steps, which means faster builds. |
| **Build profile tuned for tests.** `[profile.dev.package."*"] opt-level = 1`, and `opt-level = 2` for `theos-maps`. CI sets `CARGO_PROFILE_{DEV,TEST}_DEBUG=line-tables-only`. | root `Cargo.toml`, `docs/gate.md` | Tests run faster without slower workspace builds. |
| **Hygiene.** `retries = 0` everywhere. Lints deny `allow_attributes`, `ignore_without_reason` and `unwrap/expect/panic` outside tests (allowed in tests through `clippy.toml`). Tool pins (nextest 0.9.150) and `--locked`. proptest cases kept small (`with_cases(16)`, `cases: 32`). Tests tagged `// AC:`. | gate/ | Already matches R6 and R9. |

**theos-engine** (wgpu 0.20, hecs 0.10, ~570 tests, `cargo test` without nextest, coverage ≥ 85 %):
- **Good:** `theos-ai::testkit::FakeEmbedder` and `theos-ecs`'s `testkit` feature are test seams behind a feature. `tests/lore_poc.rs` compares results with a golden fixture.
- **Anti-pattern to drop:** the CLAUDE.md "Test scaffolding pattern" lets an empty test body pass vacuously "to seed the coverage target". Such a test claims something it never checks.
- One test is `#[ignore]`d because it needs a display (theos-window). That is a hardware-bound test with no tag, which R12 would catch.
- wgpu 0.20 is far behind the current wgpu 31.0.1 (docs.rs), and hecs 0.10 is behind 0.11.4.
- I found no wgpu use with `request_adapter` in `theos-render` yet. The software-adapter path does not exist.

**tower-of-theos** is a content repo. The only code is under `tools/` (not read: out of scope).

## (b) Practices to adopt, ranked

Each entry gives what it is, why it matters for Theos, how an agent follows it, whether code can
enforce it, and its cost.

### 1. A fast-tier time limit enforced by nextest, not by the agent
- **What.** In the fast profiles (`default`, `ci`), set `slow-timeout = { period = "60s", terminate-after = 1 }`. A fast test that runs past 60 s is terminated and reported as `TIMEOUT`, which counts as a failure by default; `on-timeout = "fail"` is the default since 0.9.115. Give the slow profile a ceiling too, for example `{ period = "120s", terminate-after = 15 }`. Add `global-timeout` (0.9.100+) as the check's whole budget. Source: https://nexte.st/docs/features/slow-tests/
- **Today.** theos-editor's slow profile has `period = "120s"` with no `terminate-after`, so it marks tests SLOW but never fails them. The fast profiles have no timeout at all.
- **Message.** nextest prints its own text. To show "mark it slow_ or split it", the P22 check reads nextest's JUnit, finds the timed-out test and prints that message. This is one module.
- **Agent.** Runs the check. On a TIMEOUT it either renames the test `slow_…` or splits it, for example into `_part_<k>` tests, a smaller input, or fewer cases.
- **Enforce.** A contract or audit rule: the fast profiles' `slow-timeout.terminate-after` exists and its period × count is at most the budget. Weakening rule R6: raising the budget is a threshold change.
- **Note.** On Windows nextest kills a timed-out test at once and ignores `grace-period`.
- **Cost.** Low.

### 2. Flaky means failed: retries 0, and fail on leaks
- **What.** Keep `retries = 0`. If a profile ever uses retries to detect flakiness, it must also set `flaky-result = "fail"` (nextest 0.9.131+). By default a test that fails and then passes on retry counts as a success. Set `leak-timeout = { period = "500ms", result = "fail" }` (0.9.95+) so that tests leaving child processes behind fail. Sources: https://nexte.st/docs/features/retries/, https://nexte.st/docs/features/leaky-tests/
- **Why.** The ≥ 90 % green-on-first-push goal only means something if a green result is not luck.
- **Agent.** Never adds `retries`. Fixes a flaky test at its root cause: a seed, a clock, ordering, a port, a temp directory.
- **Enforce.** A contract rule on `.config/nextest.toml`: `retries` is 0 or comes with `flaky-result = "fail"`. Note that `--retries` or `NEXTEST_RETRIES` given on the command line turns off all per-test overrides, so the declared check command must not pass them either (an R2 or R6 rule).
- **Cost.** Low.

### 3. Determinism by construction in anything that generates content
- **What.**
  1. Use only seeded, portable RNGs: `rand_pcg` or `rand_chacha`, one stream per stage or system, as in `StageRng`.
  2. Never use `StdRng` or `SmallRng`; the rand book marks both non-portable, with no reproducibility guarantee.
  3. Never use `thread_rng`/`rand::rng()`, and never sample `usize`/`isize`.
  4. `rand_distr` float distributions "may not be portable".
  5. Use `libm` instead of std float functions, as theos-editor's G20 does.
  6. Iterate in a fixed order (`BTreeMap`) wherever the order reaches the output.
  7. No wall clock in logic: pass `dt` and time in as inputs.

  Source: https://rust-random.github.io/book/crate-reprod.html
- **Why.** Goldens and parity in the editor, the engine's simulation and magic, and the generators.
- **Agent.** Follows a checklist in the guideline.
- **Enforce.** Clippy `disallowed-methods` / `disallowed-types`: `rand::thread_rng`, `rand::rng`, `rand::rngs::StdRng`, `rand::rngs::SmallRng`, `std::time::SystemTime::now`, `Instant::now` (the last two only in crates marked deterministic), and the std float list, which already exists. Per-crate clippy config is possible, but theos-editor's `lints` check forbids config files outside `gate/`, so this is a per-component directive in the workspace `clippy.toml`.
- **Cost.** Low to medium. The engine needs a sweep.

### 4. Goldens: hashes or snapshots, append-only, blessed by a command
- **Byte-exact outputs** (packages, CPU renders): store hashes per version, as in theos-editor.
- **Textual or structured outputs:** use `insta` (1.46.x on docs.rs, maintained by mitsuhiko).
  - `INSTA_UPDATE=auto` resolves to `no` on CI.
  - `--unreferenced=reject` fails on orphaned snapshots, and is the `auto` default in CI.
  - Redactions stabilise ids and timestamps.
  - `INSTA_FORCE_PASS` and `cargo insta test --review` are only for the local review.

  Source: https://insta.rs/docs/advanced/
- **Agent.** Never blesses a golden to make a test pass. A changed golden needs a version bump and a reason in the PR.
- **Enforce.**
  - A contract rule flags any change to an existing golden file. Adding a new version's file is allowed. Changing or deleting an existing one counts as weakening under R6, as does deleting a test.
  - No committed `*.snap.new` or `*.pending-snap` file.
  - The check command sets `INSTA_UPDATE=no` and `--unreferenced=reject`.
- **Cost.** Low.

### 5. Property tests with tiered case counts and a fixed seed in the fast tier
- **What.** proptest 1.12. `Config::default()` reads `PROPTEST_CASES`, `PROPTEST_RNG_SEED`, `PROPTEST_TIMEOUT`, `PROPTEST_MAX_SHRINK_TIME` and others from the environment. `with_cases(n)`, or `cases: n`, replaces the env value for `cases` (inferred from the documented equivalence `Config { cases, ..Config::default() }`).
  - **Fast tier:** do not hard-code `cases`. The check sets `PROPTEST_CASES` low, for example 32, and `PROPTEST_RNG_SEED` fixed, so the run is deterministic and green on first push.
  - **Slow or scheduled tier:** many cases with a random seed.
  - Set `max_shrink_time`, or the shrinking of a failure can blow the time budget.
  - Commit `proptest-regressions/`; proptest's docs recommend it.

  Sources: https://docs.rs/proptest/latest/proptest/test_runner/struct.Config.html, https://proptest-rs.github.io/proptest/proptest/failure-persistence.html
- **Choice.** Prefer proptest over quickcheck: it has strategies, persisted shrinking and is in use already. bolero is optional; see item 12.
- **Enforce.** R6: deleting a `proptest-regressions` file is weakening. Lowering `cases` is a threshold change. The check command sets the environment variables.
- **Cost.** Low.

### 6. Every slow test has a fast sibling on a scaled-down input
- **What.** Each slow test gets a fast test of the same property on a small input, such as `fixture-small`, seed 1, or a few steps. The fast tier then catches most breaks locally, and the slow tier confirms.
- **Agent.** Writes the small case first. Adds the `slow_` variant only for scale or for statistics.
- **Enforce.** Partly. An audit warning when a crate has `slow_` tests but its ACs are proven only by slow tests: `ac-trace` already knows which report proves an AC. Otherwise the guideline and review.
- **Cost.** Medium. It needs fixture design.

### 7. Seams for nondeterministic dependencies (LLM, embedder, network, clock)
- **What.** Every external model or service sits behind a trait. Tests use a fake, as theos-engine's `testkit::FakeEmbedder` does, or recorded request/response fixtures replayed from disk. A live local-LLM test is hardware- or service-bound: tagged (for example `live_`), listed under `[[scheduled]]`, and never part of the required checks.
- **Why.** The theos-engine AI layer. Worker containers should not depend on a model server.
- **Enforce.** Extend R12's segment rule to `live_` (or reuse `gpu_`-style `hardware = "llm"`). Clippy `disallowed-methods` on `reqwest::Client::new` outside the client module is possible but fiddly.
- **Cost.** Low to medium.

### 8. A wgpu software-adapter path, made concrete (R12)
- **Linux.** wgpu's own CI runs lavapipe/llvmpipe from a pinned Mesa: 26.2.6, built in gfx-rs/ci-build, with `VK_DRIVER_FILES` pointing at `libvulkan_lvp.so`. It sets `LVP_POISON_MEMORY=true` so that uninitialised memory fails tests.
- **Windows.** wgpu's CI installs WARP (`cargo xtask install-warp`).
- **Selecting the adapter.** `wgpu::util::initialize_adapter_from_env_or_default` honours `WGPU_ADAPTER_NAME` (wgpu 31.0.1), and `RequestAdapterOptions::force_fallback_adapter` exists for the same purpose **(field: unverified on current docs)**.
- **Image comparison.** wgpu compares rendered images within a tolerance using nv-flip. Software and hardware rasterisers differ, so GPU output is never byte-hashed. Theos-editor's byte-exact renders work only because they are CPU tiny-skia renders.
- **Fastest layer.** Shader and validation tests against wgpu's `noop` backend need no GPU at all.
- **Sources.** https://github.com/gfx-rs/wgpu/blob/trunk/docs/testing.md, `.github/workflows/ci.yml`, `.github/actions/install-mesa`, https://docs.rs/wgpu/latest/wgpu/util/fn.initialize_adapter_from_env_or_default.html
- **Enforce.** R12 already does. Add: a check with `roles = ["software-renderer"]` exports `LVP_POISON_MEMORY=true`.
- **Cost.** Medium. Installing the Mesa build into the worker image and CI is plumbing, and the wgpu 0.20 to 31 upgrade comes first.

### 9. ECS (hecs) tests as plain functions on a small World
- **What.** hecs 0.11.4 has no scheduler: "a library, not a framework", where systems are ordinary code over `&mut World` (docs.rs). Test a system by building a `World` with a few entities through a test-support builder, calling the function with an explicit `dt`, and asserting on components. The order of query results is not documented as deterministic, so do not assert on it: sort, or look entities up by a stable id.
- **Enforce.** Guideline only.
- **Cost.** Low.

### 10. Tests that can fail
- **What.**
  - No empty test bodies; drop the engine's scaffolding pattern. While a body is missing, the test is not written.
  - Every test asserts something.
  - Determinism tests also assert that a different input gives a different output, as theos-editor's `determinism.rs` does.
  - Never assert on wall-clock timings.
  - On failure, print the context, as the parity tables do.
- **Enforce.** An ast-grep rule in `.loom/weakening/`: a `#[test]` function with an empty body, or with no `assert*`/`?`/`panic`/macro call. It is cheap and never flags ordinary code.
- **Later.** Mutation testing with `cargo-mutants --in-diff <diff>` tests only the mutants in changed code. It is a reviewer signal, not a required check. Source: https://mutants.rs/in-diff.html
- **Cost.** Low for the rule. Mutants cost runtime.

### 11. Layout and build settings for compile speed
- **What.**
  - One integration-test binary per crate (`tests/<name>/main.rs` with modules), as theos-editor does.
  - Test helpers in `support.rs`, or in a `testkit` feature for helpers shared across crates.
  - `[profile.dev.package."*"] opt-level = 1`, and opt-level 2 for hot crates.
  - `CARGO_PROFILE_{DEV,TEST}_DEBUG=line-tables-only` in the worker too, not just in CI.
- **Doctests.** Edition 2024 merges doctests into one binary when the whole crate is on edition 2024 (edition guide). A tracking issue reports that the merged mode fell back to unmerged on stable because of a bug **(status unverified)**. Keep doctests few, and measure them as their own check, as theos-editor does.
- **Enforce.** An audit rule: at most one `[[test]]` target, or top-level `tests/*.rs`/`tests/*/main.rs`, per crate. It flags extra binaries.
- **Sources.** https://doc.rust-lang.org/edition-guide/rust-2024/rustdoc-doctests.html, https://github.com/rust-lang/rust/issues/124853
- **Cost.** Low.

### 12. Later work: benchmarks and fuzzing
- **Benchmarks are not tests.**
  - criterion or divan for local measurement **(versions not checked)**.
  - For performance regressions in CI, use instruction counts that do not depend on noise: gungraun, the successor of iai-callgrind (0.19.4 on docs.rs; Valgrind, so Linux only).
  - Never put a timing assertion in a test.
- **Fuzzing pays off for parsers of untrusted or user-edited input:** the map-package format, the content parser, plugin/IPC (postcard) payloads.
  - bolero 0.13.4 runs one `check!` harness as a random test under `cargo test` and as a fuzz target (libFuzzer/AFL/honggfuzz/Kani).
  - cargo-fuzz needs nightly **(not rechecked)**.
  - Run fuzzing on a schedule with nextest `on-timeout = "pass"`, which nextest documents for exactly this case.
- **Sources.** https://docs.rs/crate/bolero/latest, https://gungraun.github.io/gungraun/latest/html/index.html

### 13. Floats outside the generators
For physics and magic results that are not golden: compare with a tolerance (`approx` or similar), and state the tolerance with a reason. Exact float equality is safe only where item 3's determinism holds.

## (c) Where each item belongs

| Item | P22 test guideline (overlay) | P22 contract / check (Loom ships it) | Component directives (planning repo, Jann's) | Later |
|---|---|---|---|---|
| 1 Fast limit and message | how to split or mark `slow_` | nextest timeout rule, JUnit reader, budget as threshold | budget value per repo | — |
| 2 No retries, leaks fail | yes | nextest profile rule; no `--retries` in commands | — | — |
| 3 Determinism | checklist | — (clippy config is per repo) | which crates are deterministic; disallowed list | — |
| 4 Goldens append-only | yes | golden-change and `.snap.new` rules, insta env | where goldens live | — |
| 5 proptest tiers | yes | env set by the check; regressions not deletable | case counts | random-seed soak |
| 6 Fast sibling | yes | ac-trace warning | — | — |
| 7 Seams / `live_` | yes | R12 extension | which services exist | — |
| 8 wgpu software path | short | R12 plus `LVP_POISON_MEMORY` | engine: adapter selection, tolerance | Mesa/WARP in image; wgpu upgrade |
| 9 hecs tests | yes | — | engine | — |
| 10 Tests that fail | yes | empty-test ast-grep rule | engine drops the scaffolding rule | cargo-mutants |
| 11 Layout and profiles | yes | one-test-binary audit | profiles per repo | — |
| 12 Benchmarks and fuzzing | "no timing asserts" | — | — | yes |
| 13 Float tolerance | yes | — | — | — |

## (d) Open questions for Jann

1. **Budgets.** Is the 60 s fast limit per test, or should it be smaller, for example 10 s? What whole-check budget (`global-timeout`) applies to the fast tier in the worker, and which to the slow tier?
2. **Golden changes.** Should changing an existing golden file need `loom-approval`, like a protected path? Or is a version bump with a reason enough?
3. **proptest seed.** Fixed `PROPTEST_RNG_SEED` in the required tier, with random seeds only in the slow or scheduled tier? This trades discovery for first-push greens.
4. **theos-engine adoption.** Should the engine move to nextest, theos-editor's profiles and lints, and drop its empty-test scaffolding rule before it is onboarded? It would fail R6 and R12 today.
5. **wgpu upgrade.** The engine pins wgpu 0.20 (current 31.x). Should the upgrade come before the R12 software path is built?
6. **LLM tests.** Is a `live_` tag with a `[[scheduled]]` entry, `hardware = "llm"`, acceptable, or should the local model count as hardware under `gpu_`?
7. **Mutation testing.** Should cargo-mutants run on the diff as a non-blocking signal for the reviewer, or not at all?
