#!/usr/bin/env python3
"""Generate and verify third-party notices for a release archive."""

import argparse
import hashlib
import io
import json
import os
import platform
import re
import stat
import string
import subprocess
import sys
import tarfile
import tempfile
import tomllib
import urllib.request
import zipfile
from collections import defaultdict
from dataclasses import dataclass, field
from html.parser import HTMLParser
from pathlib import Path, PurePosixPath
from urllib.parse import quote, urlsplit


ACTION_DIR = Path(__file__).resolve().parent
NOTICE_NAME = "THIRD-PARTY-NOTICES.md"
ABOUT_VERSION = "0.9.3"
RELEASE_URL = f"https://github.com/EmbarkStudios/cargo-about/releases/download/{ABOUT_VERSION}"
# SHA-256 digests of the archives on the official cargo-about release.
ARCHIVES = {
    ("Linux", "x64"): (
        "x86_64-unknown-linux-musl",
        "3ad1e94ea1e63d69d1961f4fb15ccbbe9575d906111f96d2cb4dce6df48f71b4",
    ),
    ("Linux", "arm64"): (
        "aarch64-unknown-linux-musl",
        "eb4d9ff6ebd2518152a8308729431a04b3836e71d2bd5ead7aea69f91a71162e",
    ),
    ("Darwin", "arm64"): (
        "aarch64-apple-darwin",
        "45520df8680978a6e7c4023ace0e3f311c73efc208cd68e5a7f4ed4822fa0349",
    ),
    ("Windows", "x64"): (
        "x86_64-pc-windows-msvc",
        "9e2942533ef1c592c4a70bdb384cae1550a3f5fc9ae40379b6662e3d2f16fe02",
    ),
    ("Windows", "arm64"): (
        "aarch64-pc-windows-msvc",
        "f05a79c38eeffa45098091f6325682ef0801a1078b4e706e024585fa2bfb641b",
    ),
}
LLVM = "Apache-2.0 WITH LLVM-exception"
APACHE = "Apache-2.0"
# SPDX license-list-data v3.26.0, text/MPL-2.0.txt.
MPL_SHA256 = "66a3107d5ad6a058aab753eaac2047ccb2ed0e39465dd0fe5844da3e300d5172"
# Both paragraphs of the SPDX LLVM exception must be present in the package text.
LLVM_EXCEPTION = """
As an exception, if, as a result of your compiling your source code, portions of this
Software are embedded into an Object form of such source code, you may redistribute
such embedded portions in such Object form without complying with the conditions of
Sections 4(a), 4(b) and 4(d) of the License.

In addition, if you combine or link compiled forms of this Software with software
that is licensed under the GPLv2 ("Combined Software") and if a court of competent
jurisdiction determines that the patent provision (Section 3), the indemnity
provision (Section 9) or other Section of the License conflicts with the conditions
of the GPLv2, you may retroactively and prospectively choose to deem waived or
otherwise exclude such Section(s) of the License, but only in their entirety and
only with respect to the Combined Software.
"""


class NoticesError(Exception):
    """An input or dependency that makes the release notices incomplete."""


@dataclass
class LicenseSelection:
    texts: dict[str, set[str]]
    unmatched: dict[str, str] | None = None
    standard: dict[str, tuple[str, ...]] = field(default_factory=dict)


@dataclass
class StdEntry:
    name: str
    version: str = ""
    expression: str = ""
    url: str = ""
    copyright: list[str] = field(default_factory=list)
    authors: str = ""
    notices: list[tuple[str, str]] = field(default_factory=list)


