#!/usr/bin/env python3
"""Packages every crate whose version crates.io doesn't have yet, the way its release will.

A crate can build and test in this workspace and still fail to package: Cargo then resolves its
siblings from crates.io, with the versions Cargo.lock pins, and two pins can contradict each other.
Without this check that shows only in the release, after the version's tag is pushed.

The crates are packaged together, so one of them may need another's version that isn't published yet.
"""
import concurrent.futures
import json
import subprocess
import sys
import time
import urllib.error
import urllib.request

INDEX = "https://index.crates.io"


def index_path(name):
    name = name.lower()
    if len(name) < 4:
        return f"{len(name)}/{name}" if len(name) < 3 else f"3/{name[0]}/{name}"
    return f"{name[:2]}/{name[2:4]}/{name}"


def published(name):
    """The versions crates.io has of a crate; none when it doesn't know the crate."""
    for attempt in range(4):
        try:
            with urllib.request.urlopen(f"{INDEX}/{index_path(name)}", timeout=20) as reply:
                return {json.loads(line)["vers"] for line in reply.read().decode().splitlines() if line}
        except urllib.error.HTTPError as error:
            if error.code == 404:
                return set()
            problem = error
        except (urllib.error.URLError, TimeoutError, ConnectionError) as error:
            problem = error
        time.sleep(3 * (attempt + 1))
    raise RuntimeError(f"could not ask crates.io for the versions of {name}: {problem}")


def main():
    metadata = json.loads(subprocess.run(
        ["cargo", "metadata", "--no-deps", "--format-version", "1"], check=True, stdout=subprocess.PIPE).stdout)
    publishable = [crate for crate in metadata["packages"]
                   if crate["publish"] is None or "crates-io" in crate["publish"]]
    with concurrent.futures.ThreadPoolExecutor(16) as pool:
        known = pool.map(published, [crate["name"] for crate in publishable])
        waiting = [crate for crate, versions in zip(publishable, known) if crate["version"] not in versions]
    if not waiting:
        print("Every publishable version is on crates.io already.")
        return
    print("Not on crates.io yet: " + ", ".join(f"{crate['name']} {crate['version']}" for crate in waiting))
    # --allow-dirty lets the check run before a commit; the release packages the tagged commit.
    command = ["cargo", "package", "--quiet", "--no-verify", "--allow-dirty"]
    for crate in waiting:
        command += ["-p", f"{crate['name']}@{crate['version']}"]
    sys.exit(subprocess.run(command).returncode)


main()
