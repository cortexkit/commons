#!/usr/bin/env python3
"""Generate and verify third-party notices for a release archive."""

import argparse
import fnmatch
import hashlib
import http.client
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
import time
import tomllib
import urllib.error
import urllib.request
import zipfile
from collections import defaultdict
from dataclasses import dataclass, field
from html.parser import HTMLParser
from pathlib import Path, PurePosixPath
from urllib.parse import quote, urlsplit

import buildtools
from bundled import NOT_SHIPPED, BundledCode, compiled_code
from common import Component, NoticesError, contained_file, public_build_note, text_file, web_url


ACTION_DIR = Path(__file__).resolve().parent
STORED_TEXTS_DIR = ACTION_DIR / "texts"
NOTICE_NAME = "THIRD-PARTY-NOTICES.md"
NOTICES_TITLE = "# Third-party notices for "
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
LLVM = buildtools.LLVM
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


CC_BY = "CC-BY-4.0"
# Accepted only in a hand-written list, together with instructions for using a changed copy.
LGPL_LIBRARY = {"LGPL-2.0-or-later", "LGPL-2.1-or-later"}
# These licenses are accepted only for a component and only with exactly this text.
PINNED_LICENSES = {
    # Adobe's width tables of the 14 standard PDF fonts, which PDF libraries carry.
    "APAFML": "ec5bf851ddcbcfc287ab98e88a37749387a96d18e7283fbb025f44f25da055bc",
    CC_BY: "9ba9550ad48438d0836ddab3da480b3b69ffa0aac7b7878b5a0039e7ab429411",
    # The exception's own text. It allows a program under any terms to contain GCC's runtime libraries.
    "GPL-3.0-or-later WITH GCC-exception-3.1": "9d6b43ce4d8de0c878bf16b54d8e7a10d9bd42b75178153e3af6a815bdc90f74",
    # Dijkstra, Ooura, PFFFT and SpanDSP: code inside Google's WebRTC library.
    "LicenseRef-Dijkstra-Sqrt-Public-Domain": "41d791701e3e1c1073470403de7e342442d1e6a2af72681023b13a2f45f2125c",
    "LicenseRef-Kimi-K2-Modified-MIT": "b280da6f496d75e0c5beb79b03520d190fce67dfe12f75cf3aadad8670839d93",
    # NVIDIA's own terms, not an open-source license. They cover the CUDA parts that nvcc
    # builds into a program and the CUDA libraries that may be shipped beside it.
    "LicenseRef-NVIDIA-CUDA-Toolkit-EULA": "0b7b3f1644af45c0e1279e995e5daa5b465997235c16bc86c83dcdf3c3b88b05",
    "LicenseRef-Ooura-FFT": "25b7731b70c77ecd5f3bb19303fbaa99be18860f81d44f71da670fdcd04829db",
    "LicenseRef-PFFFT-FFTPACK": "a46200592eb193853527250da098e6bb0c75424e7a2c7db8da526c4f301c3d88",
    "LicenseRef-SpanDSP-G711-Public-Domain": "b29c8f13f91feb2dab7d6655444369fa9f29c0d7121a52dab90ff97e40343a85",
    # Carnegie Mellon University is named for part of the code, but without terms of its own.
    "LicenseRef-SpanDSP-G722-Public-Domain-CMU": "61862327fd00d6a4deb2c1276577782c2500f4fe103e072018fc369d8e37e876",
    "LicenseRef-XZ-Utils-Public-Domain": "bcb02973ef6e87ea73d331b3a80df7748407f17efdb784b61b47e0e610d3bb5c",
}
# Wording that shows that a file contains the terms of a license. All phrases
# must occur; the text is compared in lower case with single spaces.
LICENSE_PHRASES = {
    "MIT": ("permission is hereby granted, free of charge, to any person obtaining a copy",),
    "MIT-0": ("permission is hereby granted, free of charge, to any person obtaining a copy",),
    "BSL-1.0": ("boost software license",),
    "Apache-2.0": ("apache license", "version 2.0", "licensed under the apache license"),
    "BSD-2-Clause": ("redistribution and use in source and binary forms", "in binary form must reproduce"),
    "BSD-3-Clause": ("redistribution and use in source and binary forms", "in binary form must reproduce", "endorse or promote"),
    "ISC": ("with or without fee is hereby granted", "copyright notice and this permission notice appear in all copies"),
    "0BSD": ("with or without fee is hereby granted",),
    "Zlib": ("the origin of this software must not be misrepresented", "altered source versions"),
    "Unicode-3.0": ("unicode", "data files", "permission is hereby granted, free of charge"),
    "Unicode-DFS-2016": ("unicode", "data files", "permission is hereby granted, free of charge"),
    "CC0-1.0": ("cc0 1.0 universal",),
    "Unlicense": ("this is free and unencumbered software released into the public domain",),
    "NCSA": ("deal with the software without restriction", "redistributions in binary form must reproduce"),
    "OpenSSL": ("openssl project", "redistributions in binary form must reproduce"),
    "MPL-2.0": ("mozilla public license", "2.0", "covered software"),
    "CDLA-Permissive-2.0": ("community data license agreement", "permissive", "2.0"),
    "OFL-1.1": ("sil open font license", "1.1", "font software"),
    "HPND-sell-variant": ("permission to use, copy, modify, distribute, and sell this software",),
    "IJG": ("independent jpeg group", "no warranty"),
    "blessing": ("may you do good and not evil",),
    "Artistic-2.0": ("the artistic license 2.0", "distributor fee"),
    "Python-2.0": ("python software foundation license version 2", "retained in python alone or in any derivative version"),
    "bzip2-1.0.6": ("libbzip2", "the origin of this software must not be misrepresented", "altered source versions"),
}
# Files with these endings are program code or data, whatever their name says.
NOT_LICENSE_FILES = {
    ".rs", ".c", ".cc", ".cpp", ".cxx", ".h", ".hh", ".hpp", ".hxx", ".m", ".mm", ".s", ".asm", ".inc", ".zig", ".go",
    ".pm", ".py", ".pl", ".rb", ".sh", ".js", ".mjs", ".cjs", ".ts", ".tsx", ".jsx", ".java", ".kt", ".swift", ".cs", ".lua",
    ".wat", ".wasm", ".wgsl", ".glsl", ".cmake", ".in", ".toml", ".json", ".yml", ".yaml", ".xml", ".lock", ".def",
    ".png", ".svg", ".ico", ".gz", ".zst",
}
GNU_LICENSE = re.compile(r"\bGNU\s+(?:Lesser\s+|Library\s+|Affero\s+)?General\s+Public\s+License\b", re.I)


@dataclass
class LicenseSelection:
    texts: dict[str, set[str]]
    unmatched: dict[str, str] | None = None
    standard: dict[str, tuple[str, ...]] = field(default_factory=dict)
    # Where a text that isn't in the package comes from.
    origins: dict[str, str] = field(default_factory=dict)
    # Further license files in the package, such as those of bundled code.
    extra: dict[str, str] = field(default_factory=dict)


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


def download(url):
    """The bytes at `url`. Tries again after a passing fault of the server or the network: this step runs last, so
    without that one busy moment would cost a release its whole build."""
    pauses = [2, 5, 15]
    while True:
        try:
            with urllib.request.urlopen(url, timeout=60) as response:
                return response.read()
        except (OSError, http.client.HTTPException) as error:
            code = getattr(error, "code", None)
            final = isinstance(error, urllib.error.HTTPError) and code != 429 and code < 500
            if final or not pauses:
                raise NoticesError(f"{url}: {error}") from error
            print(f"third-party notices: {url}: {error}; trying again", file=sys.stderr)
            time.sleep(pauses.pop(0))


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
        data = download(f"{RELEASE_URL}/{filename}")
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


def command(args, env=None, cwd=None):
    result = subprocess.run(args, capture_output=True, encoding="utf-8", env=env, cwd=cwd)
    if result.returncode:
        detail = result.stderr.strip() or result.stdout.strip()
        raise NoticesError(f"{args[0]} exited with code {result.returncode}:\n{detail}")
    return result


