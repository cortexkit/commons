#!/usr/bin/env bash
# Run locally with scripts/check-dep-floors.sh <crate>. Requires Cargo, Python 3,
# and crates.io access. Run after sibling dependencies are published: Cargo
# cannot package a crate whose dependencies do not resolve on the registry.
# Check the versions consumers can resolve rather than the workspace paths used in CI.
#
# With --before-release, a sibling whose version in this tree isn't on crates.io
# yet counts as published from this tree, so the check also runs before tags and
# sibling releases exist. Published floors still come from crates.io.
# CK_DEP_FLOORS_INDEX overrides the index URL and CK_DEP_FLOORS_UNPUBLISHED
# (space-separated crate@version pairs) forces versions to count as unpublished.
set -euo pipefail
finished=

before_release=
crate=
for arg in "$@"; do
    case "$arg" in
        --before-release) before_release=1 ;;
        -*) echo "Usage: $0 [--before-release] <crate>" >&2; exit 2 ;;
        *)
            if [ -n "$crate" ]; then
                echo "Usage: $0 [--before-release] <crate>" >&2
                exit 2
            fi
            crate=$arg ;;
    esac
done
if [ -z "$crate" ]; then
    echo "Usage: $0 [--before-release] <crate>" >&2
    exit 2
fi
script_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd -P)"
cd "$script_dir/.."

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

if [ -n "$before_release" ]; then
    python3 "$script_dir/checks/unpublished-crates.py" > "$tmp/unpublished.tsv"

    # Package the crate and every unpublished workspace member together through
    # Cargo's [patch] config, because Cargo resolves a package's siblings against
    # the registry even when they are local paths. Unpacking their archives gives
    # [patch.crates-io] the manifests consumers will get, not workspace ones.
    python3 - "$tmp" "$crate" "$version" "$target_dir" <<'PY'
import json
import subprocess
import sys
from pathlib import Path


def run(args, **kwargs):
    proc = subprocess.run(args, **kwargs)
    if proc.returncode != 0:
        sys.exit(proc.returncode)


tmp = Path(sys.argv[1])
crate, version, target_dir = sys.argv[2:5]
all_unpublished = []
for line in (tmp / "unpublished.tsv").read_text(encoding="utf-8").splitlines():
    if line.strip():
        name, sib_version, directory = line.split("\t")
        all_unpublished.append((name, sib_version, directory))

# Patch and package only unpublished members that can land in this crate's graph.
# Unrelated unpublished members can pin versions that aren't on crates.io yet,
# which would break packaging this crate even though it doesn't use them.
workspace = json.loads((tmp / "workspace.json").read_text(encoding="utf-8"))
by_name = {
    p["name"]: p for p in workspace["packages"]
    if p["id"] in workspace["workspace_members"]
}
reachable = {crate}
queue = [crate]
while queue:
    current = queue.pop()
    for dep in by_name[current]["dependencies"]:
        dep_name = dep["name"]
        # Optional dependencies count because --all-features below can turn them
        # on, and dev dependencies because cargo package and generate-lockfile
        # resolve dev-dependencies into Cargo.lock too.
        if dep_name in by_name and dep_name not in reachable:
            reachable.add(dep_name)
            queue.append(dep_name)

unpublished = [u for u in all_unpublished if u[0] in reachable and u[0] != crate]
(tmp / "unpublished.tsv").write_text(
    "".join("\t".join(u) + "\n" for u in sorted(unpublished)), encoding="utf-8")

config_for = {}
for name, _, directory in unpublished:
    config_for[name] = ("--config", f"patch.crates-io.{name}.path={json.dumps(directory)}")

package_dir = Path(target_dir) / "package"
patch_dirs = {}
tree_root = tmp / "tree-siblings"
tree_root.mkdir()

for name, sib_version, _ in [(crate, version, "")] + unpublished:
    # Never pass a package's own patch to cargo package: patching the package being
    # packaged makes Cargo resolve it as a dependency of itself.
    config_args = [arg for key, pair in config_for.items() if key != name for arg in pair]
    archive = package_dir / f"{name}-{sib_version}.crate"
    archive.unlink(missing_ok=True)
    # The workspace's lock file can hold a published version of a sibling beside the one
    # in this tree (another registry crate depends on it), and with the patches in
    # place Cargo can't have both. The checks below make lock files of their own.
    run(["cargo", "package", "-p", name, "--no-verify", "--allow-dirty", "--exclude-lockfile",
         "--target-dir", target_dir] + config_args)
    dest = tmp if name == crate else tree_root
    run(["tar", "-xf", str(archive), "-C", str(dest)])
    if name != crate:
        unpacked = tree_root / f"{name}-{sib_version}"
        if not unpacked.is_dir():
            sys.exit(f"{name}: archive did not unpack to {unpacked}")
        patch_dirs[name] = str(unpacked)

pkg_dir = tmp / f"{crate}-{version}"
with (tmp / "packaged.json").open("w", encoding="utf-8") as out:
    proc = subprocess.run(["cargo", "metadata", "--format-version", "1", "--no-deps"],
                          cwd=pkg_dir, stdout=out)
    if proc.returncode != 0:
        sys.exit(proc.returncode)
