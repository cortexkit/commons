#!/usr/bin/env python3
"""Refuse requirements on sibling crates that break or change once the crates are published.

A requirement must not be lower than what another sibling already needs.

Say A needs C 0.1.2 and B 0.3.0, and B 0.3.0 needs C 0.1.5. Nobody can use A with C 0.1.2, so A's requirement is wrong.
In the workspace it still builds, because Cargo takes C from its path. Without this check it is found only when A is
being published, after its siblings are already out.

And a conformance kit must require exactly the current version of its contract crate. With a range, a later release of the
contract would change what an already published kit checks.

Reads `cargo metadata --no-deps` from standard input. Development dependencies don't count: consumers never see them.
"""
import json
import re
import sys


def floor(requirement):
    """The lowest version a caret, exact or >= requirement admits; None for any other form."""
    match = re.match(r"\s*(?:\^|=|>=)?\s*(\d+)(?:\.(\d+))?(?:\.(\d+))?", requirement)
    return tuple(int(part or 0) for part in match.groups()) if match else None


def problems(metadata):
    crates = {package["name"]: package for package in metadata["packages"]}
    needs = {
        name: {
            dependency["name"]: floor(dependency["req"])
            for dependency in package["dependencies"]
            if dependency["kind"] != "dev" and dependency["name"] in crates and dependency["req"] != "*"
        }
        for name, package in crates.items()
    }
    for name, own in sorted(needs.items()):
        for sibling, lowest in sorted(own.items()):
            if lowest is None:
                continue
            # Only a requirement on the sibling's current version brings in what that version needs.
            for through, through_lowest in sorted(own.items()):
                current = tuple(int(part) for part in crates[through]["version"].split("-")[0].split("."))
                needed = needs[through].get(sibling)
                if through_lowest == current and needed and needed > lowest:
                    wanted = ".".join(map(str, needed))
                    yield f"{name}: raise {sibling} to {wanted}; {through} {crates[through]['version']} needs it"


def loose_kits(metadata):
    crates = {package["name"]: package for package in metadata["packages"]}
    for name, kit in sorted(crates.items()):
        contract = crates.get(name[: -len("-conformance")]) if name.endswith("-conformance") else None
        if contract is None:
            continue
        wanted = f"={contract['version']}"
        requirements = [
            dependency["req"]
            for dependency in kit["dependencies"]
            if dependency["name"] == contract["name"] and dependency["kind"] != "dev"
        ]
        for requirement in requirements or ["no version"]:
            if requirement != wanted:
                yield f"{name}: require {contract['name']} {wanted}, not {requirement}"


if __name__ == "__main__":
    metadata = json.load(sys.stdin)
    found = [*problems(metadata), *loose_kits(metadata)]
    print("\n".join(found) or "sibling requirements are high enough, and every kit pins its contract")
    sys.exit(bool(found))