def load_toml(path):
    with path.open("rb") as file:
        return tomllib.load(file)


def load_components(path, root, accepted, features=None, declared=()):
    """Read a components list. Text files are relative to the licenses/ directory `root`.

    `features` are the enabled Cargo features of the crate that owns the list and
    `declared` all features it has. A program's own list has neither.
    """
    if not path.is_file():
        raise NoticesError(f"missing {path}; add a JSON array, or [] if there are no other components")
    entries = json.loads(path.read_text(encoding="utf-8"))
    if not isinstance(entries, list):
        raise NoticesError(f"{path} must contain a JSON array")
    required = {"name", "version", "license", "source", "text_file"}
    optional = {"feature", "declared_at", "file", "public_source", "attribution", "rebuild"}
    components = set()
    for index, entry in enumerate(entries, start=1):
        if (not isinstance(entry, dict) or not required <= set(entry) <= required | optional
                or not all(isinstance(value, str) and value.strip() for value in entry.values())):
            raise NoticesError(f"{path} entry {index} needs nonempty strings: {', '.join(sorted(required))}; "
                               f"optional: {', '.join(sorted(optional))}")
        name, version, license_id, source, name_on_disk = (entry[key] for key in (
            "name", "version", "license", "source", "text_file"
        ))
        label = f"{name} {version}"
        feature = entry.get("feature")
        if feature is not None and features is None:
            raise NoticesError(f"{path}: {label}: feature is only for the list of a crate in the dependency graph")
        if feature is not None and feature not in declared:
            raise NoticesError(f"{path}: {label}: the crate has no Cargo feature {feature}")
        single_file = license_id == buildtools.LGPL and "file" in entry
        library = license_id in LGPL_LIBRARY and "rebuild" in entry and not single_file
        if license_id not in accepted and license_id not in PINNED_LICENSES and not single_file and not library:
            hint = ""
            if license_id in LGPL_LIBRARY:
                hint = "; a listed library needs rebuild and public_source, a single file needs file and public_source"
            raise NoticesError(f"{label}: license {license_id} is not accepted{hint}")
        for key in ("source", "declared_at", "public_source"):
            if key in entry and not web_url(entry[key]):
                raise NoticesError(f"{label}: {key} must be an HTTP(S) URL")
        if (single_file or library) != ("public_source" in entry):
            raise NoticesError(f"{label}: public_source belongs to a file or library under the LGPL, which needs it")
        if library != ("rebuild" in entry):
            raise NoticesError(f"{label}: rebuild belongs to a library under the LGPL")
        if (license_id == CC_BY) != ("attribution" in entry):
            raise NoticesError(f"{label}: {CC_BY}, and only it, needs attribution: name the authors and say what you changed")
        path_on_disk = contained_file(root, name_on_disk)
        text = text_file(path_on_disk)
        if license_id in PINNED_LICENSES and hashlib.sha256(path_on_disk.read_bytes()).hexdigest() != PINNED_LICENSES[license_id]:
            raise NoticesError(f"{label}: {name_on_disk} is not the text accepted as {license_id}")
        if license_id == "OFL-1.1" and not (has_license_text("OFL-1.1", text) and re.search(r"(?im)^.*copyright\b.*\d{4}.*$", text)):
            raise NoticesError(f"{label}: {name_on_disk} needs the font's copyright line and the full OFL-1.1 text")
        # Version 2 of the LGPL is titled "Library", later versions "Lesser".
        if (single_file or library) and not (re.search(r"GNU (LESSER|LIBRARY) GENERAL PUBLIC LICENSE", text)
                                             and "END OF TERMS AND CONDITIONS" in text):
            raise NoticesError(f"{label}: {name_on_disk} needs the full text of the GNU Lesser General Public License")
        rebuild = ""
        if library:
            rebuild = text_file(contained_file(root, entry["rebuild"]))
            for url in (source, entry["public_source"]):
                if url not in rebuild:
                    raise NoticesError(f"{label}: {entry['rebuild']} must name {url}")
        if feature is not None and feature not in features:
            continue
        notes = (public_build_note("this program", entry["public_source"], entry["file"]),) if single_file else ()
        if "attribution" in entry:
            notes += (entry["attribution"],)
        components.add(Component(name, version, license_id, source, text, file=entry.get("file", ""),
                                 declared_at=entry.get("declared_at", ""), notes=notes, rebuild=rebuild))
    return sorted(components)


def merge_components(lists):
    """Combine lists of (owner, components). Return each component once, with its owners."""
    owners = defaultdict(list)
    chosen = {}
    terms = {}
    for owner, components in lists:
        by_version = defaultdict(set)
        for component in components:
            by_version[component.name, component.version].add((component.license, component.text))
        for key, value in by_version.items():
            first, expected = terms.setdefault(key, (owner, value))
            if value != expected:
                raise NoticesError(f"{' '.join(key)}: {first} and {owner} list different licenses or texts for it")
        for component in components:
            if owner not in owners[component.terms]:
                owners[component.terms].append(owner)
            chosen[component.terms] = min(component, chosen.get(component.terms, component))
    return [(component, tuple(owners[component.terms])) for component in sorted(chosen.values())]


def has_license_text(license_id, text):
    phrases = LICENSE_PHRASES.get(license_id)
    normalized = " ".join(text.lower().split())
    return phrases is not None and all(phrase in normalized for phrase in phrases)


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


STD_BACKTRACE_TABLE = ACTION_DIR / "std-backtrace.toml"


def std_backtrace_entries(sysroot, rust_version, target, entries):
    """Add the optional backtrace dependencies that the toolchain's generator leaves out.

    Rust's generator uses Cargo's default features, while its standard-library build enables
    `backtrace`. The lockfile supplies the package versions and checksums. For releases whose
    versions are recorded in the table, the checked-in records also work without rust-src.
    """
    if buildtools.MSVC_TARGET.fullmatch(target):
        # These targets use dbghelp for backtraces and do not build the five optional crates.
        return []
    packages = load_toml(STD_BACKTRACE_TABLE)["package"]
    pinned = {(package["name"], package["version"]): package for package in packages}
    lock_path = sysroot / "lib" / "rustlib" / "src" / "rust" / "library" / "Cargo.lock"
    has_lock = lock_path.is_file()
    if has_lock:
        try:
            locked = load_toml(lock_path)["package"]
        except (KeyError, OSError, UnicodeError, tomllib.TOMLDecodeError) as error:
            raise NoticesError(f"cannot read Rust standard-library lockfile {lock_path}: {error}") from error
        actual = [package for package in locked
                  if package.get("name") in {name for name, _ in pinned}
                  and package.get("source", "").startswith("registry+")]
    else:
        actual = [package for package in packages if rust_version in package["toolchains"]]
        if not actual:
            raise NoticesError(
                f"Rust standard library addr2line: cannot check backtrace crate versions for Rust {rust_version} "
                f"without {lock_path}; install rust-src or add this toolchain's locked packages to {STD_BACKTRACE_TABLE.name}"
            )

    documented = {(entry.name, entry.version) for entry in entries if entry.version}
    additions = []
    for package in sorted(actual, key=lambda item: (item["name"], item["version"])):
        name, version = package["name"], package["version"]
        if (name, version) in documented:
            continue
        record = pinned.get((name, version))
        if record is None:
            raise NoticesError(
                f"Rust standard library {name} {version}: no checked license text is pinned for this crate; "
                f"verify its package from {lock_path} and add it to {STD_BACKTRACE_TABLE.name}"
            )
        if has_lock and package.get("checksum") != record["checksum"]:
            raise NoticesError(
                f"Rust standard library {name} {version}: the package checksum in {lock_path} "
                "does not match the pinned crate package"
            )
        text_path = contained_file(ACTION_DIR, record["text_file"])
        try:
            raw = text_path.read_bytes()
        except OSError as error:
            raise NoticesError(f"cannot read pinned license text {text_path}: {error}") from error
        if hashlib.sha256(raw).hexdigest() != record["text_sha256"]:
            raise NoticesError(f"Rust standard library {name} {version}: SHA-256 mismatch for {text_path}")
        try:
            text = raw.decode("utf-8")
        except UnicodeError as error:
            raise NoticesError(f"cannot decode pinned license text {text_path}: {error}") from error
        additions.append(StdEntry(
            name, version, record["license"], f"https://crates.io/crates/{name}/{version}",
            authors=", ".join(record["authors"]), notices=[(record["source_file"], text)],
        ))
    return additions


