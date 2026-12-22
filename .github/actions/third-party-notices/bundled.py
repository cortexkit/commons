"""Find other people's code inside Rust crates, using the table in bundled.toml."""

import os
import re
import tomllib
from fnmatch import fnmatchcase
from pathlib import Path

from common import Component, NoticesError, contained_file, text_file


TABLE = Path(__file__).resolve().parent / "bundled.toml"
COMPILED = {".c", ".cc", ".cpp", ".cxx", ".m", ".mm", ".s", ".asm"}
LIBRARIES = {".a", ".lib", ".dll", ".so", ".dylib", ".o", ".obj"}
# Directories whose content doesn't end up in a program that uses the crate.
NOT_SHIPPED = {"test", "tests", "testdata", "test-data", "test-vectors", "example", "examples", "bench", "benches", "fuzz",
               "node_modules", ".git", "target"}
# Build scripts of -sys crates that download a library have one of these.
DOWNLOADERS = {"ureq", "reqwest", "attohttpc", "minreq", "curl", "download-cef"}


class BundledCode:
    def __init__(self, path=TABLE):
        with path.open("rb") as file:
            table = tomllib.load(file)
        self.reviewed = frozenset(table["reviewed-licenses"])
        self.entries = table["crate"]
        for entry in self.entries:
            if not entry.get("note") or not (entry.get("covered") or entry.get("missing") or entry.get("component")):
                raise NoticesError(f"{path.name}: {entry.get('names')} needs a note and covered, missing or component")

    def entry(self, package):
        return next((entry for entry in self.entries
                     if any(fnmatchcase(package["name"], name) for name in entry["names"])), None)

    def ignored(self, package):
        """Files that must not be taken for a license of the crate itself."""
        entry = self.entry(package) or {}
        return tuple(entry.get("ignore", ())) + tuple(part["text"]["file"] for part in entry.get("component", ()))

    def components(self, package, features):
        entry = self.entry(package) or {}
        root = Path(package["manifest_path"]).resolve().parent
        result = []
        for part in entry.get("component", ()):
            if "features" in part and not features.intersection(part["features"]):
                continue
            if part.get("optional") and not (root / part["text"]["file"]).is_file():
                continue
            try:
                result.append(read_component(package, root, part))
            except NoticesError as error:
                raise NoticesError(f"{package['name']} {package['version']}: {error}; the package changed, so update "
                                   f"its entry in {TABLE.name} of the third-party-notices action") from error
        return result

    def warning(self, package, component_files, source_only=False):
        entry = self.entry(package)
        label = f"{package['name']} {package['version']}"
        if entry is None:
            found = "source code for another crate's build script" if source_only else compiled_code(package)
            if not found:
                return None
            return (f"{label} may put code into the program that its license text doesn't cover ({found}), and "
                    f"{TABLE.name} doesn't know this crate. Check it, list what is missing in licenses/components.json, "
                    "and report the crate so the table can cover it")
        if entry.get("missing") and entry.get("answered-by") not in component_files:
            return f"{label}: {entry['missing']}. List it in licenses/components.json"
        return None


def read_match(root, rule):
    text = text_file(contained_file(root, rule["file"]))
    match = re.search(rule["pattern"], text)
    if not match:
        raise NoticesError(f"cannot find {rule['pattern']!r} in {rule['file']}")
    return ".".join(match.groups())


def read_text(root, rule):
    path = contained_file(root, rule["file"])
    if not path.is_file():
        raise NoticesError(f"missing {rule['file']}")
    data = path.read_bytes()
    try:
        text = data.decode("utf-8")
    except UnicodeDecodeError:
        text = data.decode("latin-1")
    if "start" in rule or "end" in rule:
        start = text.find(rule.get("start", ""))
        end = text.find(rule.get("end", ""), start) + len(rule["end"]) if "end" in rule else len(text)
        if start < 0 or end < start + len(rule.get("end", "")):
            raise NoticesError(f"cannot find the license section in {rule['file']}")
        section = text[start:end]
        # Without the comment marks at the start of each line, but with its indentation.
        text = "\n".join(re.sub(r"^\s*(?:/?\*+|//+|;+)(?: |$)", "", line).rstrip() for line in section.splitlines()) + "\n"
    if not text.strip():
        raise NoticesError(f"no license text in {rule['file']}")
    return text


def read_component(package, root, part):
    version = read_match(root, part["version"]) if "version" in part else ""
    notes = part.get("notes", ())
    if "year" in part:
        year = read_match(root, part["year"])
        notes = [note.replace("{year}", year) for note in notes]
    return Component(part["name"], version, part["license"], part["source"], read_text(root, part["text"]),
                     notes=tuple(notes))


def compiled_code(package):
    """Describe code other than Rust that the package compiles or links, or return None."""
    if not any("custom-build" in target["kind"] for target in package.get("targets", ())):
        return None
    root = Path(package["manifest_path"]).resolve().parent
    for folder, dirs, files in os.walk(root):
        dirs[:] = sorted(name for name in dirs if name.lower() not in NOT_SHIPPED)
        for name in sorted(files):
            if Path(name).suffix.lower() in COMPILED | LIBRARIES:
                return (Path(folder) / name).relative_to(root).as_posix()
    if re.search(r"[-_](?:sys|src)\d*$", package["name"]):
        for dependency in package.get("dependencies", ()):
            if dependency.get("kind") == "build" and dependency["name"] in DOWNLOADERS:
                return f"a download with {dependency['name']}"
    return None
