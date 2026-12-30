import json
import subprocess
import sys
import tempfile
import unittest
from dataclasses import asdict
from pathlib import Path

from changelog import ChangelogError, parse


HERE = Path(__file__).parent


def input_bytes(recipe):
    if isinstance(recipe, str):
        return recipe.encode("utf-8")
    parts = []
    for part in recipe:
        if isinstance(part, str):
            parts.append(part.encode("utf-8"))
        elif "hex" in part:
            parts.append(bytes.fromhex(part["hex"]))
        else:
            parts.append((part["repeat"] * part["count"]).encode("utf-8"))
    return b"".join(parts)


def expand(value):
    if isinstance(value, dict):
        if "repeat" in value:
            return value["repeat"] * value["count"]
        if "repeat_items" in value:
            return [expand(value["repeat_items"]) for _ in range(value["count"])]
        return {key: expand(item) for key, item in value.items()}
    if isinstance(value, list):
        return [expand(item) for item in value]
    return value


class ChangelogTests(unittest.TestCase):
    def test_parser_matches_catalog_vectors(self):
        vectors = json.loads((HERE / "vectors" / "changelog.json").read_text(encoding="utf-8"))
        for case in vectors["parse"]:
            with self.subTest(case=case["name"]):
                data = input_bytes(case["input"])
                version = case.get("version", "1.0.3")
                if "input_bytes" in case:
                    self.assertEqual(len(data), case["input_bytes"])
                if "refusal" in case:
                    refusal = case["refusal"]
                    with self.assertRaises(ChangelogError) as caught:
                        parse(data, version)
                    self.assertEqual(caught.exception.reason, refusal["reason"])
                    self.assertEqual(caught.exception.line, int(refusal["field"]) if refusal["field"] else None)
                else:
                    self.assertEqual([asdict(section) for section in parse(data, version)], expand(case["sections"]))

    def test_semver_prerelease_identifier_precedence(self):
        versions = [
            "1.0.0", "1.0.0-alpha9", "1.0.0-alpha10", "1.0.0-alpha.10", "1.0.0-alpha.2",
            "1.0.0-alpha", "1.0.0-123", "1.0.0-9",
        ]
        data = "".join(f"## {version}\n- Change.\n" for version in versions).encode("utf-8")
        self.assertEqual([section.version for section in parse(data, "1.0.0")], versions)
        with self.assertRaises(ChangelogError) as caught:
            parse(b"## 1.0.0-alpha10\n- Latest.\n## 1.0.0-alpha9\n- Earlier.", "1.0.0-alpha10")
        self.assertEqual((caught.exception.reason, caught.exception.line), ("order", 3))

    def test_numeric_prerelease_identifiers_cannot_have_leading_zeroes(self):
        with self.assertRaises(ChangelogError) as caught:
            parse(b"## 1.0.0-rc.01\n- Change.", "1.0.0-rc.01")
        self.assertEqual((caught.exception.reason, caught.exception.line), ("heading", 1))

    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.file = Path(scratch.name) / "CHANGELOG.md"

    def run_script(self, command, *args):
        return subprocess.run(
            [sys.executable, "-B", str(HERE / "changelog.py"), command, str(self.file), *args],
            capture_output=True, text=True, encoding="utf-8", check=False,
        )

    def test_check_reports_success_or_the_refusal_with_its_line(self):
        self.file.write_bytes(b"## 0.4.301\n- Change.\n")
        result = self.run_script("check", "--version", "0.4.301")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout, "ok\n")

        result = self.run_script("check", "--version", "0.4.302")
        self.assertNotEqual(result.returncode, 0, result.stdout)
        self.assertIn("CHANGELOG.md: line 1: Put '## 0.4.302' first", result.stderr)

    def test_show_prints_sections_after_from_through_to_in_file_order(self):
        self.file.write_bytes(
            b"## 0.4.301\n- Later.\n## 0.4.300\n- New.\n- Also new.\n"
            b"## 0.4.299\n- Earlier.\n## 0.4.298\n- Installed.\n"
        )
        result = self.run_script("show", "--from", "0.4.298", "--to", "0.4.300")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(result.stdout, "## 0.4.300\n- New.\n- Also new.\n## 0.4.299\n- Earlier.\n")


if __name__ == "__main__":
    unittest.main()