def std_test_only(sysroot, entry):
    """Whether Rust lists this crate only for the standard library's own tests.

    Since Rust 1.101 the list also names crates that only the tests of compiler-builtins use, among them
    two under the LGPL and one without its complete license text. The standard library's lockfile names every crate that can be built into a program,
    so a crate it doesn't have is not in one. Without the lockfile (rust-src) nothing is left out.
    """
    lock_path = sysroot / "lib" / "rustlib" / "src" / "rust" / "library" / "Cargo.lock"
    if not entry.version or not lock_path.is_file():
        return False
    try:
        locked = {(package["name"], package["version"]) for package in load_toml(lock_path)["package"]}
    except (KeyError, OSError, UnicodeError, tomllib.TOMLDecodeError) as error:
        raise NoticesError(f"cannot read Rust standard-library lockfile {lock_path}: {error}") from error
    return (entry.name, entry.version) not in locked


def load_standard_library(policy, target):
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
    entries += std_backtrace_entries(sysroot, version[1], target, entries)
    for entry in sorted(entries, key=lambda e: (bool(e.version), e.name, e.version)):
        try:
            selected = std_licenses(entry, policy)
            texts, standard, unmatched = std_entry_texts(directory, entry, policy, selected)
        except NoticesError as error:
            if std_test_only(sysroot, entry):
                continue
            raise NoticesError(f"{path}: {error}") from error
        resolved.append((entry, selected, texts, standard, unmatched))
    return version[1], resolved


def load_shared_texts(path, entries, accepted):
    """Read [[text]] entries: checksummed copies in licenses/ for crates that carry no license file."""
    fields = {"file", "checksum", "license", "repository", "commit", "path", "crates"}
    texts = defaultdict(list)
    for index, entry in enumerate(entries, start=1):
        where = f"{path}: text {index}"
        strings = fields - {"crates"}
        if (not isinstance(entry, dict) or set(entry) != fields
                or not all(isinstance(entry[key], str) and entry[key].strip() for key in strings)
                or not isinstance(entry["crates"], list) or not entry["crates"]
                or not all(isinstance(name, str) and name for name in entry["crates"])):
            raise NoticesError(f"{where} needs {', '.join(sorted(fields))}")
        if entry["license"] not in accepted:
            raise NoticesError(f"{where}: license {entry['license']} is not accepted")
        if not web_url(entry["repository"]) or not re.fullmatch(r"[0-9a-f]{40}", entry["commit"]):
            raise NoticesError(f"{where}: repository must be an HTTP(S) URL and commit a full Git commit hash")
        text_path = contained_file(path.parent, entry["file"])
        text = text_file(text_path)
        if hashlib.sha256(text_path.read_bytes()).hexdigest() != entry["checksum"].lower():
            raise NoticesError(f"{where}: checksum mismatch for {entry['file']}")
        origin = f"{link('repository', entry['repository'])}, commit {entry['commit']}, {inline(entry['path'])}"
        for crate in entry["crates"]:
            texts[crate].append((entry["license"], text, origin))
    return texts


def load_clarifications(path, accepted):
    if not path.exists():
        return {}
    clarifications = {}
    configuration = load_toml(path)
    # A crate named "text" would be a table, not an array of tables.
    shared = configuration.pop("text") if isinstance(configuration.get("text"), list) else []
    for crate, config in configuration.items():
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
    for crate, texts in load_shared_texts(path, shared, accepted).items():
        clarifications.setdefault(crate, {})["shared"] = texts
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
    return download(url).decode("utf-8")


def stored_clarification_text(checksum):
    """Return the full text kept in texts/ under `checksum` (a SHA-256), or None if there is no such file.

    A copy that is there must have those exact bytes: a damaged copy stops the step
    instead of being replaced by a download.
    """
    expected = checksum.lower()
    path = STORED_TEXTS_DIR / f"{expected}.txt"
    if not path.exists():
        return None
    data = path.read_bytes()
    if hashlib.sha256(data).hexdigest() != expected:
        raise NoticesError(f"stored license text {path} has the wrong SHA-256 (expected {expected})")
    return data.decode("utf-8")


def clarification_texts(package, license_id, clarifications):
    """Return the clarified texts for a license, each with a note on its origin if it isn't in the package."""
    for entries in clarifications:
        clarification = entries.get(package["name"])
        if not clarification:
            continue
        declared = package.get("license") or ""
        texts = {}
        for shared_license, text, origin in clarification.get("shared", ()):
            if shared_license not in expression_tokens(declared):
                raise NoticesError(f"{crate_label(package)}: a text for {shared_license} may not change license {declared!r}")
            if shared_license == license_id:
                texts[text] = origin
        expression = clarification.get("license")
        if expression is not None and expression_tokens(expression) != expression_tokens(declared):
            raise NoticesError(f"{crate_label(package)}: clarification may not change license "
                               f"{declared!r} to {expression!r}")
        for field in ("files", "git"):
            for file in clarification.get(field, []):
                if file.get("license", expression) != license_id:
                    continue
                filename = file["path"]
                path = contained_file(crate_root(package), filename)
                if field == "git":
                    text = stored_clarification_text(file["checksum"])
                    if text is None:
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
                texts.setdefault(text, "")
        if texts:
            return texts
    return {}


LICENSE_NAME = re.compile(
    r"(?:licen[cs]es?|copying|unlicense|copyrights?|(?:llvm[-_. ]?)?exception)(?:$|[-_. ])", re.I
)
OWN_COPYRIGHT = re.compile(r"cortexkit|ufuk altinok", re.I)


def plain_license_name(name):
    """Tell whether a file name is one that a crate uses for its own license."""
    stem = re.sub(r"\.(?:txt|md|rst)$", "", name.lower())
    return re.fullmatch(r"(?:licen[cs]e|copying|unlicense)|licen[cs]e[-_.](?:mit|apache(?:-2\.0)?)", stem) is not None


def is_renamed_fork(package):
    """Tell whether the crate's authors or its own license file name only people outside CortexKit."""
    authors = package.get("authors") or []
    if authors and not any(OWN_COPYRIGHT.search(author) for author in authors):
        return True
    holders = []
    for path in crate_root(package).iterdir():
        if path.is_file() and plain_license_name(path.name):
            holders += re.findall(r"(?im)^\W*copyright\b.*\d{4}.*$", path.read_text(encoding="utf-8", errors="replace"))
    return bool(holders) and not any(OWN_COPYRIGHT.search(line) for line in holders)


def owned(package, members):
    if Path(package["manifest_path"]).resolve() in members:
        return True
    repository = urlsplit(package.get("repository") or "")
    return (package["name"].startswith(("cortexkit-", "subc-", "ck-"))
            and repository.hostname == "github.com"
            and repository.path.lower().startswith("/cortexkit/")
            # A renamed fork is somebody else's work.
            and not is_renamed_fork(package))