(tmp / "patch-dirs.json").write_text(json.dumps(patch_dirs), encoding="utf-8")
PY

    python3 - "$tmp" "$crate" "$version" <<'PY'
import json
import os
import re
import sys
from collections import defaultdict
from pathlib import Path
from urllib.error import HTTPError, URLError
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


index = os.environ.get("CK_DEP_FLOORS_INDEX", "https://index.crates.io").rstrip("/")
forced = {}
for item in os.environ.get("CK_DEP_FLOORS_UNPUBLISHED", "").split():
    name, sep, version = item.partition("@")
    if sep:
        forced.setdefault(name, set()).add(version)

tmp = Path(sys.argv[1])
crate, version = sys.argv[2:4]
workspace = json.loads((tmp / "workspace.json").read_text(encoding="utf-8"))
packaged = json.loads((tmp / "packaged.json").read_text(encoding="utf-8"))["packages"][0]
patch_dirs = json.loads((tmp / "patch-dirs.json").read_text(encoding="utf-8"))
unpub_names = {
    line.split("\t")[0]
    for line in (tmp / "unpublished.tsv").read_text(encoding="utf-8").splitlines()
    if line.strip()
}
members = {
    p["name"]: p["version"] for p in workspace["packages"]
    if p["id"] in workspace["workspace_members"]
}
siblings = defaultdict(set)
for dep in packaged["dependencies"]:
    if dep["kind"] in (None, "build") and dep["name"] in members:
        siblings[dep["name"]].add(dep["req"])

orig_toml = (tmp / f"{crate}-{version}" / "Cargo.toml").read_text(encoding="utf-8")


def with_patches(patches):
    if not patches:
        return orig_toml
    lines = ["\n[patch.crates-io]\n"]
    for name, path in sorted(patches.items()):
        lines.append(f"{name} = {{ path = {json.dumps(path)} }}\n")
    return orig_toml + "".join(lines)


rows_out = []
for name, requirements in sorted(siblings.items()):
    current = members[name]
    url = f"{index}/{index_path(name)}"
    try:
        with urlopen(url, timeout=30) as reply:
            rows = [json.loads(line) for line in reply.read().decode("utf-8").splitlines() if line.strip()]
    except HTTPError as error:
        if error.code != 404:
            raise
        rows = []
    except URLError as error:
        # A file:// index has no HTTP 404; a crate it lacks is a missing file.
        if not isinstance(error.reason, FileNotFoundError):
            raise
        rows = []
    published = sorted({
        row["vers"] for row in rows
        if not row["yanked"] and re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", row["vers"])
    } - forced.get(name, set()), key=version_key)
    older = [v for v in published if version_key(v) < version_key(current)]
    is_unpub = name in unpub_names

    candidates = [(v, "registry") for v in older]
    if is_unpub:
        candidates.append((current, "tree"))
    (tmp / f"{name}.versions").write_text(
        "".join(f"{v}\t{origin}\n" for v, origin in candidates), encoding="utf-8")

    # When trying a published floor of this sibling it must not be patched to the
    # tree, or the tree's higher version would shadow the floor. Other unpublished
    # siblings stay patched so the graph still resolves.
    registry_patches = {k: p for k, p in patch_dirs.items() if k != name}
    (tmp / f"{name}.Cargo.toml.registry").write_text(
        with_patches(registry_patches), encoding="utf-8")
    if is_unpub:
        (tmp / f"{name}.Cargo.toml.tree").write_text(
            with_patches(patch_dirs), encoding="utf-8")

    rows_out.append("\t".join([
        name, current, "; ".join(sorted(requirements)),
        str(len(published)), "1" if is_unpub else "0",
    ]))

(tmp / "siblings").write_text("\n".join(rows_out) + ("\n" if rows_out else ""), encoding="utf-8")

# Features can gate code that calls the sibling without enabling any of its features.
if packaged["features"].keys() - {"default"}:
    (tmp / "all-features").touch()
