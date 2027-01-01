#!/usr/bin/env bash
# Share the fast/lint entry points with CI so their checks cannot drift.
set -euo pipefail
finished=

usage() {
    cat <<'USAGE'
Usage: scripts/gate.sh {fast|lint|test|all}

  fast  Formatting, locked/offline metadata, path-dependency checks (including
        their self-tests), the unbound fail-open check (and its self-tests),
        packaging of every crate version crates.io doesn't have yet (asks crates.io),
        repository layout, tracked ignored state, and every test-vector
        *SHA256SUMS manifest. Stops at the first failure.
  lint  CI's workspace/all-targets Clippy with warnings denied, then the same
        check for x86_64-pc-windows-gnu and a package-only Windows check of the
        mutation runner. Install that Rust target first; cross compilation may
        also need the platform's MinGW C compiler.
  test  SLOW: best run on a Linux machine with many cores.
        Runs CI's full workspace/all-targets suite, the doctor's tests with their
        helper programs, CI's exact vector-feature package selection, a program cross-built for Windows, and the mutation
        runner's nextest-required controls. Requires cargo-nextest, as does the
        mutation-runner workflow, and the Rust target x86_64-pc-windows-gnu with
        its MinGW linker.
  all   Run fast, lint, and test on this host, reporting a verdict per stage.
        This includes the slow tests; it is not a substitute for other OSes.

Use stable Rust with rustfmt and clippy, a populated Cargo cache for offline
metadata, and python3 for the path-dependency and unbound fail-open checks and
their self-tests. No tools are installed
by this script. Commands run from the repository root, regardless of your cwd.
CI sets GATE_CI_OS to its matrix OS: those Python checks and the Windows cross-lint
run only on ubuntu-latest there. Outside CI they always run. Formatting, the
other fast checks, Clippy and the tests still run on each CI OS.

CI-only coverage (not silently replaced by a local pass):
  - Native Linux/macOS/Windows execution: a host cannot run the other OS kernels.
  - Live PostgreSQL job: needs CI's healthy PostgreSQL 16 service and required DSN.
    See CONTRIBUTING.md to run its exact command against your own database.
  - PR design gate: an external reusable workflow needs GitHub events/permissions.
  - Release run lookup, tag validation, and publish: need a release ref, GitHub
    credentials, and registry credentials; they are not push/PR source checks.
  - Checkout, toolchain/nextest/MinGW installation and caches are CI provisioning.
USAGE
}

if [ "$#" -ne 1 ]; then
    usage >&2
    exit 2
fi
stage=$1
case "$stage" in
    -h|--help|help) usage; finished=1; exit 0 ;;
    fast|lint|test|all) ;;
    *) usage >&2; exit 2 ;;
esac

cd "$(dirname "${BASH_SOURCE[0]}")/.."
script="$PWD/scripts/gate.sh"
steps=0

run_step() {
    local name=$1
    local status
    shift
    printf '\n==> %s\n' "$name"
    if "$@"; then
        steps=$((steps + 1))
        printf 'PASS: %s\n' "$name"
    else
        status=$?
        printf 'FAIL: %s (exit %s)\n' "$name" "$status" >&2
        exit "$status"
    fi
}

stage_verdict() {
    local status=$?
    # On bash 3.2 an unbound-variable abort reaches this trap with status 0, so
    # a 0 before the stage set `finished` is a failure.
    if [ "$status" -eq 0 ] && [ "${finished:-}" != 1 ]; then
        echo 'gate.sh: exited before the gate stage completed' >&2
        status=1
    fi
    if [ "$status" -eq 0 ]; then
        printf 'gate %s: PASS (%s checks)\n' "$stage" "$steps"
    else
        printf 'gate %s: FAIL (exit %s; %s checks passed)\n' "$stage" "$status" "$steps" >&2
    fi
    exit "$status"
}