def foreign_notice_files(root):
    """Find files in a CortexKit crate that look like licenses or notices of other people's work."""
    own_texts = {path.read_bytes() for path in root.iterdir() if path.is_file() and plain_license_name(path.name)}
    names = re.compile(r"(?:licen[cs]es?|copying|notices?|third[-_ ]?party)(?:$|[-_. ])", re.I)
    found = set()
    for folder, dirs, files in os.walk(root):
        directory = Path(folder)
        # A directory with its own Cargo.toml is another package.
        dirs[:] = sorted(name for name in dirs if name.lower() not in NOT_SHIPPED
                         and not (directory / name / "Cargo.toml").is_file())
        relative = directory.relative_to(root)
        named = next((Path(*relative.parts[:index + 1]) for index, part in enumerate(relative.parts)
                      if names.match(part)), None)
        for name in files:
            if Path(name).suffix.lower() in NOT_LICENSE_FILES:
                continue
            if named is not None:
                found.add(named.as_posix() + "/")
            elif names.match(name) and (directory / name).read_bytes() not in own_texts:
                found.add((relative / name).as_posix())
    return sorted(found)


def owned_components(package, features, accepted):
    root = crate_root(package)
    path = root / "licenses" / "components.json"
    if path.is_file():
        return load_components(path, path.parent, accepted, features, package.get("features") or {})
    files = foreign_notice_files(root)
    if files:
        raise NoticesError(
            f"{crate_label(package)}: this CortexKit crate has files that look like other people's licenses or notices "
            f"({', '.join(files)}) but no licenses/components.json, so the notices would not name that work. Add "
            "licenses/components.json with one entry for each part, put the license texts next to it, and include "
            "both in the published package. Use [] if none of it reaches a program"
        )
    return []


def repository_license_files(root):
    """Return license files above a crate, up to the top of its Git checkout."""
    if (root / ".git").exists():
        return []
    for parent in root.parents:
        found = [path for path in parent.iterdir() if path.is_file() and LICENSE_NAME.match(path.name)
                 and path.suffix.lower() not in NOT_LICENSE_FILES]
        if found or (parent / ".git").exists():
            return found
    return []


def package_license_files(package, matches, ignored=()):
    """Map license files to their text, or to None if unreadable. Nested files belong to bundled code."""
    root = crate_root(package)
    candidates = set()
    for folder, dirs, files in os.walk(root):
        dirs[:] = [name for name in dirs if name not in {".git", "target"}]
        directory = Path(folder)
        parts = directory.relative_to(root).parts
        license_dir = any(LICENSE_NAME.match(part) for part in parts)
        for name in files:
            if Path(name).suffix.lower() in NOT_LICENSE_FILES:
                continue
            if license_dir or LICENSE_NAME.match(name) or parts and re.match(r"notices?(?:$|[-_. ])", name, re.I):
                candidates.add(directory / name)
        candidates.update(directory / name for name in dirs
                          if LICENSE_NAME.match(name) and (directory / name).is_symlink())
    # Cargo can declare nonstandard file names. cargo-about can also discover
    # license text in a file without a license-like name.
    if package.get("license_file"):
        candidates.add(root / package["license_file"])
    for match in matches:
        if match["source_path"]:
            candidate = root / match["source_path"]
            if candidate.resolve().is_relative_to(root) and candidate.is_file():
                candidates.add(candidate)
    candidates = {path for path in candidates
                  if not any(fnmatch.fnmatchcase(path.relative_to(root).as_posix(), pattern) for pattern in ignored)}
    from_repository = set()
    if (package.get("source") or "").startswith("git+") and not any(is_own_file(root, path) for path in candidates):
        from_repository = set(repository_license_files(root))
    files = {}
    for path in sorted(candidates | from_repository):
        if path.is_file() and (path in from_repository or path.resolve().is_relative_to(root)):
            data = path.read_bytes()
            try:
                files[path] = data.decode("utf-8")
            except UnicodeDecodeError:
                files[path] = data.decode("latin-1")
        else:
            files[path] = None
    return files


def is_own_file(root, path):
    """Tell whether a license file is about the crate itself, not about code bundled in a subdirectory."""
    if not path.is_relative_to(root):
        return True
    return all(LICENSE_NAME.match(part) for part in path.relative_to(root).parts[:-1])


def is_unselected_alternative(path, text, expression, selected):
    """Tell whether a file holds a license of the crate's expression that wasn't chosen."""
    stem = re.sub(r"[\s_.-]+", "-", re.sub(r"\.(?:txt|md)$", "", path.name.lower()))
    stem = re.sub(r"^(?:licen[cs]e|copying)-", "", stem)
    tokens = {token for token in expression_tokens(expression) if token not in {"AND", "OR", "(", ")"}}

    def names(license_id):
        dashed = re.sub(r"[\s.]+", "-", license_id.lower())
        return dashed == stem or dashed.startswith(stem + "-") or stem.startswith(dashed + "-")

    def matches(license_id):
        gnu = re.match(r"[AL]?GPL-", license_id)
        return names(license_id) or bool(GNU_LICENSE.search(text) if gnu else has_license_text(license_id, text))

    return any(matches(token) for token in tokens - selected) and not any(matches(token) for token in selected)


def selected_texts(package, matches, accepted, clarifications, ignored=(), provided=frozenset()):
    """Choose the license texts to print for a crate.

    `ignored` are files that the table of bundled code lists elsewhere or rules out.
    `provided` are licenses whose text that table prints as a component of its own.
    """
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
    selected = set(groups)

    root = crate_root(package)
    files = package_license_files(package, matches, ignored)
    if any(not path.is_relative_to(root) for path in files):
        # Use the repository's license files only if they contain a chosen license.
        if not any(text and has_license_text(APACHE if license_id == LLVM else license_id, text)
                   for path, text in files.items() if not path.is_relative_to(root) for license_id in selected):
            files = {path: text for path, text in files.items() if path.is_relative_to(root)}
    license_texts = {}
    origins = {}
    for license_id, options in sorted(groups.items()):
        if license_id not in accepted:
            raise NoticesError(f"{crate_label(package)}: license {license_id} is not accepted")
        detected = {option["text"] for option in options if option["source_path"] is not None}
        texts = {text for text in files.values() if text in detected and text.strip()}
        in_package = bool(texts)
        clarified = {}
        if not in_package or license_id == LLVM:
            clarified = clarification_texts(package, license_id, clarifications)
        if not in_package:
            texts = set(clarified)
            origins.update({text: origin for text, origin in clarified.items() if origin})
        if license_id == LLVM:
            sources = [*files.values(), *clarified]
            exceptions = llvm_exception_files(sources)
            if not exceptions:
                raise NoticesError(f"{crate_label(package)}: {LLVM} requires the complete LLVM exception in the "
                                   "package's license files or in a checksummed text in licenses/about-clarify.toml")
            if not in_package and not package_has_apache_text(sources, options):
                raise NoticesError(f"{crate_label(package)}: {LLVM} requires Apache-2.0 text in the "
                                   "package's license files or in a checksummed text in licenses/about-clarify.toml")
            if texts:
                texts |= exceptions
                origins.update({text: clarified[text] for text in exceptions - set(files.values()) if clarified.get(text)})
        license_texts[license_id] = texts
    for license_id in provided & set(license_texts):
        if not license_texts[license_id]:
            del license_texts[license_id]

    relative = {path: Path(os.path.relpath(path, root)).as_posix() for path in files}
    if all(license_texts.values()):
        printed = {text for texts in license_texts.values() for text in texts}
        extra = {relative[path]: text for path, text in files.items()
                 if text and text.strip() and text not in printed
                 and NOT_SHIPPED.isdisjoint(part.lower() for part in Path(relative[path]).parts)
                 and not (is_own_file(root, path) and is_unselected_alternative(path, text, expression, selected))}
        return LicenseSelection(license_texts, origins=origins, extra=extra)
    own = {path for path in files if is_own_file(root, path)}
    if own:
        for path, text in files.items():
            if text is None:
                raise NoticesError(f"{crate_label(package)}: package license file is not readable: {relative[path]}")
        # With one license, the package's own files are about it. With several, each needs proof.
        for license_id in sorted(license_texts):
            if (len(groups) > 1 and not license_texts[license_id] and license_id != LLVM
                    and not any(has_license_text(license_id, text) for text in files.values())):
                raise NoticesError(f"{crate_label(package)}: its license {expression} includes {license_id}, but the "
                                   f"package has no text for {license_id}; add a checksummed text in "
                                   "licenses/about-clarify.toml")
        unmatched = {relative[path]: text for path, text in files.items()}
        print(f"{crate_label(package)}: using all package license files: {', '.join(sorted(unmatched))}",
              file=sys.stderr)
        return LicenseSelection(license_texts, unmatched=unmatched, origins=origins)

    standard = {}
    for license_id, options in sorted(groups.items()):
        if license_id in license_texts and not license_texts[license_id]:
            license_texts[license_id] = {option["text"] for option in options if option["source_path"] is None}
            if not license_texts[license_id]:
                raise NoticesError(f"{crate_label(package)}: no standard text for {license_id}; "
                                   "add a checksummed entry in licenses/about-clarify.toml")
            standard[license_id] = tuple(sorted(set(package.get("authors") or [])))
    print(f"{crate_label(package)}: no package license file; showing the standard text", file=sys.stderr)
    return LicenseSelection(license_texts, standard=standard, origins=origins,
                            extra={relative[path]: text for path, text in files.items()
                                   if text and NOT_SHIPPED.isdisjoint(part.lower() for part in Path(relative[path]).parts)})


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


