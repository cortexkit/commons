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
        self.outputs = self.root / "outputs"
        self.page("# Sample Plain Name\n\nSample does one thing.\n")
        self.manifest(CORE)

    def page(self, text):
        (self.root / "page.md").write_text(text, encoding="utf-8")

    def manifest(self, value):
        (self.root / "release-manifest.json").write_text(json.dumps(value), encoding="utf-8")

    def run_script(self, *extra, version="0.1.0"):
        return subprocess.run(
            [sys.executable, str(SCRIPT), "--module-id", "sample", "--version", version,
             "--page", str(self.root / "page.md"), "--manifest", str(self.root / "release-manifest.json"),
             "--first-version", "0.1.0", "--output", str(self.root / "out"), *extra],
            env={**os.environ, "GITHUB_OUTPUT": str(self.outputs)},
            capture_output=True, text=True, encoding="utf-8", check=False,
        )

    def text(self, *extra, version="0.1.0"):
        result = self.run_script(*extra, version=version)
        self.assertEqual(result.returncode, 0, result.stderr)
        out = self.root / "out"
        return (out / "title.txt").read_text(encoding="utf-8"), (out / "text.md").read_text(encoding="utf-8")

    def refused(self, reason, *extra, version="0.1.0"):
        result = self.run_script(*extra, version=version)
        self.assertNotEqual(result.returncode, 0, result.stdout)
        self.assertIn(reason, result.stderr)
        self.assertFalse((self.root / "out").exists())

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