metadata() {
    # The dependency graph is large; only Cargo's diagnostics are useful here.
    # Test fixtures have lock files of their own, which name our crates' versions.
    local lock
    while IFS= read -r lock; do
        (cd "$(dirname "$lock")" && cargo metadata --locked --offline --format-version 1 > /dev/null) \
            || { echo "$lock is out of date: run cargo update --offline -p <crate> beside it" >&2; return 1; }
    done < <(git ls-files '*Cargo.lock')
}

tracked_ignored() {
    local tracked
    tracked=$(git ls-files -ci --exclude-standard -- .cortexkit) || return
    if [ -n "$tracked" ]; then
        printf 'Tracked ignored .cortexkit paths:\n%s\n' "$tracked" >&2
        return 1
    fi
    echo 'No tracked ignored .cortexkit paths.'
}

checksum() {
    local manifest=$1
    (
        cd "$(dirname "$manifest")" || exit
        if command -v sha256sum > /dev/null 2>&1; then
            sha256sum -c "$(basename "$manifest")"
        else
            shasum -a 256 -c "$(basename "$manifest")"
        fi
    )
}

sibling_floors() {
    cargo metadata --format-version 1 --no-deps --locked --offline | python3 scripts/checks/sibling-floors.py
}

feature_tests() {
    cargo metadata --format-version 1 --no-deps --locked --offline | python3 scripts/checks/feature-tests.py
}

# `cargo fmt --all` passes every target's path to rustfmt in one command. That is
# longer than the 32,767 characters that Windows allows, so this goes in groups.
format_check() {
    local packages group=() package
    packages=$(cargo metadata --no-deps --format-version 1 |
        grep -oE '"name":"[^"]+","version":' | cut -d'"' -f4) || return 1
    for package in $packages; do
        group+=(-p "$package")
        if [ "${#group[@]}" -ge 50 ]; then
            cargo fmt ${group[@]+"${group[@]}"} -- --check || return 1
            group=()
        fi
    done
    [ "${#group[@]}" -eq 0 ] || cargo fmt ${group[@]+"${group[@]}"} -- --check
}