PY

    cd -- "$tmp/$crate-$version"
    while IFS=$'\t' read -r sibling current requirement published unpub; do
        label="$crate: $sibling (requirement $requirement)"
        if [ "$published" -eq 0 ] && [ "$unpub" = 0 ]; then
            printf '%s: skip, no non-yanked stable version is published\n' "$label"
            continue
        fi

        tested=false
        while IFS=$'\t' read -r floor origin && [ -n "$floor" ]; do
            if [ "$origin" = tree ]; then
                cp "$tmp/$sibling.Cargo.toml.tree" Cargo.toml
                rm -f Cargo.lock
                if ! tree_lock=$(CARGO_TERM_COLOR=never cargo generate-lockfile </dev/null 2>&1); then
                    printf '%s\n%s: could not resolve unpublished tree version %s\n' "$tree_lock" "$label" "$floor" >&2
                    exit 1
                fi
            else
                cp "$tmp/$sibling.Cargo.toml.registry" Cargo.toml
                if [ ! -f "$tmp/normal.$sibling.lock" ] && [ ! -f "$tmp/normal.$sibling.failed" ]; then
                    rm -f Cargo.lock
                    if CARGO_TERM_COLOR=never cargo generate-lockfile </dev/null >/dev/null 2>&1; then
                        cp Cargo.lock "$tmp/normal.$sibling.lock"
                    else
                        # The sibling's own requirement admits no registry version;
                        # cargo update below reports that per floor and skips it.
                        touch "$tmp/normal.$sibling.failed"
                        rm -f Cargo.lock
                    fi
                fi
                if [ -f "$tmp/normal.$sibling.lock" ]; then
                    cp "$tmp/normal.$sibling.lock" Cargo.lock
                else
                    rm -f Cargo.lock
                fi
                if ! update=$(CARGO_TERM_COLOR=never cargo update -p "$sibling" --precise "$floor" </dev/null 2>&1); then
                    # Cargo lists candidate versions on one line and truncates long
                    # lists with ", ...", so check the error kind and requirement name
                    # rather than looking for the floor in that list.
                    if printf '%s\n' "$update" | python3 -c '
import sys

sibling = sys.argv[1]
text = sys.stdin.read()
if f"error: failed to select a version for the requirement `{sibling} = " not in text:
    sys.exit(1)
for line in text.splitlines():
    if line.startswith("candidate versions found which"):
        sys.exit(0)
sys.exit(1)
' "$sibling"; then
                        # This crate, or a sibling that it needs, requires a newer version, so nobody gets this one.
                        continue
                    fi
                    printf '%s\n%s: could not resolve published floor %s\n' "$update" "$label" "$floor" >&2
                    exit 1
                fi
            fi

            # Compile only what this attempt is named for: a [patch] left in place
            # must never silently substitute another version for the floor.
            python3 - "$sibling" "$floor" "$origin" <<'PY'
import re
import sys
from pathlib import Path

sibling, floor, origin = sys.argv[1:4]
text = Path("Cargo.lock").read_text(encoding="utf-8")
found = []
for block in text.split("[[package]]")[1:]:
    name = re.search(r'(?m)^name = "([^"]+)"', block)
    ver = re.search(r'(?m)^version = "([^"]+)"', block)
    src = re.search(r'(?m)^source = "([^"]+)"', block)
    if name and ver and name.group(1) == sibling and ver.group(1) == floor:
        found.append(src.group(1) if src else None)
if origin == "tree":
    ok = bool(found) and all(source is None for source in found)
else:
    ok = bool(found) and all(source is not None and source.startswith("registry+") for source in found)
if not ok:
    sys.exit(f"Cargo.lock resolved {sibling} unexpectedly for {origin} {floor}: {found}")
PY

            if ! cargo check --lib --locked --target-dir "$target_dir" </dev/null ||
                { [ -f "$tmp/all-features" ] &&
                    ! cargo check --lib --locked --target-dir "$target_dir" --all-features </dev/null; }; then
                if [ "$origin" = tree ]; then
                    printf '%s: failed to compile with unpublished tree version %s\n' "$label" "$floor" >&2
                else
                    printf '%s: failed to compile with published floor %s\n' "$label" "$floor" >&2
                fi
                exit 1
            fi
            if [ "$origin" = tree ]; then
                printf '%s: passed with unpublished version %s from this tree\n' "$label" "$floor"
            else
                printf '%s: passed at published floor %s\n' "$label" "$floor"
            fi
            tested=true
            break
        done < "$tmp/$sibling.versions"

        if ! "$tested"; then
            printf '%s: skip, no matching published floor below workspace %s\n' "$label" "$current"
        fi
    done < "$tmp/siblings"
    finished=1
    exit 0
fi

cargo package -p "$crate" --no-verify --allow-dirty
tar -xf "$target_dir/package/$crate-$version.crate" -C "$tmp"
cd -- "$tmp/$crate-$version"
cargo metadata --format-version 1 --no-deps > "$tmp/packaged.json"

python3 - "$tmp" > "$tmp/siblings" <<'PY'
import json
import os
import re
import sys
from collections import defaultdict
from pathlib import Path
from urllib.error import HTTPError, URLError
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

index_base = os.environ.get("CK_DEP_FLOORS_INDEX", "https://index.crates.io").rstrip("/")
for name, requirements in sorted(siblings.items()):
    current = members[name]
    try:
        with urlopen(f"{index_base}/{index_path(name)}", timeout=30) as reply:
            rows = [json.loads(line) for line in reply]
    except HTTPError as error:
        if error.code != 404:
            raise
        rows = []
    except URLError as error:
        # A file:// index has no HTTP 404; a crate it lacks is a missing file.
        if not isinstance(error.reason, FileNotFoundError):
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
                $update == *"candidate versions found which didn't match: $floor"$'\n'* ]]; then
            # This crate, or a sibling that it needs, requires a newer version, so nobody gets this one.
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
