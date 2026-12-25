#!/usr/bin/env python3
"""Download full-file git clarification texts that are missing from the action's texts/ folder.

Run it from the checkout of a program that uses the clarification file, so Cargo
metadata can find each crate's repository and commit:

    python3 path/to/texts.py licenses/about-clarify.toml
"""

import argparse
import hashlib
import json
import sys
from pathlib import Path

import notices
from common import NoticesError


def metadata_packages(manifests):
    """Return every package Cargo resolves for the given Cargo.toml files (or the current directory)."""
    packages = {}
    for manifest in list(manifests) or [None]:
        args = ["cargo", "metadata", "--format-version", "1", "--locked"]
        if manifest is not None:
            args += ["--manifest-path", str(manifest)]
        for package in json.loads(notices.command(args).stdout)["packages"]:
            packages[package["id"]] = package
    return list(packages.values())


def is_stored(directory, checksum):
    path = directory / f"{checksum}.txt"
    return path.is_file() and hashlib.sha256(path.read_bytes()).hexdigest() == checksum


def add_texts(path, manifests=()):
    """Add the missing full-file git texts of `path` to `notices.STORED_TEXTS_DIR` and return their paths."""
    path = Path(path)
    accepted = set(notices.load_toml(notices.ACTION_DIR / "about.toml")["accepted"])
    clarifications = notices.load_clarifications(path, accepted)
    directory = notices.STORED_TEXTS_DIR

    missing = {}
    for crate in sorted(clarifications):
        clarification = clarifications[crate]
        for file in clarification.get("git", []):
            if "start" in file or "end" in file:
                # The checksum covers only a section, while notices print the whole file.
                print(f"texts: {crate}: {file['path']} pins only a section; left to download", file=sys.stderr)
                continue
            checksum = file["checksum"].lower()
            if not is_stored(directory, checksum):
                missing.setdefault(checksum, []).append((crate, clarification, file["path"]))

    if not missing:
        return []

    packages = metadata_packages(manifests)
    directory.mkdir(parents=True, exist_ok=True)
    written = []
    for checksum in sorted(missing):
        entries = missing[checksum]
        label = entries[0][0]
        candidates = []
        seen = set()
        for crate, clarification, filename in entries:
            for package in packages:
                key = (crate, package["id"])
                if package["name"] == crate and key not in seen:
                    seen.add(key)
                    candidates.append((package, clarification, filename))
        candidates.sort(key=lambda item: item[0]["id"])
        text = None
        detail = f"no package named {label} in Cargo metadata (run from the program's checkout)"
        for package, clarification, filename in candidates:
            try:
                candidate = notices.clarified_git_text(package, clarification, filename)
            except (NoticesError, OSError, ValueError) as error:
                detail = str(error)
                continue
            if hashlib.sha256(candidate.encode("utf-8")).hexdigest() == checksum:
                text = candidate
                break
            detail = f"downloaded text for {notices.crate_label(package)} has a different SHA-256"
        if text is None:
            raise NoticesError(f"cannot add {label}'s text {checksum}: {detail}")
        destination = directory / f"{checksum}.txt"
        destination.write_bytes(text.encode("utf-8"))
        written.append(destination)
    return written


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("clarify", type=Path, help="an about-clarify.toml file (run from the program's checkout)")
    parser.add_argument("--manifest-path", action="append", type=Path, default=[],
                        help="Cargo.toml to resolve packages from, repeatable (default: current directory)")
    options = parser.parse_args(argv)
    try:
        written = add_texts(options.clarify, options.manifest_path)
    except (NoticesError, OSError, ValueError) as error:
        print(f"texts: {error}", file=sys.stderr)
        return 1
    for path in written:
        print(path)
    return 0


if __name__ == "__main__":
    sys.exit(main())