class StdCopyrightParser(HTMLParser):
    sections = ("in-tree-files", "out-of-tree-dependencies")
    blocks = {"h2", "h3", "p", "summary", "pre"}

    def __init__(self):
        super().__init__(convert_charrefs=True)
        self.tag = None
        self.section = None
        self.seen_sections = []
        self.entries = []
        self.entry = None
        self.detail = None
        self.depth = 0
        self.parents = {}
        self.parts = []
        self.attrs = {}
        self.paths = []
        self.path_parts = None

    def handle_starttag(self, tag, attrs):
        if tag == "div":
            self.depth += 1
        if tag == "details" and self.section in self.sections:
            self.finish_block()
            if self.entry is None or self.detail is not None:
                raise NoticesError("unexpected license details")
            self.detail = {}
        if tag in self.blocks:
            self.finish_block()
            self.tag, self.attrs, self.parts = tag, dict(attrs), []
            self.paths = []
        if tag == "code" and self.tag == "p":
            self.path_parts = []

    def handle_endtag(self, tag):
        if tag == "code" and self.path_parts is not None:
            self.paths.append("".join(self.path_parts).strip())
            self.path_parts = None
        if self.tag == tag:
            self.finish_block()
        if tag == "details" and self.section in self.sections:
            if self.entry is None or not self.detail or self.detail.keys() != {"summary", "pre"}:
                raise NoticesError("license details lack a filename or text")
            self.entry.notices.append((self.detail["summary"], self.detail["pre"]))
            self.detail = None
        if tag == "div":
            self.parents.pop(self.depth, None)
            self.depth -= 1
            if self.section == self.sections[0]:
                self.entry = self.parents[max(self.parents)] if self.parents else None

    def handle_data(self, data):
        if self.tag is not None:
            self.parts.append(data)
        if self.path_parts is not None:
            self.path_parts.append(data)

    def finish_block(self):
        tag, self.tag = self.tag, None
        raw = "".join(self.parts)
        value = " ".join(raw.split())
        if tag == "h2":
            self.section = self.attrs.get("id")
            self.entry = None
            if self.section in self.sections:
                self.seen_sections.append(self.section)
            return
        if not tag or self.section not in self.sections:
            return
        if tag == "h3" and self.section == self.sections[1]:
            heading = value.removeprefix("📦").strip()
            match = re.fullmatch(r"([A-Za-z0-9_-]+)-(\d+\.\d+\.\d+[-+\w.]*)", heading)
            if not match:
                raise NoticesError(f"cannot read crate name and version: {value}")
            self.entry = StdEntry(match[1], match[2])
            self.entries.append(self.entry)
        elif tag in {"summary", "pre"}:
            if self.detail is None or tag in self.detail or not value:
                raise NoticesError("cannot read license details")
            # Remove the HTML template's padding, not the contents of the notice.
            self.detail[tag] = value if tag == "summary" else re.sub(r"\n[ \t]+\Z", "", raw.removeprefix("\n"))
        elif tag == "p":
            key, _, content = value.partition(":")
            content = content.strip()
            if key == "File/Directory" and self.section == self.sections[0]:
                parent = self.parents[max(self.parents)].name if self.parents else "."
                if self.depth in self.parents:
                    raise NoticesError("expected a separate block for each in-tree file or directory")
                paths = self.paths or ([content] if content else [])
                name = ", ".join((PurePosixPath(parent) / path).as_posix() for path in paths)
                if not name:
                    # The toolchain can retain a group's copyright even when no path is listed.
                    name = f"{parent} (in-tree files not named by the toolchain)"
                self.entry = StdEntry(name)
                self.parents[self.depth] = self.entry
                self.entries.append(self.entry)
            elif key in {"URL", "License", "Authors", "Copyright"}:
                if self.entry is None:
                    raise NoticesError(f"{key} does not belong to an entry")
                if key == "Copyright":
                    self.entry.copyright.append(content)
                else:
                    attr = "expression" if key == "License" else key.lower()
                    if getattr(self.entry, attr):
                        raise NoticesError(f"duplicate {key} for {self.entry.name}")
                    setattr(self.entry, attr, content)
        else:
            raise NoticesError(f"unexpected <{tag}> in {self.section}")

    def read_entries(self, html):
        self.feed(html)
        self.close()
        if (self.tag is not None or self.detail is not None or tuple(self.seen_sections) != self.sections
                or not any(e.version for e in self.entries) or not any(not e.version for e in self.entries)):
            raise NoticesError("expected both in-tree files and out-of-tree crates with complete notices")
        for entry in self.entries:
            if not entry.expression or (entry.version and not web_url(entry.url)):
                raise NoticesError(f"missing license expression or crate URL for {entry.name}")
        return self.entries


def install_cargo_about(directory, archive_cache=None):
    system = platform.system()
    machine = platform.machine().lower()
    arch = {"x86_64": "x64", "amd64": "x64", "aarch64": "arm64"}.get(machine, machine)
    if system == "Windows" and os.environ.get("RUNNER_ARCH") == "ARM64":
        arch = "arm64"
    if (system, arch) not in ARCHIVES:
        raise NoticesError(
            f"no pinned cargo-about archive for {system}/{machine}; "
            "generate and check on a supported runner using the shipped target triple"
        )
    triple, digest = ARCHIVES[system, arch]
    release = f"cargo-about-{ABOUT_VERSION}-{triple}"
    filename = f"{release}.tar.gz"
    cached = archive_cache / filename if archive_cache is not None else None
    if cached is not None and cached.is_file():
        data = cached.read_bytes()
    else:
        with urllib.request.urlopen(f"{RELEASE_URL}/{filename}", timeout=60) as response:
            data = response.read()
    if hashlib.sha256(data).hexdigest() != digest:
        raise NoticesError(f"SHA-256 mismatch for {filename}")
    if cached is not None and not cached.is_file():
        cached.parent.mkdir(parents=True, exist_ok=True)
        cached.write_bytes(data)

    executable = "cargo-about.exe" if system == "Windows" else "cargo-about"
    with tarfile.open(fileobj=io.BytesIO(data), mode="r:gz") as archive:
        try:
            member = archive.getmember(str(PurePosixPath(release, executable)))
        except KeyError as error:
            raise NoticesError(f"{release}.tar.gz does not contain {executable}") from error
        source = archive.extractfile(member) if member.isfile() else None
        if source is None:
            raise NoticesError(f"{release}.tar.gz does not contain a regular {executable}")
        binary = directory / executable
        with source:
            binary.write_bytes(source.read())
    binary.chmod(0o755)
    return binary


def command(args, env=None):
    result = subprocess.run(args, capture_output=True, encoding="utf-8", env=env)
    if result.returncode:
        detail = result.stderr.strip() or result.stdout.strip()
        raise NoticesError(f"{args[0]} exited with code {result.returncode}:\n{detail}")
    return result


def load_toml(path):
    with path.open("rb") as file:
        return tomllib.load(file)


def contained_file(root, name):
    path = Path(name)
    if path.anchor or not path.parts or ".." in path.parts or "\\" in name:
        raise NoticesError(f"path {name!r} must be relative to {root.name}/")
    full_path = (root / path).resolve()
    if not full_path.is_relative_to(root.resolve()):
        raise NoticesError(f"path {name!r} points outside {root.name}/")
    return full_path