@dataclass
class Graph:
    """The crates that Cargo resolves for the program, without build and development dependencies."""

    packages: dict = field(default_factory=dict)
    matches: dict = field(default_factory=lambda: defaultdict(list))
    owned: dict = field(default_factory=dict)
    features: dict = field(default_factory=lambda: defaultdict(set))
    repositories: set = field(default_factory=set)
    # Build dependencies such as openssl-src that hold C code for a crate in the program.
    sources: dict = field(default_factory=dict)


def cargo_options(manifests, features, no_default_features):
    features = list(filter(None, re.split(r"[,\s]+", features)))
    qualified = {feature for feature in features if "/" in feature}
    unused = qualified.copy()
    options = []
    for manifest in manifests:
        selected = set(features)
        if qualified:
            metadata = json.loads(command(["cargo", "metadata", "--format-version", "1", "--locked",
                                           "--no-deps", "--manifest-path", manifest]).stdout)
            # Cargo also accepts dependency names (including renamed dependencies) before the slash.
            scopes = {name for package in metadata["packages"] if package["id"] in metadata["workspace_default_members"]
                      for name in [package["name"], *(dep["rename"] or dep["name"] for dep in package["dependencies"])]}
            selected -= {feature for feature in qualified if feature.split("/", 1)[0].removesuffix("?") not in scopes}
            unused -= selected
        flags = [arg for feature in features if feature in selected for arg in ("--features", feature)]
        options.append([*flags, "--no-default-features"] if no_default_features else flags)
    if unused:
        raise NoticesError(f"no shipped manifest accepts these Cargo features: {', '.join(sorted(unused))}")
    return options


def run_cargo_about(about, manifest, options, output, config, target=None, cwd=None):
    args = [about, "about", "--color", "never", "generate", "--locked", "--fail",
            "--format", "json", "--config", config, "--manifest-path", manifest, "--output-file", output]
    if target is not None:
        args += ["--target", target]
    command([*args, *options], cwd=cwd)
    return json.loads(output.read_text(encoding="utf-8"))


def cargo_tree(manifest, target, options):
    """Return (name, version) of every crate that Cargo itself lists for this build."""
    lines = command(["cargo", "tree", "--locked", "--color", "never", "--manifest-path", manifest, "--target", target,
                     "--edges", "normal", "--prefix", "none", "--format", "{p}", *options]).stdout.splitlines()
    crates = set()
    for line in filter(str.strip, lines):
        match = re.match(r"(\S+) v(\S+)(?: |$)", line)
        if not match:
            raise NoticesError(f"cannot read this line of cargo tree: {line}")
        crates.add((match[1], match[2]))
    if not crates:
        raise NoticesError(f"cargo tree lists no crates for {manifest}")
    return crates


def package_key(package):
    return package["name"], package["version"]


def cargo_licenses(about, manifests, target, features, no_default_features):
    graph = Graph()
    build_options = cargo_options(manifests, features, no_default_features)
    members = set()
    everything = []
    build_sources = defaultdict(set)
    for manifest, options in zip(manifests, build_options):
        # Cargo combines the features that all kinds of dependencies ask for, on
        # the way to this list. So it can have more features than the build,
        # never fewer.
        metadata = json.loads(command([
            "cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", target,
            "--manifest-path", manifest, *options,
        ]).stdout)
        ids = set(metadata["workspace_members"])
        everything.append(metadata)
        for package in metadata["packages"]:
            path = Path(package["manifest_path"]).resolve()
            if package["id"] in ids:
                members.add(path)
            if path == manifest and package.get("repository"):
                graph.repositories.add(package["repository"])
        for node in metadata["resolve"]["nodes"]:
            graph.features[node["id"]].update(node["features"])
            build_sources[node["id"]].update(
                dependency["pkg"] for dependency in node["deps"]
                if any(kind["kind"] == "build" for kind in dependency["dep_kinds"]))

    def add(item_package, licenses):
        package_id = item_package["id"]
        if owned(item_package, members):
            graph.owned[package_id] = item_package
            return
        graph.packages[package_id] = item_package
        graph.matches[package_id] += [match for match in licenses
                                      if any(user["crate"]["id"] == package_id for user in match["used_by"])]

    policy = load_toml(ACTION_DIR / "about.toml")["accepted"]
    with tempfile.TemporaryDirectory(prefix="cargo-notices-") as temporary:
        output = Path(temporary) / "about.json"
        for manifest, metadata, options in zip(manifests, everything, build_options):
            result = run_cargo_about(about, manifest, options, output, ACTION_DIR / "about.toml", target)
            for item in result["crates"]:
                add(item["package"], result["licenses"])
            missing = (cargo_tree(manifest, target, options)
                       - {package_key(item["package"]) for item in result["crates"]})
            if missing:
                # Workspace packages only contribute their components. A binary-only member
                # cannot be added to the recovery manifest as a library dependency.
                workspace = set(metadata["workspace_members"])
                external = {package_key(package) for package in metadata["packages"] if package["id"] not in workspace}
                for package in metadata["packages"]:
                    key = package_key(package)
                    if key in missing and package["id"] in workspace:
                        add(package, [])
                        if key not in external:
                            missing.remove(key)
            if missing:
                for package, licenses in read_missing(about, missing, metadata, policy):
                    add(package, licenses)
    by_id = {package["id"]: package for metadata in everything for package in metadata["packages"]}
    graph.sources = {source: by_id[source] for package_id in {**graph.packages, **graph.owned}
                     for source in build_sources[package_id] if by_id[source]["name"].endswith("-src")}
    unknown = [crate_label(package) for package_id, package in {**graph.packages, **graph.owned}.items()
               if package_id not in graph.features]
    if unknown:
        raise NoticesError(f"cargo metadata does not list {', '.join(sorted(unknown))}")
    return graph


def recovery_source(package):
    # A Git dependency written with `rev` has a new selector, but it must name the same checkout.
    source = package.get("source")
    if source and source.startswith("git+"):
        url, _, revision = source.rpartition("#")
        return url.split("?", 1)[0] + "#" + revision
    return source


def recovery_key(package):
    return (*package_key(package), recovery_source(package))


def recovery_identity(package):
    return (*recovery_key(package), crate_root(package) if not package.get("source") else None)


def recovery_dependency(package):
    source = recovery_source(package)
    fields = {"package": package["name"], "version": f"={package['version']}"}
    if not source:
        fields["path"] = str(crate_root(package))
    elif source.startswith("git+"):
        fields["git"], _, fields["rev"] = source[4:].partition("#")
        if not fields["git"] or not fields["rev"]:
            raise NoticesError(f"{crate_label(package)}: Cargo did not report an exact Git revision")
    elif not crates_io(package):
        if not source.startswith(("registry+", "sparse+")):
            raise NoticesError(f"{crate_label(package)}: unknown Cargo source {source}")
        # Cargo's normalized (published) manifests use the index URL, not a local registry alias.
        fields["registry-index"] = source.removeprefix("registry+")
    return "{ default-features = false, " + ", ".join(f"{key} = {json.dumps(value)}" for key, value in fields.items()) + " }"


