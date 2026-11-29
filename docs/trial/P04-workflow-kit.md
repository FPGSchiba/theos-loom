# Trial record: P04 · Workflow kit

Started: 29 Nov 2026, 13:00 · Finished: <date, time>

## Step 1: Refine

Session A1 (29 Nov 2026, from 13:00) started the refinement and stopped after question 1: its CLI
login can't load plugins outside the work allow-list. Session A2 continues from the handoff
below, under a login that can.

Findings of session A1:
- `FPGSchiba/bmad-method` doesn't exist on GitHub yet. Creating it needs Jann's OK.
- Latest stable upstream is `v7.0.0` (29 Nov 2026). `v6.12.x` has no PO, no ticket tree and no
  `tickets.py`, so decision 0020 needs v7.
- v7 ships as Agent Skills (`npx skills add`), not as a Claude Code plugin. P03 loads the kit with
  `--plugin-dir /kit`, so the fork needs a plugin manifest.
- superpowers (MIT) isn't in BMad. P03's `RunSpec` pins one kit (one repo, one version).
- `ac-trace` on `phase/P04-…` needs a test per TU-04 AC in theos-loom.

| | |
|---|---|
| Tokens (in / out) | |
| Cost (API-equivalent) | |
| Wall time | |
| Builder-check questions | <total> · <how many went to Jann> |

Questions to the decider (Jann):

| # | Question | Answer | Decision record |
|---|---|---|---|
| 1 | How are TU-04.4 and TU-04.6 (model behaviour) proven: (a) enforced in code by kit hooks and scripts, tested without a model, or (b) the same plus a live `claude -p` run on a sandbox story as a separate, non-required job? | (b): the code enforcement plus the live test. The refinement moved to a new session because this session's CLI login (work account) only allows approved plugins, so the kit can't be loaded with `--plugin-dir` here. | to write (0026) |

## Step 2: Implement

| | |
|---|---|
| Tokens (in / out) | |
| Cost (API-equivalent) | |
| Wall time | |
| Plan gaps raised | |
| Plan changes allowed | |

## Step 3: Review

| Round | Critical | Important | Minor | Notes |
|---|---|---|---|---|
| 1 | How are TU-04.4 and TU-04.6 (model behaviour) proven: (a) enforced in code by kit hooks and scripts, tested without a model, or (b) the same plus a live `claude -p` run on a sandbox story as a separate, non-required job? | (b): the code enforcement plus the live test. The refinement moved to a new session because this session's CLI login (work account) only allows approved plugins, so the kit can't be loaded with `--plugin-dir` here. | to write (0026) | |

| | |
|---|---|
| Tokens (in / out) | |
| Cost (API-equivalent) | |
| Wall time | |
| CI green on first push | yes / no |

## Verdict

- **Would Jann have merged it as is?** yes / with changes / no
- Why:

## Totals

| Tokens | Cost | Wall time | Jann's time |
|---|---|---|---|
| | | | |
