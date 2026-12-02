#!/usr/bin/env bash
# Run locally with scripts/check-dep-floors.sh <crate>. Requires Cargo, Python 3,
# and crates.io access. Run after sibling dependencies are published: Cargo
# cannot package a crate whose dependencies do not resolve on the registry.
# Check the versions consumers can resolve rather than the workspace paths used in CI.
set -euo pipefail
finished=

if [ "$#" -ne 1 ]; then
    echo "Usage: $0 <crate>" >&2
    exit 2
fi
crate=$1
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."

tmp=$(mktemp -d "${TMPDIR:-/tmp}/commons-dep-floors.XXXXXX")
cleanup() {
    local status=$?
    rm -rf -- "$tmp"
    # On bash 3.2 an unbound variable under nounset exits 0 through an EXIT
    # trap, so a run that stopped early must not pass as a clean check.
    if [ "$status" -eq 0 ] && [ "${finished:-}" != 1 ]; then
        echo 'check-dep-floors.sh: exited before the check completed' >&2
        exit 1
    fi
    exit "$status"
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM

cargo metadata --format-version 1 --no-deps > "$tmp/workspace.json"
python3 - "$tmp/workspace.json" "$crate" > "$tmp/package" <<'PY'
import json
import sys

with open(sys.argv[1], encoding="utf-8") as file:
    workspace = json.load(file)
name = sys.argv[2]
for package in workspace["packages"]:
    if package["name"] == name and package["id"] in workspace["workspace_members"]:
        publish = package["publish"]
        if publish is None or "crates-io" in publish:
            print(package["version"], workspace["target_directory"], sep="\t")
            break
else:
    sys.exit(f"{name}: expected a workspace crate publishable to crates.io")
PY
IFS=$'\t' read -r version target_dir < "$tmp/package"
cargo package -p "$crate" --no-verify --allow-dirty
tar -xf "$target_dir/package/$crate-$version.crate" -C "$tmp"
cd -- "$tmp/$crate-$version"
cargo metadata --format-version 1 --no-deps > "$tmp/packaged.json"

python3 - "$tmp" > "$tmp/siblings" <<'PY'
import json
import re
import sys
from collections import defaultdict
from pathlib import Path
from urllib.error import HTTPError
from urllib.request import urlopen


def index_path(name):
    name = name.lower()
    if len(name) < 3:
        return f"{len(name)}/{name}"
    if len(name) == 3:
        return f"3/{name[0]}/{name}"
    return f"{name[:2]}/{name[2:4]}/{name}"


def version_key(version):
    main = version.split("+", 1)[0].split("-", 1)[0]
    return tuple(map(int, main.split(".")))


tmp = Path(sys.argv[1])
workspace = json.loads((tmp / "workspace.json").read_text(encoding="utf-8"))
packaged = json.loads((tmp / "packaged.json").read_text(encoding="utf-8"))["packages"][0]
members = {
    p["name"]: p["version"] for p in workspace["packages"]
    if p["id"] in workspace["workspace_members"]
}
siblings = defaultdict(set)
for dep in packaged["dependencies"]:
    if dep["kind"] in (None, "build") and dep["name"] in members:
        siblings[dep["name"]].add(dep["req"])

for name, requirements in sorted(siblings.items()):
    current = members[name]
    try:
        with urlopen(f"https://index.crates.io/{index_path(name)}", timeout=30) as index:
            rows = [json.loads(line) for line in index]
    except HTTPError as error:
        if error.code != 404:
            raise
        rows = []
    published = sorted({
        row["vers"] for row in rows
        if not row["yanked"] and re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", row["vers"])
    }, key=version_key)
    # A stable release is not older than a prerelease with the same numeric version.
    older = [version for version in published if version_key(version) < version_key(current)]
    (tmp / f"{name}.versions").write_text("\n".join(older) + "\n", encoding="utf-8")
    print(name, current, "; ".join(sorted(requirements)), len(published), sep="\t")

# Features can gate code that calls the sibling without enabling any of its features.
if packaged["features"].keys() - {"default"}:
    (tmp / "all-features").touch()
PY

while IFS=$'\t' read -r sibling current requirement published; do
    label="$crate: $sibling (requirement $requirement)"
    if [ "$published" -eq 0 ]; then
        printf '%s: skip, no non-yanked stable version is published\n' "$label"
        continue
    fi

    tested=false
    while IFS= read -r floor && [ -n "$floor" ]; do
        if [ ! -f "$tmp/normal.lock" ]; then
            cargo generate-lockfile
            cp Cargo.lock "$tmp/normal.lock"
        fi
        # Start each attempt from the consumer's normal resolution, not the last downgrade.
        cp "$tmp/normal.lock" Cargo.lock
        if update=$(CARGO_TERM_COLOR=never cargo update -p "$sibling" --precise "$floor" 2>&1); then
            printf '%s: checking published floor %s\n' "$label" "$floor"
        elif [[ $update == *'error: failed to select a version for the requirement `'"$sibling = "* &&
                $update == *"candidate versions found which didn't match: $floor"$'\n'* &&
                $update == *'required by package `'"$crate v$version ("* ]]; then
            # Cargo rejected the candidate against this crate's own requirement.
            continue
        else
            printf '%s\n%s: could not resolve published floor %s\n' "$update" "$label" "$floor" >&2
            exit 1
        fi

        if ! cargo check --lib --locked --target-dir "$target_dir" ||
            { [ -f "$tmp/all-features" ] &&
                ! cargo check --lib --locked --target-dir "$target_dir" --all-features; }; then
            printf '%s: failed to compile with published floor %s\n' "$label" "$floor" >&2
            exit 1
        fi
        printf '%s: passed at published floor %s\n' "$label" "$floor"
        tested=true
        break
    done < "$tmp/$sibling.versions"

    if ! "$tested"; then
        printf '%s: skip, no matching published floor below workspace %s\n' "$label" "$current"
    fi
done < "$tmp/siblings"
finished=1