def read_missing(about, missing, metadata, policy):
    """Read the crates that cargo-about leaves out although Cargo builds them.

    cargo-about 0.9.3 evaluates targets and features itself and drops some
    dependencies, together with everything below them. One cause is an optional
    dependency that a crate declares for several targets with different
    versions. A small package that depends on the missing crates directly makes
    cargo-about list them.
    """
    names = crate_names(missing)
    workspace = set(metadata["workspace_members"])
    packages = [package for package in metadata["packages"]
                if package_key(package) in missing and package["id"] not in workspace]
    if {package_key(package) for package in packages} != missing:
        raise NoticesError(f"{names}: cargo tree lists this for the build, but cargo metadata doesn't")
    if len(packages) != len(missing):
        raise NoticesError(f"{names}: cargo metadata lists more than one source for a missing crate")
    # Dependencies for other targets may have licenses that aren't accepted.
    # They aren't used, and the missing crates are checked against the policy later.
    tokens = {" ".join(token.split()) for package in metadata["packages"]
              for token in expression_tokens(package.get("license") or "")}
    others = sorted(tokens - set(policy) - {"AND", "OR", "(", ")"})
    root = Path(metadata["workspace_root"])
    target = Path(metadata["target_directory"])
    # Cargo reads its configuration, such as a replaced registry, from the
    # directories above a package. So this one must be inside the project.
    parent = target if target.is_relative_to(root) else root
    parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="cargo-notices-", dir=parent) as temporary:
        probe = Path(temporary)
        (probe / "src").mkdir()
        (probe / "src/lib.rs").touch()
        dependencies = "".join(
            f"missing-{index} = {recovery_dependency(package)}\n" for index, package in enumerate(packages))
        (probe / "Cargo.toml").write_text(
            '[workspace]\n[package]\nname = "missing-crates"\nversion = "0.0.0"\nedition = "2021"\nlicense = "MIT"\n'
            f"[dependencies]\n{dependencies}", encoding="utf-8")
        # The probe has a different root package, so Cargo must rewrite a copy of the lockfile.
        locked = (root / "Cargo.lock").read_bytes()
        (probe / "Cargo.lock").write_bytes(locked)
        config = probe / "about.toml"
        config.write_text(f"accepted = {json.dumps([*policy, *others])}\n"
                          "ignore-build-dependencies = true\nignore-dev-dependencies = true\n"
                          "ignore-transitive-dependencies = true\n", encoding="utf-8")
        try:
            resolution = json.loads(command(["cargo", "metadata", "--format-version", "1",
                                             "--manifest-path", probe / "Cargo.toml"], cwd=probe).stdout)
            root_id = resolution["resolve"]["root"]
            direct = next(node["dependencies"] for node in resolution["resolve"]["nodes"] if node["id"] == root_id)
            expected = {recovery_identity(package) for package in packages}
            if {recovery_identity(package) for package in resolution["packages"] if package["id"] in direct} != expected:
                raise NoticesError("the recovery manifest did not resolve to the missing packages")
            locked_keys = {recovery_key(package) for package in tomllib.loads(locked.decode("utf-8"))["package"]}
            unlocked = {package_key(package) for package in resolution["packages"]
                        if package["id"] != root_id and recovery_key(package) not in locked_keys}
            if unlocked:
                raise NoticesError(f"the recovery manifest resolved crates outside Cargo.lock: {crate_names(unlocked)}")
            result = run_cargo_about(about, probe / "Cargo.toml", [], probe / "about.json", config, cwd=probe)
        except NoticesError as error:
            raise NoticesError(f"{names}: cargo tree lists this for the build, but cargo-about leaves it out and "
                               f"cannot read it directly either: {error}") from error
    found = []
    for package in packages:
        ids = {item["package"]["id"] for item in result["crates"]
               if recovery_identity(item["package"]) == recovery_identity(package)}
        if not ids:
            raise NoticesError(f"{crate_label(package)}: cargo tree lists this for the build, but cargo-about doesn't, "
                               "so the notices would leave it out")
        licenses = [{**match, "used_by": [{"crate": {"id": package["id"]}}]} for match in result["licenses"]
                    if any(user["crate"]["id"] in ids for user in match["used_by"])]
        found.append((package, licenses))
    return found


def crate_names(keys):
    return ", ".join(f"{name} {version}" for name, version in sorted(keys))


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


def render(program, graph, components, accepted, clarifications, std, bundled, own=()):
    groups = defaultdict(set)
    mpl = set()
    notices = defaultdict(set)
    unmatched = []
    extra = []
    for package_id, package in sorted(graph.packages.items()):
        matches = graph.matches[package_id]
        if not matches:
            declared = package.get("license") or "not declared"
            raise NoticesError(f"{crate_label(package)}: cargo-about produced no text for {declared}")
        library = (package["name"], package["version"], crate_page(package))
        provided = frozenset(part.license for part in bundled.components(package, graph.features[package_id]))
        selection = selected_texts(package, matches, accepted, clarifications, bundled.ignored(package), provided)
        if selection.extra:
            extra.append((library, sorted(selection.extra.items())))
            for filename, text in selection.extra.items():
                if GNU_LICENSE.search(text) and bundled.entry(package) is None:
                    warn(f"{crate_label(package)}: {filename} names a GNU license; check whether that code is in "
                         "the program")
        package_texts = set()
        if selection.unmatched is not None:
            declared = package.get("license") or " AND ".join(sorted(selection.texts))
            unmatched.append((library, declared, sorted(selection.unmatched.items())))
            package_texts = set(selection.unmatched.values())
        for license_id, texts in sorted(selection.texts.items()):
            authors = selection.standard.get(license_id)
            for text in texts:
                if text not in package_texts:
                    groups[license_id, text].add((*library, authors or (), authors is not None,
                                                  selection.origins.get(text, "")))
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
        for name, version, url, authors, fallback, origin in sorted(libraries):
            rust.append(f"- {link(name, url)} {inline(version)}\n")
            if origin:
                rust.append(f"  This package has no such license file. The text comes from the {origin}.\n")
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
    if extra:
        rust.append("### Further license files in these packages\n\n")
        for (name, version, url), files in sorted(extra):
            for filename, text in files:
                rust.append(f"- {link(name, url)} {inline(version)}: {inline(filename)}\n\n"
                            + render_license_text(text, printed))
    if notices:
        rust.append("### Apache notices\n\n")
        for (name, version, url), records in sorted(notices.items()):
            for filename, text in sorted(records):
                rust.append(f"- {link(name, url)} {inline(version)}: {filename}\n\n" + fenced(text))

    other = render_components(components, printed, mpl)
    own = render_own_license(program, own)
    if std is None:
        return components_only(program, other, mpl, own)
    rust_version, entries = std
    stdlib = render_standard_library(entries, printed, mpl)
    template = string.Template((ACTION_DIR / "notices.md.tmpl").read_text(encoding="utf-8"))
    return template.substitute(
        program=inline(program), own=own, rust="".join(rust) or "None.\n",
        rust_version=inline(rust_version), stdlib=stdlib,
        mpl="".join(f"- {link(name + ' ' + version, url)}\n" for name, version, url in sorted(mpl))
        or "None.\n", components=other or "None.\n",
    ).encode("utf-8")


def own_license(names):
    """Read the program's own license. A download is a copy, so MIT and Apache ask for their text in it."""
    names = [name.strip() for name in names.splitlines() if name.strip()] or ["LICENSE"]
    if names == ["none"]:
        return []
    root = Path.cwd()
    for name in names:
        if not contained_file(root, name).is_file():
            raise NoticesError(f"the repository has no {name}. A download must contain the program's own license: add the "
                               "file, name another one in own-license, or set own-license to none if the program has no "
                               "open-source license")
    return [text_file(contained_file(root, name)) for name in names]