def text_file(path):
    if not path.is_file():
        raise NoticesError(f"missing text file: {path}")
    text = path.read_bytes().decode("utf-8")
    if not text.strip():
        raise NoticesError(f"empty text file: {path}")
    return text


def web_url(url):
    parsed = urlsplit(url)
    return parsed.scheme in {"http", "https"} and bool(parsed.hostname) and not parsed.username


def load_components(directory, accepted):
    path = directory / "components.json"
    if not path.is_file():
        raise NoticesError(f"missing {path}; add a JSON array, or [] if there are no other components")
    entries = json.loads(path.read_text(encoding="utf-8"))
    if not isinstance(entries, list):
        raise NoticesError(f"{path} must contain a JSON array")
    components = set()
    for index, entry in enumerate(entries, start=1):
        fields = {"name", "version", "license", "source", "text_file"}
        if (not isinstance(entry, dict) or set(entry) != fields
                or not all(isinstance(value, str) and value.strip() for value in entry.values())):
            raise NoticesError(f"{path} entry {index} needs nonempty strings: {', '.join(sorted(fields))}")
        name, version, license_id, source, name_on_disk = (entry[key] for key in (
            "name", "version", "license", "source", "text_file"
        ))
        if license_id not in accepted:
            raise NoticesError(f"{name} {version}: license {license_id} is not accepted")
        if not web_url(source):
            raise NoticesError(f"{name} {version}: source must be an HTTP(S) URL")
        text = text_file(contained_file(directory, name_on_disk))
        components.add((name, version, license_id, source, text))
    return sorted(components)


def expression_tokens(expression):
    expression = expression.replace("/", " OR ")
    return re.findall(r"[^\s()]+\s+WITH\s+[^\s()]+|[^\s()]+|[()]", expression)


def satisfies(expression, licenses):
    """Check cargo-about's selected IDs, which omit any SPDX exception suffix."""
    tokens = iter([*expression_tokens(expression), None])
    current = next(tokens)

    def consume():
        nonlocal current
        token = current
        current = next(tokens, None)
        return token

    def atom():
        token = consume()
        if token == "(":
            value = disjunction()
            if consume() != ")":
                raise NoticesError(f"invalid license expression: {expression}")
            return value
        if token is None or token in {")", "AND", "OR"}:
            raise NoticesError(f"invalid license expression: {expression}")
        return " ".join(token.split()) in licenses

    def conjunction():
        value = atom()
        while current == "AND":
            consume()
            value = atom() and value
        return value

    def disjunction():
        value = conjunction()
        while current == "OR":
            consume()
            value = conjunction() or value
        return value

    value = disjunction()
    if current is not None:
        raise NoticesError(f"invalid license expression: {expression}")
    return value


def std_licenses(entry, policy):
    # Remove a lower-priority license whenever the remaining set still satisfies the expression.
    accepted = set(policy)
    if not satisfies(entry.expression, accepted):
        raise NoticesError(f"Rust standard library {entry.name} {entry.version}: "
                           f"license {entry.expression} is not accepted")
    for license_id in reversed(policy):
        without = accepted - {license_id}
        if satisfies(entry.expression, without):
            accepted = without
    return tuple(license_id for license_id in policy if license_id in accepted)


def std_filename_license(filename, expression, policy):
    stem = PurePosixPath(filename).name.lower().removesuffix(".txt").removesuffix(".md")
    stem = re.sub(r"[\s_-]+", "-", stem).removeprefix("license-")
    names = {license_id.lower().replace(" with ", "-with-"): license_id for license_id in policy}
    names.update({"apache": APACHE, "boost": "BSL-1.0"})
    for prefix in ("bsd", "unicode"):
        ids = [token for token in expression_tokens(expression) if token.lower().startswith(prefix + "-")]
        if len(set(ids)) == 1:
            names[prefix] = ids[0]
    for name in sorted(names, key=lambda value: (-len(value), value)):
        if stem == name or stem.startswith(name + "-"):
            return names[name]
    return None


def std_default_text(directory, entry, license_id):
    path = directory / "licenses" / f"{license_id}.txt"
    if path.is_file():
        return text_file(path)
    if license_id == "MPL-2.0":
        fallback = (ACTION_DIR / "MPL-2.0.txt").read_bytes()
        if hashlib.sha256(fallback).hexdigest() != MPL_SHA256:
            raise NoticesError("SHA-256 mismatch for bundled MPL-2.0.txt")
        return fallback.decode("utf-8")
    raise NoticesError(f"Rust standard library {entry.name} {entry.version}: "
                       f"missing text for {license_id}; active toolchain lacks {path}")


def std_entry_texts(directory, entry, policy, selected):
    supplemental = []
    licenses = []
    for name, text in entry.notices:
        basename = PurePosixPath(name).name.lower()
        dest = supplemental if re.match(r"(?:authors|copyrights?|notice)(?:$|[-_.])", basename) else licenses
        dest.append((name, text))
    if not licenses:
        parts = [text for license_id in selected
                 for text in ((APACHE, "LLVM-exception") if license_id == LLVM else (license_id,))]
        return ([std_default_text(directory, entry, license_id) for license_id in parts]
                + [text for _, text in supplemental], bool(entry.version), False)

    matched = defaultdict(set)
    for name, text in licenses:
        license_id = std_filename_license(name, entry.expression, policy)
        if license_id in selected:
            matched[license_id].add(text)
    if LLVM in selected:
        exceptions = llvm_exception_files(text for _, text in entry.notices)
        if not exceptions or not matched[LLVM]:
            raise NoticesError(f"Rust standard library {entry.name} {entry.version}: "
                               f"missing Apache text or the complete LLVM exception for {LLVM}")
        matched[LLVM].update(exceptions)
    if not all(matched[license_id] for license_id in selected):
        return [text for _, text in entry.notices], False, True
    return ([text for license_id in selected for text in sorted(matched[license_id])]
            + [text for _, text in supplemental], False, False)


