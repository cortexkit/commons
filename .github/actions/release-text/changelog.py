"""Check and show a cumulative CortexKit CHANGELOG.md."""

import argparse
import re
import sys
from dataclasses import dataclass
from pathlib import Path


MAX_BYTES = 32 * 1024
MAX_ENTRIES = 10
MAX_CHARS = 200
VERSION = re.compile(
    r"(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)"
    r"(?:-([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?"
)
NOT_PLAIN = re.compile(
    r"[\x00-\x1f\x7f-\x9f\u061c\u200e\u200f\u2028-\u202e\u2066-\u2069]"
    r"|\]\(|!\[|<[a-z/!]|https?://",
    re.ASCII | re.IGNORECASE,
)
MESSAGES = {
    "encoding": "Save a nonempty UTF-8 changelog with LF line endings and no byte-order mark.",
    "too_large": "Keep the changelog at or below 32 KiB.",
    "preamble": "Start the file with a version heading such as '## 1.0.0'.",
    "heading": "Write a heading like '## 1.0.0' or '## 1.0.0-rc.1', with no build metadata or extra text.",
    "order": "Put version headings in strictly descending SemVer order, newest first.",
    "entry": "Give each version 1 to 10 '- ' bullets of 1 to 200 characters, without extra spaces at either end.",
    "too_many_entries": "Keep at most 10 bullets under each version heading.",
    "text_not_plain": "Use plain text without links, images, HTML, or control characters.",
}


class ChangelogError(ValueError):
    def __init__(self, reason, line=None, message=None):
        self.reason = reason
        self.line = line
        location = f"line {line}: " if line is not None else ""
        super().__init__(location + (message or MESSAGES[reason]))


@dataclass
class Section:
    version: str
    changes: list[str]

    def bullets(self):
        return "\n".join(f"- {change}" for change in self.changes)


def version_key(version):
    match = VERSION.fullmatch(version)
    prerelease = match[4].split(".") if match and match[4] else []
    if not match or any(part.isdigit() and part.startswith("0") and len(part) > 1 for part in prerelease):
        raise ValueError(f"{version!r} is not a version such as 0.1.0 or 0.1.0-rc.1")
    # Equal-length digit strings sort numerically without an integer size limit.
    core = tuple((len(part), part) for part in match.group(1, 2, 3))
    identifiers = tuple((False, len(part), part) if part.isdigit() else (True, 0, part) for part in prerelease)
    return core, not prerelease, identifiers


def parse(data, expected_version=None):
    if len(data) > MAX_BYTES:
        raise ChangelogError("too_large")
    if not data or data.startswith(b"\xef\xbb\xbf") or b"\r" in data:
        raise ChangelogError("encoding")
    try:
        text = data.decode("utf-8")
    except UnicodeDecodeError as error:
        raise ChangelogError("encoding") from error

    lines = text.removesuffix("\n").split("\n")
    sections = []
    previous = None
    heading_line = 1
    for line_no, line in enumerate(lines, 1):
        if line.startswith("## "):
            if sections and not sections[-1].changes:
                raise ChangelogError("entry", line_no)
            version = line[3:]
            try:
                key = version_key(version)
            except ValueError as error:
                raise ChangelogError("heading", line_no) from error
            if previous is None and expected_version is not None and version != expected_version:
                raise ChangelogError(
                    "version_mismatch", line_no,
                    f"Put '## {expected_version}' first for this release; the first heading is '## {version}'.",
                )
            if previous is not None and key >= previous:
                raise ChangelogError("order", line_no)
            sections.append(Section(version, []))
            previous = key
            heading_line = line_no
            continue

        if not sections:
            raise ChangelogError("preamble", line_no)
        changes = sections[-1].changes
        if not line and changes and line_no < len(lines) and lines[line_no].startswith("## "):
            continue
        if not line.startswith("- "):
            raise ChangelogError("entry", line_no)
        if len(changes) == MAX_ENTRIES:
            raise ChangelogError("too_many_entries", line_no)
        entry = line[2:]
        if not 1 <= len(entry) <= MAX_CHARS or entry.startswith(" ") or entry.endswith(" "):
            raise ChangelogError("entry", line_no)
        if NOT_PLAIN.search(entry):
            raise ChangelogError("text_not_plain", line_no)
        changes.append(entry)

    if not sections[-1].changes:
        raise ChangelogError("entry", heading_line)
    return sections


def read_changelog(path, expected_version=None):
    if expected_version is not None:
        version_key(expected_version)
    with path.open("rb") as file:
        data = file.read(MAX_BYTES + 1)
    try:
        return data, parse(data, expected_version)
    except ChangelogError as error:
        raise ValueError(f"{path}: {error}") from error


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    check = commands.add_parser("check", help="check the file for a release")
    check.add_argument("file", type=Path)
    check.add_argument("--version", required=True)
    show = commands.add_parser("show", help="show sections after --from through --to, newest first")
    show.add_argument("file", type=Path)
    show.add_argument("--from", dest="from_version", required=True)
    show.add_argument("--to", required=True)
    args = parser.parse_args()
    try:
        if args.command == "check":
            read_changelog(args.file, args.version)
            print("ok")
        else:
            start, end = version_key(args.from_version), version_key(args.to)
            _, sections = read_changelog(args.file)
            for section in sections:
                if start < version_key(section.version) <= end:
                    print(f"## {section.version}\n{section.bullets()}")
    except (OSError, ValueError) as error:
        sys.exit(f"changelog: {error}")


if __name__ == "__main__":
    main()
