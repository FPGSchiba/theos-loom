#!/bin/sh
# The stub `gh` of the live kit test: records every call; `pr create` "succeeds" and from then on
# `pr view` finds a pull request. The subcommand is found wherever the flags stand
# (`gh --repo X pr create`). Everything else does nothing.
log=/work/.git/loom/gh-calls.log
mkdir -p "$(dirname "$log")"
echo "$*" >> "$log"
prev=""
kind=""
for arg in "$@"; do
    if [ "$prev" = "pr" ] && { [ "$arg" = "create" ] || [ "$arg" = "view" ]; }; then
        kind="$arg"
    fi
    prev="$arg"
done
case "$kind" in
create)
    echo "https://example.invalid/sandbox/pull/1"
    ;;
view)
    if grep -q '\<pr create\>' "$log"; then
        branch=$(git -C /work rev-parse --abbrev-ref HEAD)
        echo "{\"state\":\"OPEN\",\"headRefName\":\"$branch\"}"
    else
        echo "no pull requests found for branch" >&2
        exit 1
    fi
    ;;
esac