def load_standard_library(policy):
    rust_env = {**os.environ, "RUSTUP_AUTO_INSTALL": "0"}
    version = command(["rustc", "--version"], env=rust_env).stdout.split()
    if len(version) < 2 or version[0] != "rustc":
        raise NoticesError("cannot read the active toolchain version from rustc --version")
    sysroot = Path(command(["rustc", "--print", "sysroot"], env=rust_env).stdout.strip())
    directory = sysroot / "share" / "doc" / "rust"
    path = directory / "COPYRIGHT-library.html"
    if not path.is_file():
        raise NoticesError(f"active Rust {version[1]} toolchain lacks {path}; use a toolchain that ships this file")
    try:
        entries = StdCopyrightParser().read_entries(path.read_text(encoding="utf-8"))
    except (NoticesError, OSError, UnicodeError) as error:
        raise NoticesError(f"cannot read Rust standard-library copyright file {path}: {error}") from error
    resolved = []
    for entry in sorted(entries, key=lambda e: (bool(e.version), e.name, e.version)):
        try:
            selected = std_licenses(entry, policy)
        except NoticesError as error:
            raise NoticesError(f"{path}: {error}") from error
        texts, standard, unmatched = std_entry_texts(directory, entry, policy, selected)
        resolved.append((entry, selected, texts, standard, unmatched))
    return version[1], resolved


def load_clarifications(path, accepted):
    if not path.exists():
        return {}
    clarifications = {}
    for crate, config in load_toml(path).items():
        if not isinstance(config, dict) or set(config) != {"clarify"}:
            raise NoticesError(f"{path}: {crate}: only [crate.clarify] entries are allowed")
        clarification = config["clarify"]
        if (not isinstance(clarification, dict)
                or set(clarification) - {"license", "files", "git", "override-git-commit"}
                or not isinstance(clarification.get("license"), str)
                or not (clarification.get("files") or clarification.get("git"))):
            raise NoticesError(f"{path}: {crate}: clarification needs a license and checksummed files")
        expression = clarification["license"]
        if not satisfies(expression, accepted):
            raise NoticesError(f"{path}: {crate}: license {expression} is not accepted")
        commit = clarification.get("override-git-commit")
        if commit is not None and (not isinstance(commit, str) or not re.fullmatch(r"[0-9a-f]{40}", commit)):
            raise NoticesError(f"{path}: {crate}: override-git-commit must be a full Git commit hash")
        for field in ("files", "git"):
            files = clarification.get(field, [])
            if not isinstance(files, list):
                raise NoticesError(f"{path}: {crate}: {field} must be an array of tables")
            for file in files:
                if (not isinstance(file, dict) or set(file) - {"path", "checksum", "license", "start", "end"}
                        or not {"path", "checksum"} <= file.keys()
                        or not all(isinstance(value, str) and value for value in file.values())
                        or not re.fullmatch(r"[0-9a-fA-F]{64}", file["checksum"])):
                    raise NoticesError(f"{path}: {crate}: each file needs a path and SHA-256 checksum")
                license_id = file.get("license")
                if license_id is not None and license_id not in accepted:
                    raise NoticesError(f"{path}: {crate}: license {license_id} is not accepted")
        clarifications[crate] = clarification
    return clarifications


def crate_label(package):
    return f"{package['name']} {package['version']}"


def crate_root(package):
    return Path(package["manifest_path"]).resolve().parent


def crates_io(package):
    return package.get("source") in {
        "registry+https://github.com/rust-lang/crates.io-index",
        "sparse+https://index.crates.io/",
    }


def crate_page(package):
    for url in (package.get("repository"), package.get("homepage")):
        if url and web_url(url):
            return url
    source = package.get("source") or ""
    if source.startswith("git+") and web_url(source[4:]):
        return re.split(r"[?#]", source[4:], maxsplit=1)[0]
    if crates_io(package):
        return f"https://crates.io/crates/{package['name']}/{package['version']}"
    raise NoticesError(f"{crate_label(package)}: add a repository or homepage URL for the project link")


def git_project(url):
    parsed = urlsplit(url)
    if parsed.scheme != "https" or parsed.username or parsed.port or parsed.query or parsed.fragment:
        return None
    host = parsed.hostname
    path = parsed.path.strip("/").removesuffix(".git")
    if host in {"github.com", "gitlab.com"} and "/" in path:
        return host, path
    return None


def git_source(package):
    source = package.get("source") or ""
    if source.startswith("git+"):
        # cargo metadata includes the resolved commit after the fragment marker.
        url, _, revision = source[4:].partition("#")
        return git_project(url.split("?", 1)[0]), revision
    return git_project(package.get("repository") or ""), ""


