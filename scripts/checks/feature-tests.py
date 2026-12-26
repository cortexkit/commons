#!/usr/bin/env python3
"""Fail when a crate has a feature that no test command turns on.

Code behind a feature that is off by default isn't compiled by the plain workspace tests, and nor are its tests. They then
never run, and every check stays green. So each such feature has to be in a test command of CI and in one of
scripts/gate.sh, or below with the reason why not.

Reads `cargo metadata --no-deps` from standard input and takes the repository's root as its argument (default: the current
directory).
"""
import json
import pathlib
import re
import shlex
import sys

# Nothing tests these.
UNTESTED = {
    ("cortexkit-role-llm-runner-conformance", "test-vectors"):
        "it has no code: it only turns on the feature of the contract crate, which the kit always has on",
}
# Only CI tests these.
CI_ONLY = {
    ("cortexkit-sandbox", "test-support"):
        "its tests need a machine set up for one sandbox, as the sandbox acceptance workflow does",
}


def commands(text):
    """The arguments of every `cargo test` and `cargo nextest archive` in a script or a workflow."""
    lines = text.splitlines()
    for number, line in enumerate(lines):
        start = re.search(r"\bcargo (?:test|nextest archive) ", line)
        if not start or line.lstrip().startswith("#"):
            continue
        command = line[start.end():]
        # A shell command goes on after a backslash, a folded YAML one with the next line's options.
        for following in lines[number + 1:]:
            if not command.endswith("\\") and not re.match(r"\s*(?:-p|--\w[\w-]*) ", following):
                break
            command = command.rstrip("\\") + " " + following.strip()
        yield shlex.split(command)


def turned_on(arguments, features):
    """The (crate, feature) pairs that one command turns on. `features` maps each crate to its features."""
    packages, names, every = set(), [], False
    options = iter(arguments)
    for option in options:
        if option == "--":
            break
        if option == "-p":
            packages.add(next(options).split("@")[0])
        elif option == "--features":
            names += re.split(r"[ ,]+", next(options))
        elif option == "--all-features":
            every = True
        elif option == "--workspace":
            packages.update(features)
    for package in packages & set(features):
        for feature in features[package]:
            if every or feature in names or f"{package}/{feature}" in names:
                yield package, feature


def on_by_default(features):
    found, waiting = set(), ["default"]
    while waiting:
        feature = waiting.pop()
        if feature in features and feature not in found:
            found.add(feature)
            waiting += features[feature]
    return found


def built_by_default(package, dependency):
    """Whether a build of `package` with its default features has `dependency` in it."""
    if not dependency.get("optional"):
        return True
    name = dependency.get("rename") or dependency["name"]
    # `name?/feature` isn't here, because it leaves the dependency off.
    return any(
        value == f"dep:{name}" or value.startswith(f"{name}/")
        for feature in on_by_default(package["features"])
        for value in package["features"][feature]
    )


def problems(metadata, plans):
    features = {package["name"]: package["features"] for package in metadata["packages"]}
    # The workspace tests build a feature too that a member turns on in its dependency on a sibling. An optional dependency
    # that is off turns nothing on, so what it asks for would be built by nobody.
    by_dependency = {
        (dependency["name"], feature)
        for package in metadata["packages"]
        for dependency in package["dependencies"]
        if dependency.get("path") and built_by_default(package, dependency)
        for feature in dependency["features"]
    }
    optional = {
        (package, feature)
        for package, names in features.items()
        for feature in set(names) - on_by_default(names)
        if (package, feature) not in by_dependency
    }
    for plan, (texts, exempt) in plans.items():
        tested = {
            pair for text in texts for arguments in commands(text) for pair in turned_on(arguments, features)
        }
        for package, feature in sorted(optional - tested - set(exempt)):
            yield f"no test command in {plan} turns on the feature {feature} of {package}"
        for package, feature in sorted(set(exempt) & tested | set(exempt) - optional):
            yield f"{pathlib.Path(__file__).name} excuses {package}/{feature} in {plan} without need"


def main():
    root = pathlib.Path(sys.argv[1] if len(sys.argv) > 1 else ".")
    workflows = sorted((root / ".github/workflows").glob("*.yml"))
    plans = {
        "CI": ([path.read_text() for path in [*workflows, root / "scripts/ci-nextest.sh"]], UNTESTED),
        "scripts/gate.sh": ([(root / "scripts/gate.sh").read_text()], {**UNTESTED, **CI_ONLY}),
    }
    found = list(problems(json.load(sys.stdin), plans))
    print("\n".join(found) or "every feature is in a test command of CI and of scripts/gate.sh")
    sys.exit(bool(found))


if __name__ == "__main__":
    main()
