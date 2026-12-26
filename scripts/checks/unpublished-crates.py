#!/usr/bin/env python3
"""Lists publishable workspace crates whose version crates.io doesn't have yet.

Prints one line per such crate: its name, its version and the directory of its
manifest, separated by tabs.

`CK_DEP_FLOORS_INDEX` overrides the sparse index URL (default: https://index.crates.io).
`CK_DEP_FLOORS_UNPUBLISHED` is a space-separated list of `crate@version` pairs to treat
as unpublished even when the index lists them. Both let tests run without crates.io
and let a release be rehearsed before its tags are pushed.
"""
import concurrent.futures
import json
import os
import subprocess
import time
import urllib.error
import urllib.request

INDEX = os.environ.get("CK_DEP_FLOORS_INDEX", "https://index.crates.io").rstrip("/")


def index_path(name):
    name = name.lower()
    if len(name) < 3:
        return f"{len(name)}/{name}"
    if len(name) == 3:
        return f"3/{name[0]}/{name}"
    return f"{name[:2]}/{name[2:4]}/{name}"


def published_versions(name):
    """The versions the index lists of a crate, yanked ones included; empty when it has none."""
    url = f"{INDEX}/{index_path(name)}"
    for attempt in range(4):
        try:
            with urllib.request.urlopen(url, timeout=30) as reply:
                return {
                    json.loads(line)["vers"]
                    for line in reply.read().decode("utf-8").splitlines()
                    if line.strip()
                }
        except urllib.error.HTTPError as error:
            if error.code == 404:
                return set()
            problem = error
        except urllib.error.URLError as error:
            # A file:// stand-in reports an unknown crate as a missing file, not a 404.
            if isinstance(error.reason, FileNotFoundError):
                return set()
            problem = error
        except (TimeoutError, ConnectionError) as error:
            problem = error
        time.sleep(3 * (attempt + 1))
    raise RuntimeError(f"could not ask the index for the versions of {name}: {problem}")


def forced_unpublished():
    forced = {}
    for item in os.environ.get("CK_DEP_FLOORS_UNPUBLISHED", "").split():
        name, sep, version = item.partition("@")
        if sep and name and version:
            forced.setdefault(name, set()).add(version)
    return forced


def main():
    metadata = json.loads(subprocess.run(
        ["cargo", "metadata", "--no-deps", "--format-version", "1"],
        check=True, stdout=subprocess.PIPE, text=True).stdout)
    forced = forced_unpublished()
    publishable = [
        crate for crate in metadata["packages"]
        if crate["id"] in metadata["workspace_members"]
        and (crate["publish"] is None or "crates-io" in crate["publish"])
    ]
    with concurrent.futures.ThreadPoolExecutor(16) as pool:
        known = list(pool.map(published_versions, [crate["name"] for crate in publishable]))
    rows = []
    for crate, versions in zip(publishable, known):
        versions = versions - forced.get(crate["name"], set())
        if crate["version"] not in versions:
            rows.append((
                crate["name"],
                crate["version"],
                os.path.dirname(crate["manifest_path"]),
            ))
    for row in sorted(rows):
        print("\t".join(row))


if __name__ == "__main__":
    main()
