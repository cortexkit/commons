"""Types and file helpers shared by the notices scripts."""

from dataclasses import dataclass
from pathlib import Path
from urllib.parse import urlsplit


class NoticesError(Exception):
    """An input or dependency that makes the release notices incomplete."""


@dataclass(frozen=True, order=True)
class Component:
    """A part of the program that isn't listed as a third-party Rust crate."""

    name: str
    version: str
    license: str
    source: str
    text: str
    # Set when the part is one file whose license is accepted only for that file.
    file: str = ""
    # Set when the source names a license but has no license file.
    declared_at: str = ""
    # Plain sentences printed under the heading.
    notes: tuple[str, ...] = ()
    # Where to get the source of a library under the LGPL, and how to use a changed copy.
    rebuild: str = ""

    @property
    def terms(self):
        return self.name, self.version, self.license, self.text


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


def public_build_note(program, repository, filename):
    return (f"The complete source code and build steps of {program} are public at {repository}, "
            f"so anyone can rebuild it with a changed version of {filename}.")
