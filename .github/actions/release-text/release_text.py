#!/usr/bin/env python3
"""Write the title and text of a CortexKit module's GitHub release.

The plain name and the sentence about what the module does come from its docs
page, and the oldest supported core from the release manifest, so nobody types
them a second time. README.md explains the inputs. This needs only Python.
"""

import argparse
import json
import os
import re
import sys
import time
import urllib.error
import urllib.request
from pathlib import Path

from changelog import read_changelog

TEXT = """{sentence}

CortexKit installs this for you: run `ck setup`, or `ck upgrade` if you already have it. You don't need to download the files below.

{stage}It needs CortexKit {core} or newer.

[What it does and how to set it up]({docs})
"""
VERSION = re.compile(r"\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?")
# A period after one of these doesn't end the sentence.
ABBREVIATION = re.compile(r"(?:\be\.g|\bi\.e|\betc|\bvs)\.$", re.IGNORECASE)


def stage(version):
    """What kind of version this is, in a sentence, or nothing for a finished one."""
    number, _, suffix = version.partition("-")
    if suffix.startswith("beta"):
        return "This is a beta version. "
    # Before 1.0.0 every version is an alpha, also one without a suffix.
    if suffix or number.startswith("0."):
        return "This is an alpha version. "
    return ""


def first_sentence(paragraph):
    for end in re.finditer(r"[.!?](?=\s|$)", paragraph):
        sentence = paragraph[: end.end()]
        if not ABBREVIATION.search(sentence):
            return sentence
    raise ValueError("the docs page's first paragraph has no complete sentence")


def read_page(page):
    """The plain name and the first sentence of a module's docs page."""
    blocks = [" ".join(block.split()) for block in re.split(r"\n\s*\n", page.read_text(encoding="utf-8"))]
    blocks = [block for block in blocks if block]
    if not blocks or not blocks[0].startswith("# "):
        raise ValueError(f"{page.name}: the page must start with its name as a first-level heading")
    # Some pages have a heading such as "Intro" between the name and the text.
    paragraph = next((block for block in blocks[1:] if not block.startswith("#")), None)
    if paragraph is None or re.match(r"(?:[-*>|]|```|\d+\.) ?", paragraph):
        raise ValueError(f"{page.name}: the page must say in a sentence what the module does before any list")
    sentence = first_sentence(paragraph)
    # Links on a docs page are relative to the site and would be dead on GitHub.
    return blocks[0][2:], re.sub(r"\[([^\]]+)\]\([^)]*\)", r"\1", sentence)


def read_changes(path, version, first_version):
    """This version's changes, or None for the module's first version."""
    if version == first_version:
        return None
    if path is None:
        raise ValueError(
            f"{version} isn't the first version ({first_version or 'none given'}), so it needs its changes: "
            "pass --changelog or --changes"
        )
    changes = path.read_text(encoding="utf-8").strip()
    if not changes:
        raise ValueError(f"{path}: no changes given")
    # The text has its own heading for them.
    if changes.startswith("# "):
        changes = changes.partition("\n")[2].strip()
        if not changes:
            raise ValueError(f"{path}: only a heading, no changes given")
    return changes


def check_docs(address):
    """Refuse a release whose text would carry a dead link."""
    request = urllib.request.Request(address, headers={"User-Agent": "cortexkit-release"})
    for attempt in range(3):
        if attempt:
            time.sleep(5)
        try:
            with urllib.request.urlopen(request, timeout=20) as answer:
                status = answer.status
        except urllib.error.HTTPError as error:
            status = error.code
        except OSError as error:
            status = error
        if status == 200:
            return
    raise ValueError(f"the docs page {address} answers {status}, not 200")


def write(args):
    if args.changelog is not None and args.changes is not None:
        raise ValueError("pass either --changelog or --changes, not both")
    if not VERSION.fullmatch(args.version):
        raise ValueError(f"{args.version!r} is not a version such as 0.1.0")
    if not re.fullmatch(r"[a-z0-9]+(?:-[a-z0-9]+)*", args.module_id):
        raise ValueError(f"{args.module_id!r} is not a module id such as striatum")
    docs = args.docs or f"https://docs.cortexkit.io/{args.module_id}/"
    if not docs.startswith("https://"):
        raise ValueError("the docs address must start with https://")
    name, sentence = read_page(args.page)
    core = json.loads(args.manifest.read_text(encoding="utf-8")).get("requires_core")
    if not core:
        raise ValueError(f"{args.manifest.name} names no requires_core")
    text = TEXT.format(sentence=sentence, stage=stage(args.version), core=core, docs=docs)
    changelog = None
    if args.changelog is not None:
        changelog, sections = read_changelog(args.changelog, args.version)
        changes = sections[0].bullets()
    else:
        changes = read_changes(args.changes, args.version, args.first_version)
    if changes:
        text += f"\n## What's new\n\n{changes}\n"
    if args.check_docs:
        check_docs(docs)
    title = f"{name} ({args.module_name or args.module_id.capitalize()}) {args.version}"
    args.output.mkdir(parents=True, exist_ok=True)
    # Bytes keep the line endings the same on every system.
    (args.output / "title.txt").write_bytes(f"{title}\n".encode())
    (args.output / "text.md").write_bytes(text.encode())
    changelog_file = args.output / "CHANGELOG.md"
    if changelog is not None:
        changelog_file.write_bytes(changelog)
    # Set only inside a GitHub workflow step.
    if outputs := os.environ.get("GITHUB_OUTPUT"):
        with open(outputs, "a", encoding="utf-8", newline="\n") as file:
            file.write(f"title={title}\ntext-file={(args.output / 'text.md').as_posix()}\n")
            if changelog is not None:
                file.write(f"changelog-file={changelog_file.as_posix()}\n")
    print(f"{title}\n\n{text}")


def optional_path(value):
    return Path(value) if value else None


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--module-id", required=True, help="such as striatum")
    parser.add_argument("--module-name", default="", help="name in the title; default: the id with a capital letter")
    parser.add_argument("--version", required=True)
    parser.add_argument("--page", type=Path, required=True, help="the module's docs page")
    parser.add_argument("--manifest", type=Path, required=True, help="release-manifest.json")
    parser.add_argument("--changelog", type=optional_path, help="cumulative CHANGELOG.md")
    parser.add_argument("--changes", type=optional_path, help="legacy Markdown file with this version's changes")
    parser.add_argument("--first-version", default="", help="the module's first public version")
    parser.add_argument("--docs", default="", help="public address of the docs page")
    parser.add_argument("--check-docs", action="store_true", help="stop unless the docs address answers 200")
    parser.add_argument("--output", type=Path, required=True, help="folder for title.txt, text.md and any CHANGELOG.md")
    try:
        write(parser.parse_args())
    except (OSError, ValueError) as error:
        sys.exit(f"release text: {error}")


if __name__ == "__main__":
    main()