def render_own_license(program, texts):
    if not texts:
        return ""
    terms = "this license" if len(texts) == 1 else "any one of these licenses, as you choose"
    return (f"## {inline(program)} itself\n\n{inline(program)} is available under {terms}:\n\n"
            + "".join(fenced(text) for text in texts))


def render_components(components, printed, mpl):
    result = []
    guides = {}
    for component, owners in components:
        version = f" {inline(component.version)}" if component.version else ""
        if component.license == "MPL-2.0":
            mpl.add((component.name, component.version, component.source))
        result.append(f"- {link(component.name, component.source)}{version} — {component.license}\n")
        crates = [owner for owner in owners if owner != PROGRAM]
        if crates:
            result.append(f"  Part of {inline(', '.join(crates))}.\n")
        if component.declared_at:
            result.append(f"  The source has no license file. It declares its license {link('here', component.declared_at)}. "
                          "The standard text is shown.\n"
                          f"  Copyright holders: the authors of {inline(component.name)}, "
                          f"{link('project', component.source)}.\n")
        for note in component.notes:
            result.append(f"  {inline(note)}\n")
        if component.rebuild:
            anchor = guides.setdefault(component.rebuild, f"rebuild-{len(guides) + 1}")
            result.append(f"  You can change this library and use the program with your version. [How to do that](#{anchor}).\n")
        result.append("\n" + render_license_text(component.text, printed))
    for guide, anchor in guides.items():
        result.append(f'<a id="{anchor}"></a>\n\n### Use a changed version of a library under the LGPL\n\n' + fenced(guide))
    return "".join(result)


def components_only(program, components, mpl, own):
    """Write the notices of a program without Rust code."""
    sources = "".join(f"- {link(name + ' ' + version, url)}\n" for name, version, url in sorted(mpl))
    section = f"## Source code of parts under the Mozilla Public License\n\n{sources}\n" if sources else ""
    return (f"{NOTICES_TITLE}{inline(program)}\n\n"
            f"{inline(program)} contains software from the projects below.\n\n{own}{section}"
            f"## Other components\n\n{components}").encode("utf-8")


PROGRAM = "the program's own components list"


def collect_components(options, graph, components_path, accepted, bundled, target, glibc):
    """Combine the program's list with the parts that its crates and build tools bring."""
    lists = []
    for package_id, package in sorted(graph.owned.items()):
        # The crate at the top of a repository can share its list with the program.
        shared = (crate_root(package) / "licenses/components.json").resolve() == components_path
        lists.append((PROGRAM if shared else crate_label(package),
                      owned_components(package, graph.features[package_id], accepted)))
    if PROGRAM not in dict(lists):
        lists.append((PROGRAM, load_components(components_path, Path.cwd() / "licenses", accepted)))
    merged = merge_components(lists)
    found = {component.terms for component, _ in merged}
    automatic = []
    for package_id, package in sorted({**graph.sources, **graph.packages}.items()):
        parts = bundled.components(package, graph.features[package_id])
        for part in parts:
            pinned = PINNED_LICENSES.get(part.license)
            if pinned is not None and hashlib.sha256(part.text.encode("utf-8")).hexdigest() != pinned:
                raise NoticesError(f"{crate_label(package)}: the text of {part.name} is not the one accepted as {part.license}")
            if pinned is None and part.license not in accepted | bundled.reviewed:
                raise NoticesError(f"{crate_label(package)}: {part.name}: license {part.license} is not accepted")
        automatic += [(part, crate_label(package)) for part in parts]
    if options.linker == "zig":
        # The address the owner gives wins, for example over that of a mirror.
        repository = options.repository.strip() or ", ".join(sorted(graph.repositories))
        automatic += [(part, None) for part in buildtools.zig_components(target, glibc, options.program_name, repository)]
    static_runtime = options.msvc_runtime == "static" or not options.msvc_runtime and bool(graph.owned or graph.packages)
    if buildtools.MSVC_TARGET.fullmatch(target) and static_runtime:
        automatic.append((buildtools.microsoft_runtime(), None))
    extra = defaultdict(list)
    parts = {}
    for part, owner in automatic:
        if part.terms not in found:
            parts.setdefault(part.terms, part)
            if owner and owner not in extra[part.terms]:
                extra[part.terms].append(owner)
    merged += [(part, tuple(extra[part.terms])) for part in parts.values()]
    return sorted(merged)


def print_warnings(graph, bundled, components):
    files = {component.file for component, _ in components if component.file}
    for package in sorted(graph.packages.values(), key=package_key):
        warning = bundled.warning(package, files)
        if warning:
            warn(warning)
    for package in sorted(graph.sources.values(), key=package_key):
        warning = bundled.warning(package, files, source_only=True)
        if warning:
            warn(warning)
    for package in sorted(graph.owned.values(), key=package_key):
        found = compiled_code(package)
        if found and not (crate_root(package) / "licenses" / "components.json").is_file():
            warn(f"{crate_label(package)} is a CortexKit crate that compiles or links {found} and has no "
                 "licenses/components.json; if other people wrote that code, list it there")


def warn(message):
    print(f"warning: {message}", file=sys.stderr)
    if os.environ.get("GITHUB_ACTIONS") == "true":
        print(f"::warning title=Third-party notices::{message}")


def job_archive_cache():
    run = os.environ.get("GITHUB_RUN_ID", "")
    attempt = os.environ.get("GITHUB_RUN_ATTEMPT", "")
    job = os.environ.get("GITHUB_JOB", "")
    temp = os.environ.get("RUNNER_TEMP", "")
    if (os.environ.get("GITHUB_ACTIONS") == "true" and temp and re.fullmatch(r"[0-9]+", run)
            and re.fullmatch(r"[0-9]+", attempt) and re.fullmatch(r"[A-Za-z0-9_-]+", job)):
        return Path(temp) / f"third-party-notices-{run}-{attempt}-{job}"
    return None


def manifest_paths(options):
    manifests = sorted({Path(line.strip()).resolve() for value in options.manifest_paths or []
                        for line in value.splitlines() if line.strip()})
    for manifest in manifests:
        if manifest.name != "Cargo.toml" or not manifest.is_file():
            raise NoticesError(f"manifest-paths entry is not a Cargo.toml file: {manifest}")
    return manifests


def validate(options):
    if not options.program_name.strip() or not options.target.strip():
        raise NoticesError("program-name and target are required")
    if options.linker not in {"", "zig"}:
        raise NoticesError("linker must be zig or empty")
    if options.msvc_runtime not in {"", "static", "dynamic"}:
        raise NoticesError("msvc-runtime must be static or dynamic")
    if options.repository.strip() and not web_url(options.repository.strip()):
        raise NoticesError("repository must be an HTTP(S) URL")


def generate_notices(options, about=None):
    manifests = manifest_paths(options)
    validate(options)
    own = own_license(options.own_license)
    target, glibc = buildtools.split_target(options.target.strip())
    policy = load_toml(ACTION_DIR / "about.toml")["accepted"]
    accepted = set(policy)
    licenses = Path.cwd() / "licenses"
    components_path = contained_file(licenses, options.components.strip() or "components.json")
    if not components_path.is_file():
        # Report a missing list before the slow part.
        load_components(components_path, licenses, accepted)
    bundled = BundledCode()
    if not manifests:
        if not load_components(components_path, licenses, accepted):
            raise NoticesError(f"no manifest-paths, and {components_path} is empty; the notices would name nothing")
        merged = collect_components(options, Graph(), components_path, accepted, bundled, target, glibc)
        return render(options.program_name, Graph(), merged, accepted, [], None, bundled, own)
    clarifications = [load_clarifications(base / "about-clarify.toml", accepted)
                      for base in (ACTION_DIR, licenses)]
    std = load_standard_library(policy, target)
    with tempfile.TemporaryDirectory(prefix="notices-tool-") as temporary:
        if about is None:
            about = install_cargo_about(Path(temporary), archive_cache=job_archive_cache())
        graph = cargo_licenses(about, manifests, target, options.features, options.no_default_features)
    merged = collect_components(options, graph, components_path, accepted, bundled, target, glibc)
    report = render(options.program_name, graph, merged, accepted, clarifications, std, bundled, own)
    print_warnings(graph, bundled, merged)
    print(f"Resolved {len(graph.packages)} Rust libraries", file=sys.stderr)
    return report