def mpl_source(package):
    if crates_io(package):
        return f"https://docs.rs/crate/{package['name']}/{package['version']}/source/"
    project, revision = git_source(package)
    subpath = ""
    if project and not package.get("source"):
        root = crate_root(package)
        git = ["git", "-C", root]
        try:
            origin = command([*git, "remote", "get-url", "origin"]).stdout.strip()
            if git_project(origin) == project:
                revision = command([*git, "rev-parse", "HEAD"]).stdout.strip()
                top = Path(command([*git, "rev-parse", "--show-toplevel"]).stdout.strip())
                subpath = root.relative_to(top.resolve()).as_posix()
                # HEAD is only an exact source link for a clean library tree.
                if command([*git, "status", "--porcelain", "--", "."]).stdout:
                    revision = ""
        except (NoticesError, OSError):
            revision = ""
    if project and re.fullmatch(r"[0-9a-f]{40}", revision):
        host, path = project
        tree = "tree" if host == "github.com" else "-/tree"
        suffix = "/" + quote(subpath) if subpath and subpath != "." else ""
        return f"https://{host}/{path}/{tree}/{revision}{suffix}"
    raise NoticesError(f"{crate_label(package)}: cannot link to the exact MPL source; "
                       "use crates.io or a pinned GitHub/GitLab repository for this library")


def clarified_git_text(package, clarification, filename):
    project, revision = git_source(package)
    if crates_io(package) and not revision:
        info = crate_root(package) / ".cargo_vcs_info.json"
        if info.is_file():
            revision = json.loads(info.read_text(encoding="utf-8")).get("git", {}).get("sha1", "")
    revision = clarification.get("override-git-commit", revision)
    if not project or not re.fullmatch(r"[0-9a-f]{40}", revision):
        raise NoticesError("a git clarification needs a GitHub/GitLab repository and a full commit hash")
    host, path = project
    if host == "github.com":
        url = f"https://raw.githubusercontent.com/{path}/{revision}/{quote(filename)}"
    else:
        url = f"https://{host}/{path}/-/raw/{revision}/{quote(filename)}"
    with urllib.request.urlopen(url, timeout=60) as response:
        return response.read().decode("utf-8")


def clarification_texts(package, license_id, clarifications):
    for entries in clarifications:
        clarification = entries.get(package["name"])
        if not clarification:
            continue
        expression = clarification["license"]
        declared = package.get("license") or ""
        if expression_tokens(expression) != expression_tokens(declared):
            raise NoticesError(f"{crate_label(package)}: clarification may not change license "
                               f"{declared!r} to {expression!r}")
        texts = set()
        for field in ("files", "git"):
            for file in clarification.get(field, []):
                if file.get("license", expression) != license_id:
                    continue
                filename = file["path"]
                path = contained_file(crate_root(package), filename)
                if field == "git":
                    text = clarified_git_text(package, clarification, filename)
                else:
                    text = text_file(path)
                try:
                    start = text.index(file["start"]) if "start" in file else 0
                    end = text.index(file["end"], start) + len(file["end"]) if "end" in file else len(text)
                except ValueError as error:
                    raise NoticesError(f"{crate_label(package)}: clarification section not found in {filename}") from error
                trimmed = text[start:end].encode("utf-8")
                if not trimmed.strip() or hashlib.sha256(trimmed).hexdigest() != file["checksum"].lower():
                    raise NoticesError(f"{crate_label(package)}: clarification checksum mismatch for {filename}")
                # Ship the complete file even if the checksum identifies only one section.
                texts.add(text)
        if texts:
            return texts
    return set()


def owned(package, members):
    if Path(package["manifest_path"]).resolve() in members:
        return True
    repository = urlsplit(package.get("repository") or "")
    return (package["name"].startswith(("cortexkit-", "subc-", "ck-"))
            and repository.hostname == "github.com"
            and repository.path.lower().startswith("/cortexkit/"))


def package_license_files(package, matches):
    root = crate_root(package)
    candidates = set()
    license_name = re.compile(
        r"(?:licen[cs]es?|copying|unlicense|copyrights?|(?:llvm[-_. ]?)?exception)(?:$|[-_. ])", re.I
    )
    for folder, dirs, files in os.walk(root):
        dirs[:] = [name for name in dirs if name not in {".git", "target"}]
        directory = Path(folder)
        license_dir = any(license_name.match(part) for part in directory.relative_to(root).parts)
        for name in files:
            if license_dir or license_name.match(name):
                candidates.add(directory / name)
        candidates.update(directory / name for name in dirs
                          if license_name.match(name) and (directory / name).is_symlink())
    # Cargo can declare nonstandard file names. cargo-about can also discover
    # license text in a file without a license-like name.
    if package.get("license_file"):
        candidates.add(root / package["license_file"])
    for match in matches:
        if match["source_path"]:
            candidate = root / match["source_path"]
            if candidate.resolve().is_relative_to(root) and candidate.is_file():
                candidates.add(candidate)
    files = {}
    for path in sorted(candidates):
        if path.is_file() and path.resolve().is_relative_to(root):
            data = path.read_bytes()
            try:
                files[path] = data.decode("utf-8")
            except UnicodeDecodeError:
                files[path] = data.decode("latin-1")
        else:
            files[path] = None
    return files


