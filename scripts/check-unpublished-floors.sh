#!/usr/bin/env bash
# Check dependency floors before release for every publishable crate whose version
# isn't on crates.io yet. A crate whose version is already published is only released
# again with a new number, so it is left out. With no such crate this stops before
# packaging or compiling anything.
set -euo pipefail

script_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd -P)"
cd "$script_dir/.."

# Capture in an assignment, not in process substitution, so a failed lookup stops
# the run instead of looking like an empty list.
if unpublished=$(python3 "$script_dir/checks/unpublished-crates.py"); then
    :
else
    status=$?
    echo "check-unpublished-floors.sh: could not ask crates.io which versions it has (exit $status)" >&2
    exit "$status"
fi

if [ -z "$unpublished" ]; then
    echo 'Every publishable crate version is on crates.io already; nothing to check.'
    exit 0
fi

echo 'Checking dependency floors before release for these versions not on crates.io:'
while IFS=$'\t' read -r name version _; do
    [ -n "$name" ] || continue
    printf '  %s %s\n' "$name" "$version"
done <<< "$unpublished"

failed=
while IFS=$'\t' read -r name version _; do
    [ -n "$name" ] || continue
    printf '\n==> %s %s\n' "$name" "$version"
    # Keep going after a failure so one run names every crate with a bad floor.
    if bash "$script_dir/check-dep-floors.sh" --before-release "$name"; then
        printf 'PASS: %s %s dependency floors\n' "$name" "$version"
    else
        status=$?
        printf 'FAIL: %s %s dependency floors (exit %s)\n' "$name" "$version" "$status" >&2
        failed="$failed $name"
    fi
done <<< "$unpublished"

if [ -n "$failed" ]; then
    printf 'Dependency floors before release failed for:%s\n' "$failed" >&2
    exit 1
fi
