# loom

Loom's binary for the server and CLI.
It has the `plan` and `kit` commands; with no subcommand it prints its help and exits 0.

## `loom plan check <path>`

Reads the planning repo at `<path>` and checks it. The report goes to stdout, plain text: errors,
then notes, grouped by path, one finding per line, then a count line.

```text
error[broken-reference] components/app/initiative-shop/tickets/epic-cart/epic-cart.md: unknown component "pay"
note[epic-incomplete] components/app/initiative-checkout/tickets/epic-search/epic-search.md:12: the epic has no requirement line
1 error, 1 note
```

`:<line>` is left out when the line is unknown. Exit codes:

| Code | Meaning |
| --- | --- |
| 0 | no errors (notes do not count) |
| 1 | at least one error |
| 2 | `<path>` is not a readable directory (message on stderr), or a command-line usage error |

## `loom plan schemas <dir>`

Writes the JSON schema of every front-matter type (`<name>.schema.json`) into the existing
directory `<dir>` and lists the files. Exit 0, or 2 when `<dir>` can't be written.

## `loom kit ...`

The commands of the workflow kit (phase P04); the kit's hooks and the controller call them. The
library code is in `loom-core`, `loom-plan` and `loom-run`, see their READMEs. Exit codes follow
`loom plan`: 0 success, 1 findings, 2 the command could not run (message on stderr).

| Command | Does | Exit |
| --- | --- | --- |
| `loom kit hook <session-start\|pre-tool-use\|stop>` | handles a Claude Code hook: JSON on stdin, the answer as JSON on stdout. Reads `LOOM_ROLE`, `LOOM_BRIEF` and `CLAUDE_PLUGIN_ROOT`; without a role it prints nothing | always 0; in worker mode a failure of the hook itself is a denial or a block on stdout |
| `loom kit check --role <role> --brief <file> --work <dir>` | runs the role's end-of-run check and prints `fail: <what>` and `note: <text>` lines | 0 pass, 1 failures, 2 unreadable brief or the check could not be made |
| `loom kit keys <dir>` | gives every new story of the planning repo at `<dir>` its key and prints `<key> <path>` per story | 0, or 2 when nothing could be assigned (nothing is written) |
| `loom kit provision <dir> --kit <kit-dir>` | copies the kit's `BMad` runtime scripts into the planning copy `<dir>` and prints the written paths | 0, or 2 |
| `loom kit schemas <dir>` | writes `brief.json`, `ask-decider.json` and `decider-reply.json` into the existing directory `<dir>` and prints the paths | 0, or 2 when `<dir>` can't be written |

`<role>` is `slicer`, `refiner` or `implementer`; an unknown role is a usage error (exit 2).

## Logging

`tracing` writes to stderr, default level `warn`; set `RUST_LOG` to change it.

Usage errors (unknown subcommand, missing argument) are reported by clap and also exit 2.