def selected_texts(package, matches, accepted, clarifications):
    groups = defaultdict(list)
    for match in matches:
        groups[match["id"]].append(match)
    selected = set(groups)
    expression = package.get("license") or ""
    if expression and not satisfies(expression, selected):
        if "LLVM-exception" in expression and APACHE in selected and satisfies(expression, selected | {LLVM}):
            groups[LLVM] = groups.pop(APACHE)
        else:
            raise NoticesError(f"{crate_label(package)}: cannot verify an accepted selection for {expression}")

    files = package_license_files(package, matches)
    license_texts = {}
    for license_id, options in sorted(groups.items()):
        if license_id not in accepted:
            raise NoticesError(f"{crate_label(package)}: license {license_id} is not accepted")
        detected = {option["text"] for option in options if option["source_path"] is not None}
        texts = {text for text in files.values() if text in detected and text.strip()}
        if not texts:
            texts = clarification_texts(package, license_id, clarifications)
        if license_id == LLVM:
            exceptions = llvm_exception_files(files.values())
            if not exceptions:
                raise NoticesError(f"{crate_label(package)}: {LLVM} requires the complete LLVM exception "
                                   "in the package's license files")
            if not texts and not package_has_apache_text(files.values(), options):
                raise NoticesError(f"{crate_label(package)}: {LLVM} requires Apache-2.0 text "
                                   "in the package's license files")
            if texts:
                texts |= exceptions
        license_texts[license_id] = texts

    if all(license_texts.values()):
        return LicenseSelection(license_texts)
    if files:
        unmatched = {}
        for path, text in files.items():
            name = Path(os.path.relpath(path, crate_root(package))).as_posix()
            if text is None:
                raise NoticesError(f"{crate_label(package)}: package license file is not readable: {name}")
            unmatched[name] = text
        print(f"{crate_label(package)}: using all package license files: {', '.join(sorted(unmatched))}",
              file=sys.stderr)
        return LicenseSelection(license_texts, unmatched=unmatched)

    standard = {}
    for license_id, options in sorted(groups.items()):
        if not license_texts[license_id]:
            license_texts[license_id] = {option["text"] for option in options if option["source_path"] is None}
            if not license_texts[license_id]:
                raise NoticesError(f"{crate_label(package)}: no standard text for {license_id}; "
                                   "add a checksummed entry in licenses/about-clarify.toml")
            standard[license_id] = tuple(sorted(set(package.get("authors") or [])))
    print(f"{crate_label(package)}: no package license file; showing the standard text", file=sys.stderr)
    return LicenseSelection(license_texts, standard=standard)


def llvm_exception_files(files):
    texts = {text: " ".join(text.split()) for text in files if text}
    paragraphs = [" ".join(text.split()) for text in LLVM_EXCEPTION.strip().split("\n\n")]
    needed = set()
    for paragraph in paragraphs:
        matches = {text for text, normalized in texts.items() if paragraph in normalized}
        if not matches:
            return set()
        needed.update(matches)
    return needed


def package_has_apache_text(files, options):
    def body(text):
        normalized = " ".join(text.replace("https://", "http://").split())
        end = "END OF TERMS AND CONDITIONS"
        return normalized.split(end, 1)[0] + end if end in normalized else None

    bodies = {body(option["text"]) for option in options if option["source_path"] is None} - {None}
    return any(expected in " ".join(text.replace("https://", "http://").split())
               for expected in bodies for text in files if text)


def cargo_licenses(about, manifests, target, features, no_default_features):
    members = set()
    for manifest in manifests:
        metadata = json.loads(command([
            "cargo", "metadata", "--format-version", "1", "--locked", "--no-deps",
            "--manifest-path", manifest,
        ]).stdout)
        ids = set(metadata["workspace_members"])
        members.update(Path(package["manifest_path"]).resolve() for package in metadata["packages"]
                       if package["id"] in ids)

    packages = {}
    matches = defaultdict(list)
    with tempfile.TemporaryDirectory(prefix="cargo-notices-") as temporary:
        output = Path(temporary) / "about.json"
        for manifest in manifests:
            args = [about, "about", "--color", "never", "generate", "--locked", "--fail",
                    "--format", "json", "--target", target, "--config", ACTION_DIR / "about.toml",
                    "--manifest-path", manifest, "--output-file", output]
            for feature in re.split(r"[,\s]+", features.strip()):
                if feature:
                    args += ["--features", feature]
            if no_default_features:
                args.append("--no-default-features")
            command(args)
            result = json.loads(output.read_text(encoding="utf-8"))
            for item in result["crates"]:
                package = item["package"]
                if not owned(package, members):
                    packages[package["id"]] = package
            for match in result["licenses"]:
                for user in match["used_by"]:
                    package_id = user["crate"]["id"]
                    if package_id in packages:
                        matches[package_id].append(match)
    return packages, matches


def inline(text):
    return re.sub(r"([\\`*_{}\[\]<>|])", r"\\\1", " ".join(text.split()))


def markdown_url(url):
    return quote(url, safe=":/?#@!$&'+,;=%~")


def link(label, url):
    return f"[{inline(label)}]({markdown_url(url)})"


def fenced(text):
    length = max((len(run) for run in re.findall(r"`+", text)), default=0)
    fence = "`" * max(length + 1, 3)
    return f"{fence}\n{text}{'' if text.endswith(chr(10)) else chr(10)}{fence}\n\n"


def render_license_text(text, printed):
    if text in printed:
        return f"[License text](#{printed[text]})\n\n"
    entry = f"license-text-{len(printed) + 1}"
    printed[text] = entry
    return f'<a id="{entry}"></a>\n\n' + fenced(text)