fast() {
    local manifest
    local manifests=0
    run_step 'Format check' format_check
    run_step 'Locked offline metadata' metadata
    # These checks need python3, which CI's Windows image doesn't put on
    # Git Bash's PATH, so CI runs them on Linux only. Locally they always run.
    if [ -z "${GATE_CI_OS:-}" ] || [ "$GATE_CI_OS" = ubuntu-latest ]; then
        run_step 'No external path dependencies' bash scripts/no-external-path-deps.sh
        run_step 'Path-dependency checker self-tests' bash scripts/no-external-path-deps.test.sh
        run_step 'No unbound fail-open hazards' bash scripts/checks/no-unbound-fail-open.sh
        run_step 'Unbound fail-open checker self-tests' bash scripts/checks/no-unbound-fail-open.test.sh
        run_step 'Sibling requirements are high enough and kits pin their contract' sibling_floors
        run_step 'Sibling requirement checker self-tests' python3 scripts/checks/sibling-floors.test.py
        run_step 'Dependency floor checker self-tests' python3 scripts/check-dep-floors.test.py
        run_step 'Every feature is in the test commands' feature_tests
        run_step 'Feature test checker self-tests' python3 scripts/checks/feature-tests.test.py
        run_step 'New crate versions can be packaged' python3 scripts/checks/packaging.py
    fi
    run_step 'Vector test command lists' bash scripts/checks/vector-test-lists.sh
    run_step 'Vector test list checker self-tests' bash scripts/checks/vector-test-lists.test.sh
    run_step 'Repository tooling layout' bash scripts/check-cortexkit-layout.sh
    run_step 'Tracked ignored .cortexkit files' tracked_ignored

    # Git includes new, unignored manifests too, without scanning build output.
    # Auxiliary checksum manifests pin additional vector sets and need checking.
    while IFS= read -r -d '' manifest; do
        case "$manifest" in
            test-vectors/*|*/test-vectors/*|crates/cortexkit-compaction-view/vectors/*)
                run_step "SHA256SUMS: $manifest" checksum "$manifest"
                manifests=$((manifests + 1))
                ;;
        esac
    done < <(git ls-files --cached --others --exclude-standard -z -- '*SHA256SUMS')
    if [ "$manifests" -eq 0 ]; then
        echo 'FAIL: no test-vector SHA256SUMS manifests found' >&2
        exit 1
    fi
    printf 'Verified %s test-vector checksum manifests.\n' "$manifests"
}

lint() {
    run_step 'Clippy (default target)' cargo clippy --workspace --all-targets --locked -- -D warnings
    # Its feature `tokio` is off by default, so the workspace build leaves it out.
    run_step 'Clippy (proxy connections with Tokio)' cargo clippy -p cortexkit-tls --all-targets --all-features --locked -- -D warnings
    # So are the store's features `repair` and `test-support`.
    run_step 'Clippy (repair of a damaged store)' cargo clippy -p cortexkit-store --all-targets --all-features --locked -- -D warnings
    if [ -z "${GATE_CI_OS:-}" ] || [ "$GATE_CI_OS" = ubuntu-latest ]; then
        run_step 'Clippy (Windows GNU target)' cargo clippy --workspace --all-targets --locked --target x86_64-pc-windows-gnu -- -D warnings
        # A package-only build can enable different features from a workspace build.
        run_step 'Mutation runner Clippy (Windows GNU target)' cargo clippy -p cortexkit-mutate --all-targets --locked --target x86_64-pc-windows-gnu -- -D warnings
    fi
}

test_stage() {
    # Keep these invocations intact: package selection affects feature unification.
    # The features are off by default, so only these tests build their code.
    run_step 'Workspace tests (all targets)' cargo test --workspace --all-targets --locked --features conformance,file-store,kimi,saved-output-files
    run_step 'Doctor runner and conformance fixtures' cargo test --locked --no-fail-fast -p cortexkit-doctor -p cortexkit-doctor-conformance --features cortexkit-doctor/runner-test-fixture,cortexkit-doctor-conformance/test-fixture
    run_step 'Shipped vector feature tests' cargo test --locked -p cortexkit-role-agent-data -p cortexkit-role-compaction-provider -p cortexkit-role-step-transform-provider -p cortexkit-role-llm-runner@0.10 -p cortexkit-role-tool-provider -p cortexkit-anthropic-policy -p cortexkit-chatgpt-policy -p cortexkit-role-agent-inbox -p cortexkit-role-agent-orchestrator -p cortexkit-role-classifier -p cortexkit-role-routing -p cortexkit-model-batch -p cortexkit-role-extractor -p cortexkit-rich-ui-syntax@0.4 -p cortexkit-llm-tools -p cortexkit-role-media@0.3 -p cortexkit-doctor -p cortexkit-fleet-records -p cortexkit-session-description -p cortexkit-causes -p cortexkit-restore -p cortexkit-mail-source --features test-vectors
    run_step 'Proxy connections with Tokio' cargo test --locked -p cortexkit-tls --all-features
    run_step 'Repair of a damaged store' cargo test --locked -p cortexkit-store --all-features
    # Ignored by default: it needs the Rust target and the linker that lint's Windows checks need.
    run_step 'Name, version and icon of a cross-built Windows program' cargo test --locked -p cortexkit-windows-program-info --test built_program -- --ignored
    run_step 'Mutation runner positive controls (nextest required)' env CK_MUTATE_REQUIRE_NEXTEST=1 cargo test -p cortexkit-mutate --locked
}

if [ "$stage" = all ]; then
    status=0
    # Separate shells keep fail-fast behavior inside each stage while all still
    # reports every stage, even when an earlier stage fails.
    for next_stage in fast lint test; do
        if bash "$script" "$next_stage"; then
            :
        else
            status=1
        fi
    done
    finished=1
    exit "$status"
fi

trap stage_verdict EXIT
case "$stage" in
    fast) fast ;;
    lint) lint ;;
    test) test_stage ;;
esac
finished=1
