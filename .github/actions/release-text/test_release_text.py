"""Exercise the release text step's script on small module pages."""

import io
import json
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

import release_text

SCRIPT = Path(release_text.__file__).resolve()
DOCS = "https://docs.cortexkit.io/sample/"
CORE = {"requires_core": "0.25.12"}


class ReleaseTextTests(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name)
        self.changes = self.root / "changes.md"
        self.changelog = self.root / "CHANGELOG.md"
        self.out = self.root / "out"
        self.outputs = self.root / "outputs"
        self.page("# Sample Plain Name\n\nSample does one thing.\n")
        self.manifest(CORE)

    def page(self, text):
        (self.root / "page.md").write_text(text, encoding="utf-8")

    def manifest(self, value):
        (self.root / "release-manifest.json").write_text(json.dumps(value), encoding="utf-8")

    def run_script(self, *extra, version="0.1.0"):
        return subprocess.run(
            [sys.executable, "-B", str(SCRIPT), "--module-id", "sample", "--version", version,
             "--page", str(self.root / "page.md"), "--manifest", str(self.root / "release-manifest.json"),
             "--first-version", "0.1.0", "--output", str(self.out), *extra],
            env={**os.environ, "GITHUB_OUTPUT": str(self.outputs)},
            capture_output=True, text=True, encoding="utf-8", check=False,
        )

    def text(self, *extra, version="0.1.0"):
        result = self.run_script(*extra, version=version)
        self.assertEqual(result.returncode, 0, result.stderr)
        return (self.out / "title.txt").read_text(encoding="utf-8"), (self.out / "text.md").read_text(encoding="utf-8")

    def refused(self, reason, *extra, version="0.1.0"):
        result = self.run_script(*extra, version=version)
        self.assertNotEqual(result.returncode, 0, result.stdout)
        self.assertIn(reason, result.stderr)
        self.assertFalse(self.out.exists())

    def test_title_and_text_come_from_the_page_and_the_manifest(self):
        self.page(
            "# Sample Plain Name\n\n## Intro\n\nSample helps with [many\nthings](../other.md), e.g. one or two."
            " It does more, too.\n\n- a list\n"
        )
        title, text = self.text()
        self.assertEqual(title, "Sample Plain Name (Sample) 0.1.0\n")
        self.assertEqual(text.splitlines()[0], "Sample helps with many things, e.g. one or two.")
        self.assertIn("It needs CortexKit 0.25.12 or newer.", text)
        self.assertTrue(text.endswith(f"]({DOCS})\n"), text)
        written = dict(line.split("=", 1) for line in self.outputs.read_text(encoding="utf-8").splitlines())
        self.assertEqual(written["title"] + "\n", title)
        self.assertEqual(Path(written["text-file"]).read_text(encoding="utf-8"), text)

    def test_the_text_says_what_kind_of_version_it_is(self):
        self.changes.write_text("- New.\n", encoding="utf-8")
        for version, words in (
            ("0.1.1", "This is an alpha version. It needs"),
            ("1.0.0-alpha.9", "This is an alpha version. It needs"),
            ("1.0.0-beta.2", "This is a beta version. It needs"),
            ("1.0.0", "\nIt needs"),
        ):
            with self.subTest(version=version):
                _, text = self.text("--changes", str(self.changes), version=version)
                self.assertIn(words, text)

    def test_a_module_can_have_its_own_name_and_docs_address(self):
        title, text = self.text("--module-name", "SAMPLE", "--docs", "https://example.com/docs/")
        self.assertEqual(title, "Sample Plain Name (SAMPLE) 0.1.0\n")
        self.assertTrue(text.endswith("](https://example.com/docs/)\n"), text)

    def test_every_version_but_the_first_lists_its_changes(self):
        _, first = self.text("--changes", str(self.changes))
        self.assertNotIn("What's new", first)
        for written in ("- One fix.\n", "# Sample 0.2.0\n\n- One fix.\n"):
            with self.subTest(written=written):
                self.changes.write_text(written, encoding="utf-8")
                _, text = self.text("--changes", str(self.changes), version="0.2.0")
                self.assertTrue(text.endswith(f"]({DOCS})\n\n## What's new\n\n- One fix.\n"), text)

    def test_missing_changes_are_refused(self):
        self.refused("needs its changes", "--changes", "", version="0.2.0")
        self.refused("changes.md", "--changes", str(self.changes), version="0.2.0")
        self.changes.write_text("\n", encoding="utf-8")
        self.refused("no changes given", "--changes", str(self.changes), version="0.2.0")
        self.changes.write_text("# Sample 0.2.0\n", encoding="utf-8")
        self.refused("only a heading", "--changes", str(self.changes), version="0.2.0")

    def test_release_uses_only_the_newest_bullets_and_copies_the_checked_file(self):
        data = "## 0.2.0\n- Show café names.\n- Keep two  spaces.\n\n## 0.1.0\n- First.".encode("utf-8")
        self.changelog.write_bytes(data)
        _, text = self.text("--changelog", str(self.changelog), version="0.2.0")
        self.assertEqual(text.split("## What's new\n\n")[1], "- Show café names.\n- Keep two  spaces.\n")
        written = dict(line.split("=", 1) for line in self.outputs.read_text(encoding="utf-8").splitlines())
        copied = self.out / "CHANGELOG.md"
        self.assertEqual(Path(written["changelog-file"]), copied)
        self.assertEqual(copied.read_bytes(), data)

    def test_changelog_and_changes_are_mutually_exclusive_even_for_a_first_release(self):
        self.refused("either --changelog or --changes, not both", "--changelog", str(self.changelog),
                     "--changes", str(self.changes))

    def test_newest_heading_must_match_the_release_version(self):
        self.changelog.write_bytes(b"## 0.3.0\n- Later.\n## 0.2.0\n- Earlier.\n")
        for version in ("0.4.0", "0.2.0"):
            with self.subTest(version=version):
                self.refused(f"CHANGELOG.md: line 1: Put '## {version}' first", "--changelog", str(self.changelog),
                             version=version)

    def test_changelog_requirements_match_catalog_vectors_without_legacy_changes(self):
        vectors = json.loads((SCRIPT.parent / "vectors" / "changelog.json").read_text(encoding="utf-8"))
        for index, case in enumerate(vectors["requirement"]):
            with self.subTest(case=case):
                self.out = self.root / f"out-{index}"
                version = "0.2.0" if case["has_prior_release"] else "0.1.0"
                extra = []
                if case["has_changelog"]:
                    self.changelog.write_bytes(f"## {version}\n- A useful change.\n".encode("utf-8"))
                    extra = ["--changelog", str(self.changelog)]
                if case["refusal"]:
                    self.assertEqual(case["refusal"]["code"], "changelog_missing")
                    self.refused("pass --changelog or --changes", *extra, version=version)
                else:
                    _, text = self.text(*extra, version=version)
                    self.assertEqual("## What's new\n\n- A useful change.\n" in text, case["has_changelog"])
                    self.assertEqual((self.out / "CHANGELOG.md").is_file(), case["has_changelog"])

    def test_even_the_first_release_checks_a_supplied_changelog(self):
        self.changelog.write_bytes(b"## 0.1.0\n- [A link](elsewhere)")
        self.refused("CHANGELOG.md: line 2: Use plain text", "--changelog", str(self.changelog))

    def test_a_changelog_path_must_exist_even_for_the_first_release(self):
        self.refused(str(self.changelog), "--changelog", str(self.changelog))

    def test_missing_facts_are_refused_instead_of_left_out(self):
        for page, manifest, version, reason in [
            ("# Name\n\n- only a list\n", CORE, "0.1.0", "before any list"),
            ("Text without a name.\n", CORE, "0.1.0", "first-level heading"),
            ("# Name\n\nNo end\n", CORE, "0.1.0", "no complete sentence"),
            ("# Name\n\nFine.\n", {}, "0.1.0", "names no requires_core"),
            ("# Name\n\nFine.\n", CORE, "v0.1.0", "not a version"),
        ]:
            with self.subTest(reason=reason):
                self.page(page)
                self.manifest(manifest)
                self.refused(reason, version=version)
        self.refused("not a module id", "--module-id", "Sample")
        self.refused("https://", "--docs", "http://example.com/")

    def test_a_dead_docs_link_stops_the_release(self):
        def answers(*statuses):
            replies = []
            for status in statuses:
                if status == 200:
                    reply = mock.MagicMock()
                    reply.__enter__.return_value.status = 200
                else:
                    reply = release_text.urllib.error.HTTPError(DOCS, status, "", {}, io.BytesIO())
                replies.append(reply)
            return mock.patch.object(release_text.urllib.request, "urlopen", side_effect=replies)

        with mock.patch.object(release_text.time, "sleep"):
            with answers(503, 200):
                release_text.check_docs(DOCS)
            with answers(404, 404, 404), self.assertRaisesRegex(ValueError, "answers 404, not 200"):
                release_text.check_docs(DOCS)


if __name__ == "__main__":
    unittest.main()
