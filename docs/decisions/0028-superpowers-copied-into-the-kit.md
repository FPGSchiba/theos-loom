# 0028 · superpowers is copied into the kit at a configured tag

Date: 29 Nov 2026 · Decided by: Jann · Surfaced by: P04 refinement

## Decision

- superpowers (MIT) lives inside the fork, under `vendor/superpowers/`, with its licence. The fork's
  `kit.toml` names the tag. A script re-copies it at that tag, and a check fails when the copy
  differs. One kit version pins BMad and superpowers together.
- The copy renames superpowers' references to its own skills, `superpowers:<skill>` to
  `loom-kit:<skill>`, and changes nothing else, so its skills keep calling each other inside the
  kit. The check compares the copy with the tag plus that rename.

## Options considered

- **A second pinned kit for superpowers:** easier updates, but two versions per run, in P03's run
  spec, the kit cache and `component.toml`, and two places a failure could come from.
- **A git submodule:** one pin, but P03's kit checkout doesn't fetch submodules.
- **For the references:** a mapping in the overlay (leaves planning sessions broken) or
  superpowers as its own plugin (the second pin again).

## Consequences

Updating superpowers is a one-line change in `kit.toml` plus a re-run of the script, in a story of
its own, like pulling from upstream BMad.