def render_standard_library(entries, printed, mpl):
    result = []
    last_section = None
    for entry, selected, texts, standard, unmatched in entries:
        section = "Out-of-tree crates" if entry.version else "In-tree files and directories"
        if section != last_section:
            result.append(f"### {section}\n\n")
            last_section = section
        label = f"{link(entry.name, entry.url)} {inline(entry.version)}" if entry.version else inline(entry.name)
        license_label = entry.expression if unmatched else " AND ".join(selected)
        result.append(f"- {label} — {inline(license_label)}\n")
        for owner in dict.fromkeys(entry.copyright):
            result.append(f"  Copyright: {inline(owner)}\n")
        if entry.authors:
            result.append(f"  Authors: {inline(entry.authors)}\n")
        if standard:
            result.append("  The toolchain did not supply a package license file. The standard text is shown.\n")
            if not entry.authors and not entry.copyright:
                result.append(f"  Copyright holders: the authors of {inline(entry.name)}, {link('project', entry.url)}.\n")
        if "MPL-2.0" in selected and entry.version:
            source = f"https://docs.rs/crate/{entry.name}/{entry.version}/source/"
            mpl.add((entry.name, entry.version, source))
            result.append(f"  {link('Source code for this version', source)}.\n")
        result.append("\n")
        for text in dict.fromkeys(texts):
            result.append(render_license_text(text, printed))
    return "".join(result)


def render(program, packages, matches, components, accepted, clarifications, std):
    groups = defaultdict(set)
    mpl = set()
    notices = defaultdict(set)
    unmatched = []
    for package_id, package in sorted(packages.items()):
        if not matches[package_id]:
            declared = package.get("license") or "not declared"
            raise NoticesError(f"{crate_label(package)}: cargo-about produced no text for {declared}")
        library = (package["name"], package["version"], crate_page(package))
        selection = selected_texts(package, matches[package_id], accepted, clarifications)
        package_texts = set()
        if selection.unmatched is not None:
            declared = package.get("license") or " AND ".join(sorted(selection.texts))
            unmatched.append((library, declared, sorted(selection.unmatched.items())))
            package_texts = set(selection.unmatched.values())
        for license_id, texts in sorted(selection.texts.items()):
            authors = selection.standard.get(license_id)
            for text in texts:
                if text not in package_texts:
                    groups[license_id, text].add((*library, authors or (), authors is not None))
            if license_id == "MPL-2.0":
                mpl.add((*library[:2], mpl_source(package)))
            if license_id in {APACHE, LLVM}:
                root = crate_root(package)
                for name in ("NOTICE", "NOTICE.txt", "NOTICE.md"):
                    path = root / name
                    if path.exists():
                        notices[library].add((name, text_file(contained_file(root, name))))

    rust = []
    printed = {}
    for (license_id, text), libraries in sorted(groups.items()):
        rust.append(f"### {license_id}\n\n")
        for name, version, url, authors, fallback in sorted(libraries):
            rust.append(f"- {link(name, url)} {inline(version)}\n")
            if fallback:
                holders = (inline(", ".join(authors)) if authors
                           else f"the authors of {inline(name)}, {link('repository', url)}")
                rust.append("  This package has no license file. The standard text is shown.\n"
                            f"  Copyright holders: {holders}.\n")
        rust.append("\n" + render_license_text(text, printed))
    for (name, version, url), declared, files in sorted(unmatched):
        rust.append(f"### {inline(declared)}\n\n- {link(name, url)} {inline(version)}\n\n")
        for filename, text in files:
            rust.append(f"{inline(filename)}\n\n" + render_license_text(text, printed))
    if notices:
        rust.append("### Apache notices\n\n")
        for (name, version, url), records in sorted(notices.items()):
            for filename, text in sorted(records):
                rust.append(f"- {link(name, url)} {inline(version)}: {filename}\n\n" + fenced(text))

    rust_version, entries = std
    stdlib = render_standard_library(entries, printed, mpl)
    other = []
    for name, version, license_id, url, text in components:
        if license_id == "MPL-2.0":
            mpl.add((name, version, url))
        other.append(f"- {link(name, url)} {inline(version)} — {license_id}\n\n")
        other.append(render_license_text(text, printed))
    template = string.Template((ACTION_DIR / "notices.md.tmpl").read_text(encoding="utf-8"))
    return template.substitute(
        program=inline(program), rust="".join(rust) or "None.\n",
        rust_version=inline(rust_version), stdlib=stdlib,
        mpl="".join(f"- {link(name + ' ' + version, url)}\n" for name, version, url in sorted(mpl))
        or "None.\n", components="".join(other) or "None.\n",
    ).encode("utf-8")


def job_archive_cache():
    run = os.environ.get("GITHUB_RUN_ID", "")
    attempt = os.environ.get("GITHUB_RUN_ATTEMPT", "")
    job = os.environ.get("GITHUB_JOB", "")
    temp = os.environ.get("RUNNER_TEMP", "")
    if (os.environ.get("GITHUB_ACTIONS") == "true" and temp and re.fullmatch(r"[0-9]+", run)
            and re.fullmatch(r"[0-9]+", attempt) and re.fullmatch(r"[A-Za-z0-9_-]+", job)):
        return Path(temp) / f"third-party-notices-{run}-{attempt}-{job}"
    return None