def finished_notices(options):
    """Read the notices that an earlier step of this run generated, for a check that doesn't generate them again.

    The checksum comes from that step and not from the file, so a file left over from another run or changed since
    then can't pass.
    """
    validate(options)
    path, expected = Path(options.notices), options.notices_sha256.strip().lower()
    if not options.notices:
        raise NoticesError("notices-sha256 needs notices, the path of the file it names")
    if not re.fullmatch(r"[0-9a-f]{64}", expected):
        raise NoticesError("notices needs notices-sha256: pass the sha256 output of the step that generated the file")
    data = path.read_bytes()
    if hashlib.sha256(data).hexdigest() != expected:
        raise NoticesError(f"{path} isn't the file that notices-sha256 names; generate the notices in this run")
    if not data.startswith(f"{NOTICES_TITLE}{inline(options.program_name)}\n".encode("utf-8")):
        raise NoticesError(f"{path} isn't the notices file of {options.program_name}")
    return data


def check_own_notices(path, lines):
    """Return the programs that bring their own notices, after a look at these notices.

    Such a program was built elsewhere, so the build at hand can't name its parts.
    Its own release did that. Here it only has to be true that the notices came along.
    """
    programs = {}
    with zipfile.ZipFile(path) as archive:
        entries = {info.filename: info for info in archive.infolist() if not info.is_dir()}
        for line in filter(None, (line.strip() for line in lines.splitlines())):
            program, separator, notices = (part.strip() for part in line.partition("="))
            if not separator or not program or not notices or program == notices:
                raise NoticesError(f"programs-with-own-notices: write {line!r} as program=notices")
            if program in programs:
                raise NoticesError(f"programs-with-own-notices: {program} is there twice")
            for name in (program, notices):
                if name not in entries:
                    raise NoticesError(f"{path}: {name} isn't in the ZIP; programs-with-own-notices needs the "
                                       "paths as they are in the ZIP")
            text = archive.read(entries[notices]).decode("utf-8", errors="replace")
            if not text.startswith(NOTICES_TITLE):
                raise NoticesError(f"{path}: {notices} isn't a notices file of this step")
            if buildtools.has_unlisted_unwinder(archive.read(entries[program])) and "LLVM libunwind" not in text:
                raise NoticesError(f"{path}: {program} contains LLVM's libunwind, but {notices} doesn't name it")
            programs[program] = notices
    return programs


def check_linker(path, with_own_notices=()):
    """Refuse a program with LLVM's unwinder if the inputs don't say that Zig linked it."""
    with zipfile.ZipFile(path) as archive:
        for info in archive.infolist():
            if info.filename in with_own_notices:
                continue
            if not info.is_dir() and buildtools.has_unlisted_unwinder(archive.read(info)):
                raise NoticesError(f"{path}: {info.filename} contains LLVM's libunwind, which Zig links in, but the "
                                   "linker input is missing; set linker: zig in the generate and check steps")


def check_zip(path, expected, origin):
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
        # A match with the bytes generated in this run also checks every library in the resolved build.
        with archive.open(entry) as actual:
            if actual.read(len(expected) + 1) != expected:
                raise NoticesError(f"{path}: {entry.filename} does not match {origin}")


def action_options():
    def value(key):
        return os.environ.get("NOTICES_" + key, "")

    no_defaults = value("NO_DEFAULT_FEATURES").strip().lower()
    if no_defaults not in {"", "true", "false"}:
        raise NoticesError("no-default-features must be true or false")
    return argparse.Namespace(
        mode=value("MODE"), manifest_paths=[value("MANIFEST_PATHS")], target=value("TARGET"),
        features=value("FEATURES"), no_default_features=no_defaults == "true",
        output=value("OUTPUT") or NOTICE_NAME, program_name=value("PROGRAM_NAME"),
        archive=value("ARCHIVE"), components=value("COMPONENTS"), linker=value("LINKER").strip(),
        repository=value("REPOSITORY"), msvc_runtime=value("MSVC_RUNTIME").strip(),
        own_license=value("OWN_LICENSE"), programs_with_own_notices=value("PROGRAMS_WITH_OWN_NOTICES"),
        notices=value("NOTICES"), notices_sha256=value("NOTICES_SHA256"),
    )


def parse_args(argv):
    parser = argparse.ArgumentParser(description=__doc__)
    modes = parser.add_subparsers(dest="mode", required=True)
    install = modes.add_parser("install", help="install the pinned generator (for offline tests)")
    install.add_argument("--directory", required=True, type=Path)
    for mode in ("generate", "check"):
        sub = modes.add_parser(mode)
        sub.add_argument("--manifest-paths", action="append", default=[],
                         help="newline-separated Cargo.toml paths; repeatable; omit for a program without Rust code")
        sub.add_argument("--target", required=True, help="target triple of the shipped program")
        sub.add_argument("--features", default="", help="space- or comma-separated Cargo features")
        sub.add_argument("--no-default-features", action="store_true")
        sub.add_argument("--program-name", required=True)
        sub.add_argument("--components", default="components.json",
                         help="components list, relative to licenses/ (default: %(default)s)")
        sub.add_argument("--linker", default="", choices=("", "zig"), help="set to zig if Zig linked the program")
        sub.add_argument("--repository", default="", help="public repository of the program, if Cargo.toml names none")
        sub.add_argument("--msvc-runtime", default="", choices=("", "static", "dynamic"),
                         help="Microsoft C runtime of a *-pc-windows-msvc program (default: static)")
        sub.add_argument("--own-license", default="LICENSE",
                         help="newline-separated license files of the program itself, or none (default: %(default)s)")
        sub.add_argument("--output", default=NOTICE_NAME, help="output path (generate only)")
        if mode == "check":
            sub.add_argument("--archive", required=True, help="finished ZIP archive")
            sub.add_argument("--programs-with-own-notices", default="",
                             help="newline-separated program=notices, both as paths in the ZIP")
            sub.add_argument("--notices", default="",
                             help="file that generate wrote in this run; it is compared instead of generated again")
            sub.add_argument("--notices-sha256", default="", help="its checksum, as generate reported it")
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
        origin = "freshly generated notices"
        if options.mode == "check" and (options.notices or options.notices_sha256):
            expected = finished_notices(options)
            origin = f"the notices that this run generated, {options.notices}"
        else:
            expected = generate_notices(options)
        if options.mode == "check":
            target, _ = buildtools.split_target(options.target.strip())
            finished = check_own_notices(Path(options.archive), options.programs_with_own_notices)
            if manifest_paths(options) and buildtools.GNU_TARGET.fullmatch(target) and not options.linker:
                check_linker(Path(options.archive), finished)
            check_zip(Path(options.archive), expected, origin)
            print(f"Verified {NOTICE_NAME} in {options.archive}")
        else:
            output = Path(options.output)
            output.parent.mkdir(parents=True, exist_ok=True)
            output.write_bytes(expected)
            digest = hashlib.sha256(expected).hexdigest()
            print(f"Wrote {output}, SHA-256 {digest}")
            if argv == ["action"] and os.environ.get("GITHUB_OUTPUT"):
                with open(os.environ["GITHUB_OUTPUT"], "a", encoding="utf-8") as outputs:
                    outputs.write(f"sha256={digest}\n")
    except (NoticesError, OSError, ValueError, RuntimeError, tarfile.TarError, zipfile.BadZipFile) as error:
        print(f"third-party notices: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
