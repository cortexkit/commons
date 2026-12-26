#!/usr/bin/env bash
# Build the workspace tests once; run their archive on any number of same-OS runners.
set -euo pipefail

usage='usage: scripts/ci-nextest.sh archive|run ARCHIVE_DIR [PARTITION]'
mode=${1:?$usage}
archives=${2:?$usage}
target_dir=${CARGO_TARGET_DIR:-$PWD/target}
if [ "$(basename "$target_dir")" != target ]; then
    echo 'The archive launcher requires a Cargo output directory named target.' >&2
    exit 64
fi
partition=()
case "$mode:$#" in
    archive:2|run:2) ;;
    run:3) partition=(--partition "$3") ;;
    *) echo "$usage" >&2; exit 64 ;;
esac

case "$mode" in
    archive)
        mkdir -p "$archives"
        git rev-parse --show-toplevel > "$archives/workspace-path.txt"
        # Off by default, so only these tests build their code. Clippy builds the workspace
        # without them.
        cargo nextest archive --profile ci --archive-file "$archives/workspace.tar.zst" \
            --zstd-level 1 --workspace --all-targets --locked \
            --features conformance,file-store,kimi,saved-output-files
        ;;
    run)
        # Tests that start a helper program know its path from their build
        # (CARGO_BIN_EXE_*), so the checkout and the extracted target folder must be at
        # the same paths as on the archive's runner.
        workspace=$(git rev-parse --show-toplevel)
        IFS= read -r built_workspace < "$archives/workspace-path.txt"
        if [ "$workspace" != "$built_workspace" ]; then
            printf 'Test binaries were built in %s, but the checkout is %s\n' "$built_workspace" "$workspace" >&2
            exit 1
        fi
        # Cargo makes this folder for CARGO_TARGET_TMPDIR when it builds the tests, and
        # the archive leaves it out.
        mkdir -p "$target_dir/tmp"
        # Nextest appends "target" to --extract-to, even when Cargo's target is not under
        # the checkout.
        cargo nextest run --profile ci --archive-file "$archives/workspace.tar.zst" \
            --workspace-remap "$PWD" --extract-to "$(dirname "$target_dir")" --extract-overwrite \
            --no-fail-fast --status-level fail --final-status-level fail ${partition[@]+"${partition[@]}"}
        ;;
esac