def generate_notices(options, about=None):
    manifests = sorted({Path(line.strip()).resolve() for value in options.manifest_paths
                        for line in value.splitlines() if line.strip()})
    if not manifests:
        raise NoticesError("provide at least one Cargo.toml in manifest-paths")
    if not options.program_name.strip() or not options.target.strip():
        raise NoticesError("program-name and target are required")
    for manifest in manifests:
        if manifest.name != "Cargo.toml" or not manifest.is_file():
            raise NoticesError(f"manifest-paths entry is not a Cargo.toml file: {manifest}")
    policy = load_toml(ACTION_DIR / "about.toml")["accepted"]
    accepted = set(policy)
    licenses = Path.cwd() / "licenses"
    components = load_components(licenses, accepted)
    clarifications = [load_clarifications(base / "about-clarify.toml", accepted)
                      for base in (ACTION_DIR, licenses)]
    std = load_standard_library(policy)
    with tempfile.TemporaryDirectory(prefix="notices-tool-") as temporary:
        if about is None:
            cache = job_archive_cache() if getattr(options, "is_action", False) else None
            about = install_cargo_about(Path(temporary), archive_cache=cache)
        packages, matches = cargo_licenses(about, manifests, options.target.strip(),
                                           options.features, options.no_default_features)
    report = render(options.program_name, packages, matches, components, accepted, clarifications, std)
    print(f"Resolved {len(packages)} Rust libraries", file=sys.stderr)
    return report


def check_zip(path, expected):
    with zipfile.ZipFile(path) as archive:
        notices = [info for info in archive.infolist()
                   if info.filename.replace("\\", "/").rstrip("/").split("/")[-1] == NOTICE_NAME]
        if len(notices) != 1:
            raise NoticesError(f"{path}: expected exactly one {NOTICE_NAME}; found {len(notices)}")
        entry = notices[0]
        parts = entry.filename.split("/")
        valid_app = (len(parts) >= 4 and parts[-4].endswith(".app")
                     and parts[-3:] == ["Contents", "Resources", NOTICE_NAME]
                     and not any(part in {"", ".", ".."} or "\\" in part or ":" in part for part in parts))
        if entry.filename != NOTICE_NAME and not valid_app:
            raise NoticesError(f"{path}: {entry.filename} must be at the ZIP root or in "
                               "Contents/Resources/ of a .app")
        mode = stat.S_IFMT(entry.external_attr >> 16)
        if entry.is_dir() or mode not in {0, stat.S_IFREG}:
            raise NoticesError(f"{path}: {entry.filename} is not a regular file")
        # A match with fresh bytes also checks every library in the resolved build.
        with archive.open(entry) as actual:
            if actual.read(len(expected) + 1) != expected:
                raise NoticesError(f"{path}: {entry.filename} does not match freshly generated notices")


def action_options():
    def value(key):
        return os.environ.get("NOTICES_" + key, "")

    no_defaults = value("NO_DEFAULT_FEATURES").strip().lower()
    if no_defaults not in {"", "true", "false"}:
        raise NoticesError("no-default-features must be true or false")
    return argparse.Namespace(
        is_action=True, mode=value("MODE"), manifest_paths=[value("MANIFEST_PATHS")], target=value("TARGET"),
        features=value("FEATURES"), no_default_features=no_defaults == "true",
        output=value("OUTPUT") or NOTICE_NAME, program_name=value("PROGRAM_NAME"),
        archive=value("ARCHIVE"),
    )


def parse_args(argv):
    parser = argparse.ArgumentParser(description=__doc__)
    modes = parser.add_subparsers(dest="mode", required=True)
    install = modes.add_parser("install", help="install the pinned generator (for offline tests)")
    install.add_argument("--directory", required=True, type=Path)
    for mode in ("generate", "check"):
        sub = modes.add_parser(mode)
        sub.add_argument("--manifest-paths", action="append", required=True,
                         help="newline-separated Cargo.toml paths; repeatable")
        sub.add_argument("--target", required=True, help="target triple of the shipped program")
        sub.add_argument("--features", default="", help="space- or comma-separated Cargo features")
        sub.add_argument("--no-default-features", action="store_true")
        sub.add_argument("--program-name", required=True)
        sub.add_argument("--output", default=NOTICE_NAME, help="output path (generate only)")
        if mode == "check":
            sub.add_argument("--archive", required=True, help="finished ZIP archive")
    return parser.parse_args(argv)


def main(argv=None):
    argv = sys.argv[1:] if argv is None else argv
    try:
        options = action_options() if argv == ["action"] else parse_args(argv)
        if options.mode == "install":
            options.directory.mkdir(parents=True, exist_ok=True)
            print(f"Installed cargo-about {ABOUT_VERSION}: {install_cargo_about(options.directory)}")
            return 0
        if options.mode not in {"generate", "check"}:
            raise NoticesError("mode must be generate or check")
        if options.mode == "check" and not options.archive:
            raise NoticesError("check mode requires the path to the finished ZIP in archive")
        expected = generate_notices(options)
        if options.mode == "check":
            check_zip(Path(options.archive), expected)
            print(f"Verified {NOTICE_NAME} in {options.archive}")
        else:
            output = Path(options.output)
            output.parent.mkdir(parents=True, exist_ok=True)
            output.write_bytes(expected)
            print(f"Wrote {output}")
    except (NoticesError, OSError, ValueError, RuntimeError, tarfile.TarError, zipfile.BadZipFile) as error:
        print(f"third-party notices: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
