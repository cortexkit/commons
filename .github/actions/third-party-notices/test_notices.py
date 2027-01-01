"""Offline Cargo fixtures and a smoke test using the commons lockfile."""

import contextlib
import hashlib
import io
import json
import os
import re
import shutil
import sys
import tarfile
import tempfile
import unittest
import urllib.error
import zipfile
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch
from urllib.parse import quote

import buildtools
import notices
import texts


REPO = notices.ACTION_DIR.parents[2]
MIT = (REPO / "third_party/tryhard/LICENSE-MIT").read_text(encoding="utf-8")
APACHE = (REPO / "third_party/tryhard/LICENSE-APACHE").read_text(encoding="utf-8")
OWN_LICENSE = (REPO / "crates/cortexkit-chatgpt-policy/LICENSE").read_text(encoding="utf-8")
PROGRAM_LICENSE = "Example App's own terms.\nCopyright (c) 2026 Example Owner\n"
LINUX = "x86_64-unknown-linux-gnu"
WINDOWS = "aarch64-pc-windows-msvc"
PROJECT = "https://github.com/example/example-project"
STD_TEXT = "Example toolchain MIT terms. Copyright © Example Rust Authors."
STD_HTML = f'''<!DOCTYPE html>
<html><body>
<h2 id="in-tree-files">In-tree files</h2>
<div>
  <p><b>File/Directory:</b> <code>library/std</code></p>
  <p><b>License:</b> MIT</p>
  <p><b>Copyright:</b> 1984 Caf&eacute; Authors</p>
  <p><b>Exceptions:</b></p>
  <div>
    <p><b>File/Directory:</b> <code>fuchsia.rs</code></p>
    <p><b>License:</b> MIT</p>
    <p><b>Copyright:</b> 1995 Example Fuchsia Authors</p>
  </div>
  <div>
    <p><b>File/Directory:</b></p>
    <p><b>License:</b> MIT</p>
    <p><b>Copyright:</b> 1996 Authors of an unnamed group</p>
  </div>
</div>
<h2 id="out-of-tree-dependencies">Out-of-tree dependencies</h2>
<h3>📦 dual-example-1.2.3</h3>
<p><b>URL:</b> <a href="https://crates.io/crates/dual-example/1.2.3">https://crates.io/crates/dual-example/1.2.3</a></p>
<p><b>Authors:</b> Example Maintainer</p>
<p><b>License:</b> GPL-3.0-only OR MIT</p>
<p><b>Notices:</b>
  <details><summary><code>LICENSE-MIT</code></summary><pre>{STD_TEXT}</pre></details>
  <details><summary><code>LICENSE-GPL</code></summary><pre>This is the rejected GPL alternative.</pre></details>
</p>
<h3>📦 repeated-example-0.1.0</h3>
<p><b>URL:</b> https://crates.io/crates/repeated-example/0.1.0</p>
<p><b>License:</b> MIT</p>
<details><summary>LICENSE-MIT</summary><pre>{STD_TEXT}</pre></details>
</body></html>'''


class NoticesTests(unittest.TestCase):
    def setUp(self):
        scratch = self.enterContext(tempfile.TemporaryDirectory(prefix="notices-test-"))
        # Cargo reports resolved paths, and macOS reaches its temporary directory through a link.
        self.root = Path(scratch).resolve()
        self.work = self.root / "workspace"
        self.licenses = self.work / "licenses"
        self.licenses.mkdir(parents=True)
        self.components = self.licenses / "components.json"
        self.components.write_text("[]", encoding="utf-8")
        (self.work / "LICENSE").write_text(PROGRAM_LICENSE, encoding="utf-8")
        self.enterContext(contextlib.chdir(self.work))
        self.enterContext(patch.dict(os.environ, {"CARGO_NET_OFFLINE": "true"}))
        sysroot = self.root / "sysroot"
        self.std_doc = sysroot / "share/doc/rust/COPYRIGHT-library.html"
        self.std_licenses = self.std_doc.parent / "licenses"
        self.std_licenses.mkdir(parents=True)
        self.std_doc.write_text(STD_HTML, encoding="utf-8")
        (self.std_licenses / "MIT.txt").write_text(STD_TEXT, encoding="utf-8")
        self.rust_version = "1.88.0"
        self.std_lock = sysroot / "lib/rustlib/src/rust/library/Cargo.lock"
        self.write_std_lock()
        command = notices.command

        def fake_rustc(args, env=None, cwd=None):
            if args[0] == "rustc":
                assert env is not None
                self.assertEqual(env["RUSTUP_AUTO_INSTALL"], "0")
            if args == ["rustc", "--version"]:
                return SimpleNamespace(stdout=f"rustc {self.rust_version} (fake)\n")
            if args == ["rustc", "--print", "sysroot"]:
                return SimpleNamespace(stdout=str(sysroot) + "\n")
            return command(args, env=env, cwd=cwd)

        self.enterContext(patch.object(notices, "command", side_effect=fake_rustc))

    def write_std_lock(self):
        packages = notices.load_toml(notices.STD_BACKTRACE_TABLE)["package"]
        records = []
        for package in packages:
            records.append(f'''[[package]]
name = "{package['name']}"
version = "{package['version']}"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "{package['checksum']}"
''')
        self.std_lock.parent.mkdir(parents=True, exist_ok=True)
        self.std_lock.write_text("version = 4\n\n" + "\n".join(records), encoding="utf-8")

    def lock_std_crate(self, name, version):
        with self.std_lock.open("a", encoding="utf-8") as lock:
            lock.write(f'\n[[package]]\nname = "{name}"\nversion = "{version}"\n')

    def library(self, name, license_id="MIT", text: str | None = MIT, filename="LICENSE", repository=PROJECT,
                authors='["Example Maintainer"]'):
        path = self.root / name
        (path / "src").mkdir(parents=True)
        (path / "src/lib.rs").touch()
        (path / "Cargo.toml").write_text(f'''
[package]
name = "{name}"
version = "1.2.3"
edition = "2021"
license = "{license_id}"
repository = "{repository}"
authors = {authors}
''', encoding="utf-8")
        if text is not None:
            (path / filename).write_bytes(text.encode("utf-8"))
        return path

    def workspace(self, lines, extra=""):
        (self.work / "src").mkdir()
        (self.work / "src/main.rs").write_text("fn main() {}\n", encoding="utf-8")
        self.manifest = self.work / "Cargo.toml"
        self.manifest.write_text('''
[workspace]
resolver = "2"
[package]
name = "example-app"
version = "0.1.0"
edition = "2021"
license = "MIT"
[dependencies]
''' + "\n".join(lines) + "\n" + extra, encoding="utf-8")
        notices.command(["cargo", "generate-lockfile", "--offline", "--manifest-path", self.manifest])

    def arguments(self, mode, target=LINUX, *extra):
        return [mode, "--manifest-paths", str(self.manifest), "--target", target,
                "--program-name", "Example App", *extra]

    def generate(self, target=LINUX, *extra):
        options = notices.parse_args(self.arguments("generate", target, *extra))
        return notices.generate_notices(options, about=ABOUT).decode("utf-8")

    def zip(self, contents):
        path = self.work / "release.zip"
        with zipfile.ZipFile(path, "w") as archive:
            for name, text in contents.items():
                archive.writestr(name, text)
        return path

    def check(self, archive, error=None, *options):
        with (patch.object(notices, "install_cargo_about", return_value=ABOUT),
              contextlib.redirect_stderr(io.StringIO()) as stderr,
              contextlib.redirect_stdout(io.StringIO())):
            status = notices.main(self.arguments("check", LINUX, "--archive", str(archive), *options))
        if error is None:
            self.assertEqual(status, 0, stderr.getvalue())
        else:
            self.assertEqual(status, 1, stderr.getvalue())
            self.assertIn(error, stderr.getvalue())

    def test_a_download_contains_the_programs_own_license(self):
        self.workspace([])
        report = self.generate()
        self.assertIn("## Example App itself\n\nExample App is available under this license:\n\n```\n"
                      + PROGRAM_LICENSE, report)
        self.assertLess(report.index("## Example App itself"), report.index("## Rust libraries"))

        (self.work / "LICENSE-APACHE").write_text("Second license text\n", encoding="utf-8")
        report = self.generate(LINUX, "--own-license", "LICENSE\nLICENSE-APACHE\n")
        self.assertIn("under any one of these licenses, as you choose:", report)
        self.assertLess(report.index(PROGRAM_LICENSE), report.index("Second license text"))

        (self.work / "LICENSE").unlink()
        with self.assertRaisesRegex(notices.NoticesError, "the repository has no LICENSE.*own-license to none"):
            self.generate()
        self.assertNotIn("itself", self.generate(LINUX, "--own-license", "none").split("## Rust libraries")[0])

    def test_a_program_without_rust_contains_its_own_license(self):
        self.components.write_text(json.dumps([{
            "name": "Example Font", "version": "1.2.3", "license": "MIT",
            "source": "https://example.org/font", "text_file": "font.txt"}]), encoding="utf-8")
        (self.licenses / "font.txt").write_text(MIT, encoding="utf-8")
        options = notices.parse_args(["generate", "--target", LINUX, "--program-name", "Example App"])
        report = notices.generate_notices(options).decode("utf-8")
        self.assertIn(PROGRAM_LICENSE, report)
        self.assertLess(report.index("## Example App itself"), report.index("## Other components"))

    def test_forbidden_license_names_crate_and_license(self):
        self.library("forbidden-library", "GPL-3.0-only", None)
        self.workspace(['forbidden-library = { path = "../forbidden-library" }'])
        with self.assertRaises(notices.NoticesError) as failed:
            self.generate()
        self.assertIn("forbidden-library", str(failed.exception))
        self.assertIn("GPL-3.0-only", str(failed.exception))

    def test_gpl_or_mit_uses_mit(self):
        crate = self.library("dual-library", "GPL-3.0-only OR MIT")
        (crate / "LICENSE-GPL").write_text("Alternate GPL terms belong only to the GPL choice.", encoding="utf-8")
        self.workspace(['dual-library = { path = "../dual-library" }'])
        output = self.generate()
        self.assertIn("### MIT\n", output)
        self.assertIn("[dual-library]", output)
        self.assertNotIn("GPL", output)

    def test_std_notices_keep_in_tree_copyrights_choose_mit_and_dedupe_text(self):
        self.workspace([])
        output = self.generate()
        self.assertIn("## Rust standard library (Rust 1.88.0)", output)
        self.assertIn("- library/std — MIT\n  Copyright: 1984 Café Authors", output)
        self.assertIn("- library/std/fuchsia.rs — MIT\n  Copyright: 1995 Example Fuchsia Authors", output)
        self.assertIn("- library/std (in-tree files not named by the toolchain) — MIT\n"
                      "  Copyright: 1996 Authors of an unnamed group", output)
        self.assertIn("[dual-example](https://crates.io/crates/dual-example/1.2.3) 1.2.3 — MIT\n"
                      "  Authors: Example Maintainer", output)
        self.assertIn("[repeated-example](https://crates.io/crates/repeated-example/0.1.0) 0.1.0 — MIT", output)
        self.assertNotIn("rejected GPL alternative", output)
        self.assertEqual(output.count(STD_TEXT), 1)

    def test_std_backtrace_dependencies_are_listed_from_checked_packages(self):
        self.workspace([])
        output = self.generate()
        expected = {
            "addr2line": "0.27.1",
            "adler2": "2.0.1",
            "memchr": "2.8.3",
            "miniz_oxide": "0.9.1",
            "object": "0.39.1",
        }
        for name, version in expected.items():
            with self.subTest(crate=name):
                label = name.replace("_", "\\_")
                self.assertIn(f"[{label}](https://crates.io/crates/{name}/{version}) {version} — MIT", output)
        self.assertIn("Copyright (c) 2016-2018 The gimli Developers", output)
        self.assertIn("Copyright (c) 2015 Andrew Gallant", output)
        self.assertIn("Copyright 2013-2014 RAD Game Tools and Valve Software", output)
        self.assertIn("Authors: Jonas Schievink", output)

    def test_std_backtrace_dependencies_are_not_duplicated_when_the_toolchain_lists_them(self):
        self.workspace([])
        expected = {"addr2line": "0.27.1", "adler2": "2.0.1", "memchr": "2.8.3",
                    "miniz_oxide": "0.9.1", "object": "0.39.1"}
        extra = "".join(f'''<h3>📦 {name}-{version}</h3>
<p><b>URL:</b> https://crates.io/crates/{name}/{version}</p>
<p><b>License:</b> MIT</p>
<details><summary>LICENSE-MIT</summary><pre>{STD_TEXT}</pre></details>
''' for name, version in expected.items())
        self.std_doc.write_text(STD_HTML.replace("</body>", extra + "</body>"), encoding="utf-8")
        output = self.generate()
        for name in expected:
            with self.subTest(crate=name):
                label = name.replace("_", "\\_")
                self.assertEqual(output.count(f"[{label}](https://crates.io/crates/{name}/"), 1)

    def test_std_backtrace_adds_the_locked_memchr_beside_another_listed_version(self):
        self.workspace([])
        extra = '''<h3>📦 memchr-2.8.0</h3>
<p><b>URL:</b> https://crates.io/crates/memchr/2.8.0</p>
<p><b>License:</b> MIT</p>
<details><summary>LICENSE-MIT</summary><pre>Terms for the other version.</pre></details>
'''
        self.std_doc.write_text(STD_HTML.replace("</body>", extra + "</body>"), encoding="utf-8")
        output = self.generate()
        self.assertIn("[memchr](https://crates.io/crates/memchr/2.8.0) 2.8.0", output)
        self.assertIn("[memchr](https://crates.io/crates/memchr/2.8.3) 2.8.3", output)

    def test_std_backtrace_dependencies_are_not_added_for_msvc(self):
        self.workspace([])
        output = self.generate(WINDOWS)
        expected = {"addr2line": "0.27.1", "adler2": "2.0.1", "memchr": "2.8.3",
                    "miniz_oxide": "0.9.1", "object": "0.39.1"}
        for name, version in expected.items():
            with self.subTest(crate=name):
                self.assertNotIn(f"https://crates.io/crates/{name}/{version}", output)

    def test_std_backtrace_is_identical_for_a_known_release_without_rust_src(self):
        self.rust_version = "1.100.0"
        policy = notices.load_toml(notices.ACTION_DIR / "about.toml")["accepted"]
        with_lock = notices.load_standard_library(policy, LINUX)
        self.std_lock.unlink()
        self.assertEqual(notices.load_standard_library(policy, LINUX), with_lock)

    def test_std_backtrace_refuses_an_unknown_locked_version(self):
        self.std_lock.write_text(self.std_lock.read_text(encoding="utf-8").replace(
            'version = "0.27.1"', 'version = "9.9.9"'), encoding="utf-8")
        policy = notices.load_toml(notices.ACTION_DIR / "about.toml")["accepted"]
        with self.assertRaisesRegex(notices.NoticesError, r"addr2line 9\.9\.9: no checked license text"):
            notices.load_standard_library(policy, LINUX)

    def test_std_backtrace_requires_the_lock_for_an_unlisted_toolchain(self):
        self.std_lock.unlink()
        self.rust_version = "1.101.0"
        policy = notices.load_toml(notices.ACTION_DIR / "about.toml")["accepted"]
        with self.assertRaisesRegex(notices.NoticesError, r"addr2line.*Rust 1\.101\.0.*install rust-src"):
            notices.load_standard_library(policy, LINUX)

    def test_std_backtrace_rejects_a_changed_package_checksum(self):
        checksum = 'e567177890eb1617b1f774005b66b26b2377afd138a2ca37aae7d8f0c81429d4'
        self.std_lock.write_text(self.std_lock.read_text(encoding="utf-8").replace(checksum, "0" * 64),
                                 encoding="utf-8")
        policy = notices.load_toml(notices.ACTION_DIR / "about.toml")["accepted"]
        with self.assertRaisesRegex(notices.NoticesError, r"addr2line 0\.27\.1: the package checksum"):
            notices.load_standard_library(policy, LINUX)

    def test_std_backtrace_rejects_a_changed_license_text(self):
        table = self.root / "std-backtrace.toml"
        pinned = "e99d88d232bf57d70f0fb87f6b496d44b6653f99f8a63d250a54c61ea4bcde40"
        text = notices.STD_BACKTRACE_TABLE.read_text(encoding="utf-8")
        self.assertEqual(text.count(pinned), 1)
        table.write_text(text.replace(pinned, "0" * 64), encoding="utf-8")
        policy = notices.load_toml(notices.ACTION_DIR / "about.toml")["accepted"]
        with patch.object(notices, "STD_BACKTRACE_TABLE", table):
            with self.assertRaisesRegex(notices.NoticesError, r"addr2line 0\.27\.1: SHA-256 mismatch"):
                notices.load_standard_library(policy, LINUX)

    def test_std_notices_fail_by_crate_and_license(self):
        self.workspace([])
        self.std_doc.write_text(STD_HTML.replace("GPL-3.0-only OR MIT", "GPL-3.0-only"), encoding="utf-8")
        self.lock_std_crate("dual-example", "1.2.3")
        with self.assertRaisesRegex(notices.NoticesError, "dual-example 1.2.3: license GPL-3.0-only is not accepted"):
            self.generate()

    def test_std_crates_of_its_own_tests_are_left_out_only_when_the_lock_file_lacks_them(self):
        entry = """<h3>📦 gmp-example-1.7.1</h3>
<p><b>URL:</b> https://crates.io/crates/gmp-example/1.7.1</p>
<p><b>License:</b> LGPL-3.0+</p>
</body>"""
        self.std_doc.write_text(STD_HTML.replace("</body>", entry), encoding="utf-8")
        self.workspace([])
        output = self.generate()
        self.assertNotIn("gmp-example", output)
        self.assertIn("## Rust standard library (Rust 1.88.0)", output)

        refusal = r"gmp-example 1\.7\.1: license LGPL-3\.0\+ is not accepted"
        self.lock_std_crate("gmp-example", "1.7.1")
        with self.assertRaisesRegex(notices.NoticesError, refusal):
            self.generate()
        # Without rust-src nobody can tell, so the crate still stops the release.
        self.rust_version = "1.100.0"
        self.std_lock.unlink()
        with self.assertRaisesRegex(notices.NoticesError, refusal):
            self.generate()

    def test_std_notices_explain_missing_and_unreadable_inputs(self):
        self.workspace([])
        self.std_doc.unlink()
        with self.assertRaisesRegex(notices.NoticesError, "active Rust 1.88.0 toolchain lacks .*COPYRIGHT-library.html"):
            self.generate()
        self.std_doc.write_text("<html><p>Unknown structure</p></html>", encoding="utf-8")
        with self.assertRaisesRegex(notices.NoticesError, "cannot read Rust standard-library copyright file .*expected both"):
            self.generate()
        self.std_doc.write_text(STD_HTML, encoding="utf-8")
        (self.std_licenses / "MIT.txt").unlink()
        with self.assertRaisesRegex(notices.NoticesError, "library/std .*missing text for MIT; active toolchain lacks"):
            self.generate()

    def test_std_mpl_uses_verified_offline_text_and_lists_exact_source(self):
        self.workspace([])
        extra = '''<h3>📦 mpl-example-1.2.3</h3>
<p><b>URL:</b> https://crates.io/crates/mpl-example/1.2.3</p>
<p><b>Authors:</b> Example MPL Authors</p>
<p><b>License:</b> MPL-2.0</p>
'''
        self.std_doc.write_text(STD_HTML.replace("</body>", extra + "</body>"), encoding="utf-8")
        self.lock_std_crate("mpl-example", "1.2.3")
        output = self.generate()
        self.assertIn("[mpl-example](https://crates.io/crates/mpl-example/1.2.3) 1.2.3 — MPL-2.0\n"
                      "  Authors: Example MPL Authors\n"
                      "  The toolchain did not supply a package license file. The standard text is shown.", output)
        self.assertIn("Mozilla Public License Version 2.0", output)
        self.assertIn("- [mpl-example 1.2.3](https://docs.rs/crate/mpl-example/1.2.3/source/)", output)
        with patch.object(notices, "MPL_SHA256", "0" * 64):
            with self.assertRaisesRegex(notices.NoticesError, "SHA-256 mismatch for bundled MPL-2.0.txt"):
                self.generate()

    def test_caller_cannot_widen_policy_or_replace_a_license(self):
        self.library("forbidden-library", "GPL-3.0-only")
        self.workspace(['forbidden-library = { path = "../forbidden-library" }'])
        clarify = self.licenses / "about-clarify.toml"
        cases = (
            ('accepted = ["GPL-3.0-only"]\n', "only [crate.clarify] entries are allowed"),
            ('[forbidden-library]\naccepted = ["GPL-3.0-only"]\n', "only [crate.clarify] entries are allowed"),
            ('[forbidden-library.clarify]\nlicense = "MIT"\n'
             '[[forbidden-library.clarify.files]]\npath = "LICENSE"\n'
             f'checksum = "{hashlib.sha256(MIT.encode()).hexdigest()}"\n', "GPL-3.0-only"),
        )
        for content, diagnostic in cases:
            with self.subTest(content=content):
                clarify.write_text(content, encoding="utf-8")
                with self.assertRaises(notices.NoticesError) as failed:
                    self.generate()
                self.assertIn(diagnostic, str(failed.exception))

    def test_components_manifest_required(self):
        self.workspace([])
        self.components.unlink()
        with self.assertRaisesRegex(notices.NoticesError, "missing .*components.json.*add a JSON array"):
            self.generate()

    def test_components_text_must_exist_and_not_be_empty(self):
        self.workspace([])
        self.components.write_text('''[{"name":"Example font","version":"1","license":"MIT",
            "source":"https://example.com/font","text_file":"font.txt"}]''', encoding="utf-8")
        with self.assertRaisesRegex(notices.NoticesError, "missing text file: .*font.txt"):
            self.generate()
        (self.licenses / "font.txt").write_text(" \n", encoding="utf-8")
        with self.assertRaisesRegex(notices.NoticesError, "empty text file: .*font.txt"):
            self.generate()

    def test_unaccepted_component_license_names_component(self):
        self.workspace([])
        self.components.write_text('''[{"name":"Example font","version":"1","license":"AGPL-3.0-only",
            "source":"https://example.com/font","text_file":"font.txt"}]''', encoding="utf-8")
        with self.assertRaisesRegex(notices.NoticesError, "Example font 1: license AGPL-3.0-only is not accepted"):
            self.generate()

    def test_components_carry_their_text_and_mpl_source(self):
        self.workspace([])
        self.components.write_text('''[{"name":"Example font","version":"1","license":"MPL-2.0",
            "source":"https://example.com/font/1/source","text_file":"font.txt"}]''', encoding="utf-8")
        text = "Font license. Copyright © Example Author.\n"
        (self.licenses / "font.txt").write_bytes(text.encode("utf-8"))
        output = self.generate()
        self.assertIn("## Source code of parts under the Mozilla Public License\n\n"
                      "- [Example font 1](https://example.com/font/1/source)", output)
        self.assertIn("## Other components\n\n- [Example font](https://example.com/font/1/source) 1 — MPL-2.0",
                      output)
        self.assertIn(text, output)

    def test_deterministic_text_deduplication_preserves_distinct_copyrights(self):
        self.library("first-library")
        self.library("second-library")
        different = MIT.replace("Copyright (c)", "Copyright (c) Example Maintainer,")
        self.assertNotEqual(MIT, different)
        self.library("third-library", text=different)
        self.workspace([f'{name} = {{ path = "../{name}" }}' for name in (
            "third-library", "first-library", "second-library"
        )])
        output = self.generate()
        self.assertEqual(self.generate(), output)
        self.assertEqual(output.count(MIT), 1)
        self.assertEqual(output.count(different), 1)
        for name in ("first-library", "second-library", "third-library"):
            self.assertEqual(output.count(f"[{name}]"), 1)
        self.assertNotIn("example-app", output)

    def two_libraries(self):
        self.library("first-library")
        self.library("second-library")
        self.workspace(['first-library = { path = "../first-library" }',
                        'second-library = { path = "../second-library" }'])
        return self.generate()

    def test_check_rejects_notices_with_one_library_removed(self):
        output = self.two_libraries()
        without_second = "".join(line for line in output.splitlines(keepends=True)
                                if "[second-library]" not in line)
        self.assertNotEqual(output, without_second)
        self.check(self.zip({notices.NOTICE_NAME: without_second}), "does not match freshly generated notices")

    def test_check_can_compare_with_the_file_that_this_run_generated(self):
        output = self.two_libraries()
        made = self.work / "made.md"
        made.write_bytes(output.encode("utf-8"))
        digest = hashlib.sha256(made.read_bytes()).hexdigest()
        finished = ("--notices", str(made), "--notices-sha256", digest)
        archive = self.zip({notices.NOTICE_NAME: output})
        with patch.object(notices, "generate_notices", side_effect=AssertionError("generated again")):
            self.check(archive, None, *finished)
            # What the ZIP must look like stays the same.
            self.check(self.zip({notices.NOTICE_NAME: output + "x"}), "does not match the notices that this run", *finished)
            self.check(self.zip({"docs/" + notices.NOTICE_NAME: output}), "must be at the ZIP root", *finished)
            zig = b"\x7fELF /rustc/0/library/std libunwind: %s - %s\0 libc.so.6\0"
            self.check(self.zip({notices.NOTICE_NAME: output, "bin/example": zig}), "contains LLVM's libunwind", *finished)
            # A file without the checksum from its own run can be an old one.
            archive = self.zip({notices.NOTICE_NAME: output})
            self.check(archive, "notices needs notices-sha256", "--notices", str(made))
            self.check(archive, "notices needs notices-sha256", "--notices", str(made), "--notices-sha256", "abc")
            self.check(archive, "notices-sha256 needs notices", "--notices-sha256", digest)
            made.write_bytes(output.encode("utf-8") + b"x")
            self.check(archive, "isn't the file that notices-sha256 names", *finished)
            made.write_bytes(output.replace("Example App", "Other App").encode("utf-8"))
            other = hashlib.sha256(made.read_bytes()).hexdigest()
            self.check(archive, "isn't the notices file of Example App", "--notices", str(made), "--notices-sha256", other)

    def test_the_action_hands_on_the_checksum_of_what_it_generated(self):
        self.workspace([])
        outputs = self.root / "outputs"
        environment = {"NOTICES_MODE": "generate", "NOTICES_MANIFEST_PATHS": str(self.manifest), "NOTICES_TARGET": LINUX,
                       "NOTICES_PROGRAM_NAME": "Example App", "NOTICES_OUTPUT": "made.md", "GITHUB_OUTPUT": str(outputs),
                       "NOTICES_COMPONENTS": "components.json", "NOTICES_OWN_LICENSE": "LICENSE"}
        with (patch.dict(os.environ, environment), patch.object(notices, "install_cargo_about", return_value=ABOUT),
              contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO())):
            self.assertEqual(notices.main(["action"]), 0)
        digest = hashlib.sha256((self.work / "made.md").read_bytes()).hexdigest()
        self.assertEqual(outputs.read_text(encoding="utf-8"), f"sha256={digest}\n")

    def test_check_rejects_wrong_folder_and_absent_notices(self):
        output = self.two_libraries()
        self.check(self.zip({"docs/" + notices.NOTICE_NAME: output}), "must be at the ZIP root")
        self.check(self.zip({"example.exe": "binary"}), "found 0")

    def test_check_accepts_root_or_mac_app_resources(self):
        output = self.two_libraries()
        self.check(self.zip({notices.NOTICE_NAME: output}))
        self.check(self.zip({"Example.app/Contents/Resources/" + notices.NOTICE_NAME: output}))

    def test_mpl_section_links_to_exact_source(self):
        path = self.library("mpl-library", "MPL-2.0", None)
        notices.command(["git", "-C", path, "init", "-q"])
        notices.command(["git", "-C", path, "remote", "add", "origin", PROJECT])
        notices.command(["git", "-C", path, "add", "."])
        notices.command(["git", "-C", path, "-c", "user.name=Example", "-c", "user.email=test@example.com",
                         "-c", "commit.gpgsign=false", "commit", "-qm", "Published library"])
        revision = notices.command(["git", "-C", path, "rev-parse", "HEAD"]).stdout.strip()
        self.workspace(['mpl-library = { path = "../mpl-library" }'])
        output = self.generate()
        self.assertIn("## Source code of parts under the Mozilla Public License\n\n"
                      f"- [mpl-library 1.2.3]({PROJECT}/tree/{revision})", output)

    def test_target_features_and_dependency_kind_filtering(self):
        for name in ("windows-library", "optional-library", "default-library", "build-library", "dev-library"):
            self.library(name)
        self.workspace(['optional-library = { path = "../optional-library", optional = true }',
                        'default-library = { path = "../default-library", optional = true }'], '''
[target.'cfg(windows)'.dependencies]
windows-library = { path = "../windows-library" }
[build-dependencies]
build-library = { path = "../build-library" }
[dev-dependencies]
dev-library = { path = "../dev-library" }
[features]
default = ["dep:default-library"]
extra = ["dep:optional-library"]
''')
        linux = self.generate()
        self.assertIn("[default-library]", linux)
        self.assertNotIn("[windows-library]", linux)
        self.assertNotIn("[optional-library]", linux)
        windows = self.generate(WINDOWS, "--no-default-features", "--features", "extra")
        self.assertIn("[windows-library]", windows)
        self.assertIn("[optional-library]", windows)
        self.assertNotIn("[default-library]", windows)
        for output in (linux, windows):
            self.assertNotIn("[build-library]", output)
            self.assertNotIn("[dev-library]", output)

    def test_owned_prefix_needs_cortexkit_repository(self):
        self.own_crate("cortexkit-owned")
        self.library("cortexkit-external", repository="https://github.com/example/cortexkit")
        self.workspace(['cortexkit-owned = { path = "../cortexkit-owned" }',
                        'cortexkit-external = { path = "../cortexkit-external" }'])
        output = self.generate()
        self.assertIn("[cortexkit-external]", output)
        self.assertNotIn("[cortexkit-owned]", output)

    def test_multiline_manifest_list_combines_both_builds(self):
        self.library("first-library")
        self.library("second-library")
        self.workspace(['first-library = { path = "../first-library" }'])
        other = self.library("other-program") / "Cargo.toml"
        with other.open("a", encoding="utf-8") as file:
            file.write('\n[dependencies]\nsecond-library = { path = "../second-library" }\n')
        notices.command(["cargo", "generate-lockfile", "--offline", "--manifest-path", other])
        options = notices.parse_args([
            "generate", "--manifest-paths", f"{self.manifest}\n{other}\n", "--target", LINUX,
            "--program-name", "Example App",
        ])
        output = notices.generate_notices(options, about=ABOUT).decode("utf-8")
        self.assertIn("[first-library]", output)
        self.assertIn("[second-library]", output)
        self.assertNotIn("[other-program]", output)

    def test_package_features_follow_each_shipped_manifest(self):
        self.library("feature-library")
        self.library("plain-feature-library")
        self.workspace(['feature-library = { path = "../feature-library", optional = true }'], '''
[features]
extra = ["dep:feature-library"]
shared = []
''')
        other_root = self.work / "other-program"
        self.library("other-program").rename(other_root)
        other = other_root / "Cargo.toml"
        with other.open("a", encoding="utf-8") as file:
            file.write('''
[dependencies]
plain-feature-library = { path = "../../plain-feature-library", optional = true }
[features]
shared = ["dep:plain-feature-library"]
''')
        self.manifest.write_text(self.manifest.read_text(encoding="utf-8").replace(
            "[workspace]\n", '[workspace]\nmembers = ["other-program"]\n'), encoding="utf-8")
        notices.command(["cargo", "generate-lockfile", "--offline", "--manifest-path", self.manifest])
        manifests = ("--manifest-paths", str(other))
        self.assertNotIn("[feature-library]", self.generate(WINDOWS, *manifests))
        output = self.generate(WINDOWS, *manifests, "--features", "example-app/extra, shared")
        self.assertIn("[feature-library]", output)
        self.assertIn("[plain-feature-library]", output)
        self.refuses("example-app/typo", WINDOWS, *manifests, "--features", "example-app/typo")
        self.refuses("absent-program/extra", WINDOWS, *manifests, "--features", "absent-program/extra")

    def test_no_license_file_shows_authors_and_explains_standard_text(self):
        self.library("no-license-file", text=None)
        self.workspace(['no-license-file = { path = "../no-license-file" }'])
        with contextlib.redirect_stderr(io.StringIO()) as stderr:
            output = self.generate()
        self.assertIn("This package has no license file. The standard text is shown.", output)
        self.assertIn("Copyright holders: Example Maintainer.", output)
        self.assertIn("Permission is hereby granted", output)
        self.assertIn("no-license-file 1.2.3: no package license file", stderr.getvalue())

    def test_no_license_file_or_authors_links_to_the_repository(self):
        self.library("no-license-or-authors", text=None, authors="[]")
        self.workspace(['no-license-or-authors = { path = "../no-license-or-authors" }'])
        output = self.generate()
        self.assertIn("This package has no license file. The standard text is shown.", output)
        self.assertIn(f"Copyright holders: the authors of no-license-or-authors, [repository]({PROJECT}).", output)

    def test_unmatched_license_prints_every_package_file_once_under_declared_expression(self):
        text = "A nonstandard MIT filing. Copyright © Example Author.\n"
        latin = "Copyright © René, 2025. Other conditions apply.\n"
        crate = self.library("unmatched-library", "MIT OR Apache-2.0", text=text)
        (crate / "LICENSE-extra").write_bytes(latin.encode("latin-1"))
        (crate / "COPYING").write_bytes(text.encode("utf-8"))
        self.workspace(['unmatched-library = { path = "../unmatched-library" }'])
        with contextlib.redirect_stderr(io.StringIO()) as stderr:
            output = self.generate()
        self.assertIn("### MIT OR Apache-2.0\n\n- [unmatched-library]", output)
        self.assertEqual(output.count(text), 1)
        self.assertEqual(output.count(latin), 1)
        self.assertNotIn("The standard text is shown", output)
        self.assertEqual(stderr.getvalue().count("unmatched-library 1.2.3: using all package license files: "
                                                  "COPYING, LICENSE, LICENSE-extra"), 1)

    def test_clarification_uses_the_checked_file_and_retains_copyright(self):
        text = "Copyright © Example Author.\nNonstandard MIT filing.\n"
        self.library("clarified-library", text=text)
        self.workspace(['clarified-library = { path = "../clarified-library" }'])
        clarify = self.licenses / "about-clarify.toml"
        configuration = '''[clarified-library.clarify]
license = "MIT"
[[clarified-library.clarify.files]]
path = "LICENSE"
start = "Nonstandard"
checksum = "{checksum}"
'''
        clarify.write_text(configuration.format(checksum="0" * 64), encoding="utf-8")
        with self.assertRaisesRegex(notices.NoticesError, "clarified-library .* checksum mismatch for LICENSE"):
            self.generate()
        digest = hashlib.sha256(b"Nonstandard MIT filing.\n").hexdigest()
        clarify.write_text(configuration.format(checksum=digest), encoding="utf-8")
        output = self.generate()
        self.assertIn(text, output)
        self.assertNotIn("The standard text is shown", output)
        self.assertIn("### MIT\n", output)

    def test_llvm_only_without_exception_text_fails(self):
        self.library("llvm-only", notices.LLVM, APACHE)
        self.workspace(['llvm-only = { path = "../llvm-only" }'])
        with self.assertRaisesRegex(notices.NoticesError, "llvm-only .* requires the complete LLVM exception"):
            self.generate()

    def test_llvm_only_carries_combined_package_text(self):
        combined = APACHE + "\n" + notices.LLVM_EXCEPTION
        self.library("llvm-combined", notices.LLVM, combined)
        self.workspace(['llvm-combined = { path = "../llvm-combined" }'])
        output = self.generate()
        self.assertIn("### Apache-2.0 WITH LLVM-exception\n", output)
        self.assertIn(combined, output)

    def test_llvm_exception_without_apache_text_fails(self):
        self.library("llvm-no-apache", notices.LLVM, notices.LLVM_EXCEPTION)
        self.workspace(['llvm-no-apache = { path = "../llvm-no-apache" }'])
        with self.assertRaisesRegex(notices.NoticesError, "llvm-no-apache .* requires Apache-2.0 text"):
            self.generate()

    def test_llvm_exception_may_be_in_a_separate_package_file(self):
        path = self.library("llvm-split", notices.LLVM, APACHE)
        (path / "LLVM-exception.txt").write_bytes(notices.LLVM_EXCEPTION.encode("utf-8"))
        self.workspace(['llvm-split = { path = "../llvm-split" }'])
        output = self.generate()
        self.assertIn("### Apache-2.0 WITH LLVM-exception\n", output)
        self.assertIn(APACHE, output)
        self.assertIn(notices.LLVM_EXCEPTION, output)

    def test_llvm_expression_prefers_non_exception_alternative_and_carries_notice(self):
        path = self.library("llvm-choice", f"{notices.LLVM} OR Apache-2.0", APACHE)
        text = "Copyright © Example Author\nThis software includes Example.\n"
        (path / "NOTICE.md").write_bytes(text.encode("utf-8"))
        self.workspace(['llvm-choice = { path = "../llvm-choice" }'])
        output = self.generate()
        self.assertIn("### Apache-2.0\n", output)
        self.assertNotIn("WITH LLVM-exception", output)
        self.assertIn(text, output)

    def test_generator_reuses_only_verified_job_archive(self):
        triple = "x86_64-unknown-linux-musl"
        name = f"cargo-about-{notices.ABOUT_VERSION}-{triple}"
        binary = b"test executable"
        buffer = io.BytesIO()
        with tarfile.open(fileobj=buffer, mode="w:gz") as archive:
            entry = tarfile.TarInfo(f"{name}/cargo-about")
            entry.size = len(binary)
            archive.addfile(entry, io.BytesIO(binary))
        data = buffer.getvalue()
        pins = {("Linux", "x64"): (triple, hashlib.sha256(data).hexdigest())}
        env = {"GITHUB_ACTIONS": "true", "RUNNER_TEMP": str(self.root),
               "GITHUB_RUN_ID": "100", "GITHUB_RUN_ATTEMPT": "1", "GITHUB_JOB": "release"}
        with (patch.dict(os.environ, env), patch.object(notices, "ARCHIVES", pins),
              patch.object(notices.platform, "system", return_value="Linux"),
              patch.object(notices.platform, "machine", return_value="x86_64"),
              patch.object(notices.urllib.request, "urlopen", return_value=io.BytesIO(data)) as download):
            cache = notices.job_archive_cache()
            assert cache is not None
            for mode in ("generate", "check"):
                out = self.root / mode
                out.mkdir()
                self.assertEqual(notices.install_cargo_about(out, archive_cache=cache).read_bytes(), binary)
            download.assert_called_once()
            (cache / (name + ".tar.gz")).write_bytes(b"not the pinned archive")
            with self.assertRaisesRegex(notices.NoticesError, "SHA-256 mismatch"):
                notices.install_cargo_about(self.root, archive_cache=cache)
            with patch.dict(os.environ, {"GITHUB_RUN_ATTEMPT": "2"}):
                self.assertNotEqual(notices.job_archive_cache(), cache)

    def test_a_download_is_tried_again_after_a_passing_fault(self):
        def status(code):
            return urllib.error.HTTPError("https://example.com/text", code, "a reason", None, None)
        for faults, pauses, ends_well in (
                ([status(503), ConnectionResetError("reset"), TimeoutError("slow")], [2, 5, 15], True),
                ([status(429)], [2], True),
                ([status(503)] * 4, [2, 5, 15], False),
                ([status(404)], [], False)):
            answers = [*faults, *([io.BytesIO(b"text")] if ends_well else [])]
            with (self.subTest(faults=faults), contextlib.redirect_stderr(io.StringIO()) as said,
                  patch.object(notices.time, "sleep") as sleep,
                  patch.object(notices.urllib.request, "urlopen", side_effect=answers)):
                if ends_well:
                    self.assertEqual(notices.download("https://example.com/text"), b"text")
                else:
                    with self.assertRaisesRegex(notices.NoticesError, "https://example.com/text: .*a reason"):
                        notices.download("https://example.com/text")
                self.assertEqual([call.args[0] for call in sleep.call_args_list], pauses)
                self.assertEqual(said.getvalue().count("trying again"), len(pauses))

    def component(self, name, version="1", license_id="MIT", text_file="part.txt", **extra):
        return {"name": name, "version": version, "license": license_id,
                "source": "https://example.com/" + quote(name), "text_file": text_file, **extra}

    def own_crate(self, name, components=None, text="Terms of the part. Copyright 2020 Example Author.\n", features="",
                  license_text=OWN_LICENSE):
        crate = self.library(name, text=license_text, repository="https://github.com/cortexkit/example",
                             authors='["Ufuk Altinok"]')
        if features:
            with (crate / "Cargo.toml").open("a", encoding="utf-8") as file:
                file.write(f"\n[features]\n{features}\n")
        if components is not None:
            self.write_components(crate / "licenses", components, text)
        return crate

    def write_components(self, directory, components, text=None):
        directory.mkdir(exist_ok=True)
        (directory / "components.json").write_text(json.dumps(components), encoding="utf-8")
        if text is not None:
            (directory / "part.txt").write_bytes(text.encode("utf-8"))

    def depend_on(self, *names, extra=""):
        self.workspace([f'{name} = {{ path = "../{name}" }}' for name in names], extra)

    def refuses(self, pattern, *arguments):
        with self.assertRaisesRegex(notices.NoticesError, pattern):
            self.generate(*arguments)

    def generate_with_log(self, *arguments):
        with contextlib.redirect_stderr(io.StringIO()) as stderr:
            output = self.generate(*arguments)
        return output, stderr.getvalue()

    def test_components_of_our_crates_are_added_with_the_crate_that_brings_them(self):
        self.own_crate("cortexkit-owned", [self.component("Copied code")])
        self.own_crate("cortexkit-plain")
        self.depend_on("cortexkit-owned", "cortexkit-plain")
        output = self.generate()
        self.assertIn("[Copied code](https://example.com/Copied%20code) 1 — MIT\n  Part of cortexkit-owned 1.2.3.\n", output)
        self.assertIn("Terms of the part. Copyright 2020 Example Author.", output)
        self.assertNotIn("[cortexkit-owned]", output)
        self.assertNotIn("cortexkit-plain", output)

    def test_component_feature_follows_the_resolved_graph(self):
        self.own_crate("cortexkit-owned", [self.component("Always"), self.component("Vocabulary", feature="extra")],
                       features="default = []\nextra = []")
        self.workspace(['cortexkit-owned = { path = "../cortexkit-owned" }'],
                       '[features]\nvocabulary = ["cortexkit-owned/extra"]\n')
        without = self.generate()
        self.assertIn("[Always]", without)
        self.assertNotIn("[Vocabulary]", without)
        self.assertIn("[Vocabulary]", self.generate(LINUX, "--features", "vocabulary"))

    def test_component_feature_must_exist_and_belong_to_a_crate(self):
        self.own_crate("cortexkit-owned", [self.component("Vocabulary", feature="extar")], features="extra = []")
        self.depend_on("cortexkit-owned")
        self.refuses("Vocabulary 1: the crate has no Cargo feature extar")
        self.write_components(self.root / "cortexkit-owned/licenses", [])
        self.write_components(self.licenses, [self.component("Vocabulary", feature="extra")], "Terms.")
        self.refuses("the crate has no Cargo feature extra")
        (self.licenses / "worker.json").write_bytes(self.components.read_bytes())
        self.components.write_text("[]", encoding="utf-8")
        self.refuses("feature is only for the list of a crate", LINUX, "--components", "worker.json")

    def test_equal_components_appear_once_and_different_ones_name_both_crates(self):
        self.own_crate("cortexkit-first", [self.component("Shared")])
        second = self.own_crate("cortexkit-second", [self.component("Shared")])
        self.depend_on("cortexkit-first", "cortexkit-second")
        output = self.generate()
        self.assertEqual(output.count("[Shared]"), 1)
        self.assertIn("Part of cortexkit-first 1.2.3, cortexkit-second 1.2.3.", output)
        both = "Shared 1: cortexkit-first 1.2.3 and cortexkit-second 1.2.3 list different licenses or texts"
        (second / "licenses/part.txt").write_text("Other terms.", encoding="utf-8")
        self.refuses(both)
        self.write_components(second / "licenses", [self.component("Shared", license_id="ISC")],
                              "Terms of the part. Copyright 2020 Example Author.\n")
        self.refuses(both)

    def test_our_crate_with_other_peoples_notices_needs_a_components_list(self):
        crate = self.own_crate("cortexkit-owned")
        self.depend_on("cortexkit-owned")
        for name in ("NOTICE.md", "THIRD-PARTY-NOTICES.md", "THIRD_PARTY.txt", "LICENSE-oh-my-pi", "LICENSES/MIT.txt",
                     "data/LICENSE.kimi", "src/vendor/COPYING"):
            with self.subTest(name=name):
                path = crate / name
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text("Somebody else's terms.", encoding="utf-8")
                named = "LICENSES/" if name.startswith("LICENSES") else name
                self.refuses(rf"cortexkit-owned 1\.2\.3: .*\({named}\).*Add licenses/components\.json")
                self.write_components(crate / "licenses", [])
                self.generate()
                # On a case-insensitive disk, LICENSES/ and licenses/ are one directory.
                for directory in ("licenses", "LICENSES", "data", "src/vendor"):
                    shutil.rmtree(crate / directory, ignore_errors=True)
                path.unlink(missing_ok=True)

    def test_plain_licenses_source_files_and_test_data_need_no_components_list(self):
        crate = self.own_crate("cortexkit-owned")
        self.depend_on("cortexkit-owned")
        for name in ("LICENSE.md", "LICENSE-MIT", "LICENSE-APACHE", "LICENSE-APACHE-2.0", "src/notice.rs", "src/license.rs",
                     "test-vectors/LICENSE", "tests/data/NOTICE", "nested/Cargo.toml", "nested/NOTICE", "docs/LICENSE"):
            path = crate / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(OWN_LICENSE if name.startswith(("LICENSE", "docs")) else "", encoding="utf-8")
        self.generate()

    def test_forks_are_listed_like_other_peoples_crates(self):
        self.library("cortexkit-fork", repository="https://github.com/cortexkit/fork", authors="[]")
        self.library("cortexkit-authored", text=None, repository="https://github.com/cortexkit/fork")
        self.depend_on("cortexkit-fork", "cortexkit-authored")
        output = self.generate()
        self.assertIn("[cortexkit-fork]", output)
        self.assertIn("[cortexkit-authored]", output)
        fork = REPO / "third_party/tryhard/Cargo.toml"
        package = {**notices.load_toml(fork)["package"], "manifest_path": str(fork)}
        self.assertFalse(notices.owned(package, set()))

    def test_pinned_licenses_accept_only_their_exact_text(self):
        self.workspace([])
        kimi = (REPO / "crates/cortexkit-tokens/data/LICENSE.kimi").read_text(encoding="utf-8")
        entry = self.component("Vocabulary", license_id="LicenseRef-Kimi-K2-Modified-MIT")
        self.write_components(self.licenses, [entry], kimi)
        self.assertIn("LicenseRef-Kimi-K2-Modified-MIT\n\n", self.generate())
        self.write_components(self.licenses, [entry], kimi.replace("100 million", "10 million"))
        self.refuses("part.txt is not the text accepted as LicenseRef-Kimi-K2-Modified-MIT")
        self.write_components(self.licenses, [{**entry, "license": "LicenseRef-Other"}], kimi)
        self.refuses("license LicenseRef-Other is not accepted")

    def test_static_gcc_runtime_and_attributed_data_can_be_listed(self):
        self.workspace([])
        gcc = "GPL-3.0-or-later WITH GCC-exception-3.1"
        texts = {gcc: "The exception.", notices.CC_BY: "The public license."}
        digests = {name: hashlib.sha256(text.encode()).hexdigest() for name, text in texts.items()}
        runtime = self.component("libstdc++", license_id=gcc)
        speech = self.component("Speech clips", license_id=notices.CC_BY,
                                attribution="Recorded by the Example authors. Cut to three seconds.")
        with patch.dict(notices.PINNED_LICENSES, digests):
            self.write_components(self.licenses, [runtime], texts[gcc])
            self.assertIn(f"libstdc++](https://example.com/libstdc%2B%2B) 1 — {gcc}", self.generate())
            self.write_components(self.licenses, [speech], texts[notices.CC_BY])
            self.assertIn("Recorded by the Example authors. Cut to three seconds.", self.generate())
            del speech["attribution"]
            self.write_components(self.licenses, [speech], texts[notices.CC_BY])
            self.refuses("Speech clips 1: CC-BY-4.0, and only it, needs attribution")
            self.write_components(self.licenses, [{**runtime, "attribution": "Somebody"}], texts[gcc])
            self.refuses("needs attribution")
        self.write_components(self.licenses, [runtime], texts[gcc])
        self.refuses("is not the text accepted as GPL-3.0-or-later WITH GCC-exception-3.1")
        self.write_components(self.licenses, [self.component("GCC", license_id="GPL-3.0-or-later")], "GPL")
        self.refuses("license GPL-3.0-or-later is not accepted")

    def test_every_accepted_license_has_wording_to_recognise_it(self):
        accepted = {name for name in notices.load_toml(notices.ACTION_DIR / "about.toml")["accepted"] if name != notices.LLVM}
        self.assertEqual(accepted, set(notices.LICENSE_PHRASES))

    def test_declared_license_without_a_file_names_the_declaration(self):
        self.workspace([])
        self.write_components(self.licenses, [self.component("Vocabulary", declared_at="https://example.com/card")], "MIT terms")
        self.assertIn("It declares its license [here](https://example.com/card). The standard text is shown.", self.generate())

    def fake_zig(self, start=None):
        root = self.root / "zig"
        library = root / "lib"
        texts = {"libunwind/LICENSE.TXT": "Unwinder terms", "libcxx/LICENSE.TXT": "C++ library terms",
                 "libcxxabi/LICENSE.TXT": "C++ ABI terms", "libc/musl/COPYRIGHT": "musl terms",
                 buildtools.ARM_START: start or "/* Copyright (C) 1995-2020 Free Software Foundation, Inc. */"}
        for name, text in texts.items():
            path = library / name
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(text + "\n", encoding="utf-8")
        (root / "LICENSE").write_text("Zig terms\n", encoding="utf-8")
        script = root / "zig.py"
        script.write_text("import sys\n"
                          f"print('0.16.0' if sys.argv[1] == 'version' else {f'.lib_dir = {json.dumps(str(library))},'!r})\n",
                          encoding="utf-8")
        self.enterContext(patch.object(buildtools, "zig_command", return_value=[sys.executable, str(script)]))
        digest = hashlib.sha256((library / buildtools.ARM_START).read_bytes()).hexdigest()
        return patch.object(buildtools, "ARM_START_SHA256", digest)

    def test_zig_adds_its_libraries_only_when_asked(self):
        self.fake_zig()
        self.workspace([])
        self.assertNotIn("Zig", self.generate())
        output = self.generate(LINUX, "--linker", "zig")
        for name, terms in (("LLVM libunwind", "Unwinder"), ("LLVM libc++", "C++ library"), ("LLVM libc++abi", "C++ ABI"),
                            ("Zig compiler-rt", "Zig"), ("musl math code in Zig compiler-rt", "musl")):
            self.assertRegex(output, rf"\[{re.escape(name)}\].*0\.16\.0 — ")
            self.assertIn(f"{terms} terms", output)
        self.assertNotIn("start-2.33.S", output)
        self.refuses("linker zig is only checked for", WINDOWS, "--linker", "zig")

    def test_zig_arm_start_file_is_listed_with_the_lgpl_and_the_public_source(self):
        reviewed = self.fake_zig()
        self.workspace([])
        arm = "aarch64-unknown-linux-gnu"
        with reviewed:
            self.refuses("add repository to its Cargo.toml or set the repository input", arm, "--linker", "zig")
            for target in (arm, arm + ".2.28", arm + ".2.33"):
                output = self.generate(target, "--linker", "zig", "--repository", PROJECT)
                self.assertRegex(output, r"\[glibc start-2\.33\.S .*lib/libc/glibc/sysdeps/aarch64/start-2\.33\.S\) "
                                         r"glibc 2\.33, as shipped in Zig 0\.16\.0 — LGPL-2\.1-or-later\n"
                                         r"  Copyright \(C\) 1995-2020 Free Software Foundation, Inc\.")
                self.assertIn(f"build steps of Example App are public at {PROJECT}, so anyone can rebuild it", output)
                self.assertIn("GNU LESSER GENERAL PUBLIC LICENSE", output)
            self.assertNotIn("start-2.33.S", self.generate(arm + ".2.34", "--linker", "zig"))
            self.manifest.write_text(self.manifest.read_text().replace(
                'version = "0.1.0"', 'version = "0.1.0"\nrepository = "https://github.com/example/from-cargo"'))
            self.assertIn("public at https://github.com/example/from-cargo,", self.generate(arm, "--linker", "zig"))
        self.refuses("is not the reviewed version of this file", arm, "--linker", "zig")

    def test_zig_library_directory_is_read_in_both_notations(self):
        for output in ('{"lib_dir": "/opt/zig/lib", "version": "0.15.2"}', '.{ .lib_dir = "/opt/zig/lib", }'):
            with patch.object(buildtools.subprocess, "run", side_effect=[SimpleNamespace(stdout="0.15.2\n"),
                                                                         SimpleNamespace(stdout=output)]):
                self.assertEqual(buildtools.zig_distribution(), ("0.15.2", Path("/opt/zig/lib").resolve()))

    def test_check_names_the_linker_input_for_a_program_with_llvms_unwinder(self):
        self.fake_zig()
        output = self.two_libraries()
        zig = b"\x7fELF /rustc/0/library/std libunwind: %s - %s\0 libc.so.6\0"
        self.check(self.zip({notices.NOTICE_NAME: output, "bin/example": zig}),
                   "bin/example contains LLVM's libunwind, which Zig links in, but the linker input is missing")
        for program in (zig + b"libgcc_s.so.1\0", zig.replace(b"/rustc/", b"/go/"), zig.replace(b"libunwind: ", b"")):
            self.check(self.zip({notices.NOTICE_NAME: output, "bin/example": program}))
        archive = self.zip({notices.NOTICE_NAME: self.generate(LINUX, "--linker", "zig"), "bin/example": zig})
        with (patch.object(notices, "install_cargo_about", return_value=ABOUT),
              contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO())):
            self.assertEqual(notices.main(self.arguments("check", LINUX, "--linker", "zig", "--archive", str(archive))), 0)

    def test_a_finished_program_in_the_zip_can_bring_its_own_notices(self):
        self.fake_zig()
        output = self.two_libraries()
        zig = b"\x7fELF /rustc/0/library/std libunwind: %s - %s\0 libc.so.6\0"
        its_own = b"# Third-party notices for ck\n\n- LLVM libunwind\n"
        content = {notices.NOTICE_NAME: output, "res/ck": zig, "res/ck-NOTICES.md": its_own}
        option = "--programs-with-own-notices"
        self.check(self.zip(content), None, option, "\n res/ck = res/ck-NOTICES.md \n")
        # Only the named program is let through.
        self.check(self.zip({**content, "bin/other": zig}), "bin/other contains LLVM's libunwind",
                   option, "res/ck=res/ck-NOTICES.md")
        for changed, wrong in (
            ({"res/ck-NOTICES.md": b"# Third-party notices for ck\n"}, "res/ck-NOTICES.md doesn't name it"),
            ({"res/ck-NOTICES.md": b"Read me\n"}, "res/ck-NOTICES.md isn't a notices file"),
        ):
            self.check(self.zip({**content, **changed}), wrong, option, "res/ck=res/ck-NOTICES.md")
        for line, wrong in (
            ("res/ck", "as program=notices"), ("res/ck=", "as program=notices"), ("res/ck=res/ck", "as program=notices"),
            ("ck=res/ck-NOTICES.md", "ck isn't in the ZIP"), ("res/ck=NOTICES.md", "NOTICES.md isn't in the ZIP"),
            ("res/ck=res/ck-NOTICES.md\nres/ck=res/ck-NOTICES.md", "is there twice"),
        ):
            self.check(self.zip(content), wrong, option, line)

    def test_microsoft_runtime_is_listed_only_for_static_msvc_programs(self):
        self.workspace([])
        entry = "[Microsoft C and C++ runtime libraries]"
        output = self.generate(WINDOWS)
        self.assertIn(entry + "(https://visualstudio.microsoft.com/license-terms/) — "
                      "Microsoft Software License Terms, not open source", output)
        self.assertIn("These parts belong to Microsoft and are\nnot open source.", output)
        self.assertNotIn(entry, self.generate(WINDOWS, "--msvc-runtime", "dynamic"))
        for target in (LINUX, "x86_64-pc-windows-gnu", "aarch64-apple-darwin"):
            self.assertNotIn(entry, self.generate(target))

    def bundling_crate(self, name, files, features="", license_id="MIT"):
        crate = self.library(name, license_id)
        with (crate / "Cargo.toml").open("a", encoding="utf-8") as file:
            file.write(f"\n[features]\n{features}\n")
        (crate / "build.rs").write_text("fn main() {}\n", encoding="utf-8")
        for path, text in files.items():
            (crate / path).parent.mkdir(parents=True, exist_ok=True)
            (crate / path).write_text(text, encoding="utf-8")
        return crate

    def test_bundled_sqlite_is_listed_with_its_own_version_and_blessing(self):
        header = '''/*
** The author disclaims copyright to this source code.  In place of
** a legal notice, here is a blessing:
**
**    May you do good and not evil.
**    May you share freely, never taking more than you give.
**
*/
#define SQLITE_VERSION        "3.99.1"
'''
        crate = self.bundling_crate("libsqlite3-sys", {"sqlite3/sqlite3.h": header, "sqlite3/sqlite3.c": ""}, "bundled = []")
        self.workspace(['libsqlite3-sys = { path = "../libsqlite3-sys" }'],
                       '[features]\nbundled = ["libsqlite3-sys/bundled"]\n')
        output, log = self.generate_with_log()
        self.assertNotIn("[SQLite]", output)
        self.assertNotIn("warning", log)
        output = self.generate(LINUX, "--features", "bundled")
        self.assertIn("[SQLite](https://www.sqlite.org/) 3.99.1 — blessing\n  Part of libsqlite3-sys 1.2.3.\n", output)
        self.assertIn("a legal notice, here is a blessing:\n\n   May you do good and not evil.\n", output)
        (crate / "sqlite3/sqlite3.h").write_text("/* nothing */", encoding="utf-8")
        self.refuses("libsqlite3-sys 1.2.3: cannot find .*sqlite3.h; the package changed", LINUX, "--features", "bundled")

    def test_bundled_xz_text_is_pinned(self):
        version = "#define LZMA_VERSION_MAJOR 5\n#define LZMA_VERSION_MINOR 2\n#define LZMA_VERSION_PATCH 5\n"
        self.bundling_crate("lzma-sys", {"xz-5.2/COPYING": "Other terms", "xz-5.2/COPYING.GPLv2": "GNU General Public License",
                                         "xz-5.2/src/liblzma/api/lzma/version.h": version})
        self.depend_on("lzma-sys")
        self.refuses(r"lzma-sys 1\.2\.3: the text of XZ Utils \(liblzma\) is not the one accepted as")
        digest = hashlib.sha256(b"Other terms").hexdigest()
        with patch.dict(notices.PINNED_LICENSES, {"LicenseRef-XZ-Utils-Public-Domain": digest}):
            output = self.generate()
        self.assertIn("[XZ Utils (liblzma)](https://tukaani.org/xz/) 5.2.5 — LicenseRef-XZ-Utils-Public-Domain", output)
        self.assertNotIn("GNU General Public License", output)

    def test_build_dependency_that_holds_openssl_is_listed(self):
        self.bundling_crate("openssl-src", {"openssl/VERSION.dat": "MAJOR=3\nMINOR=6\nPATCH=3\n",
                                            "openssl/LICENSE.txt": "OpenSSL terms"})
        crate = self.library("openssl-sys")
        with (crate / "Cargo.toml").open("a", encoding="utf-8") as file:
            file.write('\n[build-dependencies]\nopenssl-src = { path = "../openssl-src", optional = true }\n'
                       '[features]\nvendored = ["dep:openssl-src"]\n')
        self.workspace(['openssl-sys = { path = "../openssl-sys" }'], '[features]\nvendored = ["openssl-sys/vendored"]\n')
        self.assertNotIn("[OpenSSL]", self.generate())
        self.assertIn("[OpenSSL](https://www.openssl.org/) 3.6.3 — Apache-2.0", self.generate(LINUX, "--features", "vendored"))

    def test_unknown_crate_with_c_code_is_named_in_a_warning(self):
        self.bundling_crate("unknown-sys", {"vendor/library.c": ""})
        self.bundling_crate("binding-sys", {"tests/abi.c": ""})
        self.bundling_crate("tree-sitter-example", {"src/parser.c": ""})
        self.depend_on("unknown-sys", "binding-sys", "tree-sitter-example")
        _, log = self.generate_with_log()
        self.assertRegex(log, r"warning: unknown-sys 1\.2\.3 .*vendor/library\.c.*bundled\.toml doesn't know this crate")
        self.assertEqual(log.count("warning:"), 1, log)

    def test_table_entry_ends_its_warning_when_the_owner_lists_the_file(self):
        self.library("wayland-protocols-plasma")
        self.depend_on("wayland-protocols-plasma")
        self.assertIn("warning: wayland-protocols-plasma 1.2.3: it generates code from KDE's blur.xml",
                      self.generate_with_log()[1])
        lgpl = buildtools.LGPL_FILE.read_text(encoding="utf-8")
        self.write_components(self.licenses, [self.component("blur.xml", license_id=buildtools.LGPL, file="blur.xml",
                                                            public_source=PROJECT)], lgpl)
        self.assertNotIn("warning:", self.generate_with_log()[1])

    def test_a_listed_file_under_the_lgpl_needs_a_public_repository(self):
        self.workspace([])
        lgpl = buildtools.LGPL_FILE.read_text(encoding="utf-8")
        entry = self.component("KDE blur.xml", license_id=buildtools.LGPL, file="blur.xml", public_source=PROJECT)
        self.write_components(self.licenses, [entry], lgpl)
        self.assertIn(f"build steps of this program are public at {PROJECT}, so anyone can rebuild it with a changed "
                      "version of blur.xml.", self.generate())
        for change, error in (({"file": None}, "license LGPL-2.1-or-later is not accepted; a listed library needs rebuild"),
                              ({"public_source": None}, "public_source belongs to a file or library"),
                              ({"rebuild": "guide.txt"}, "rebuild belongs to a library"),
                              ({"public_source": "private"}, "public_source must be an HTTP"),
                              ({"license": "LGPL-3.0-or-later"}, "license LGPL-3.0-or-later is not accepted")):
            with self.subTest(change=change):
                changed = {key: value for key, value in {**entry, **change}.items() if value is not None}
                self.write_components(self.licenses, [changed], lgpl)
                self.refuses(error)
        self.write_components(self.licenses, [entry], "See the LGPL.")
        self.refuses("needs the full text of the GNU Lesser General Public License")

    def test_a_listed_library_under_the_lgpl_needs_instructions_for_a_changed_copy(self):
        self.workspace([])
        lgpl = buildtools.LGPL_FILE.read_text(encoding="utf-8").replace("GNU LESSER", "GNU LIBRARY")
        parts = [self.component(name, license_id="LGPL-2.0-or-later", public_source=PROJECT, rebuild="guide.txt")
                 for name in ("engine", "compiler")]
        guide = "\n".join([*(part["source"] for part in parts), PROJECT, "Build it like this."])
        self.write_components(self.licenses, parts, lgpl)
        self.refuses("missing text file: .*guide.txt")
        (self.licenses / "guide.txt").write_text(guide, encoding="utf-8")
        output = self.generate()
        self.assertEqual(output.count("[How to do that](#rebuild-1)"), 2)
        self.assertEqual(output.count("Build it like this."), 1)
        self.assertIn('<a id="rebuild-1"></a>', output)
        for change, error in (({"rebuild": None}, "a listed library needs rebuild and public_source"),
                              ({"public_source": None}, "public_source belongs to a file or library"),
                              ({"public_source": "https://example.com/other"}, "guide.txt must name https://example.com/other"),
                              ({"source": "https://example.com/other"}, "guide.txt must name https://example.com/other"),
                              ({"license": "LGPL-3.0-or-later"}, "license LGPL-3.0-or-later is not accepted"),
                              ({"license": "GPL-2.0-or-later"}, "license GPL-2.0-or-later is not accepted"),
                              ({"license": "MIT"}, "public_source belongs to a file or library")):
            with self.subTest(change=change):
                changed = {key: value for key, value in {**parts[0], **change}.items() if value is not None}
                self.write_components(self.licenses, [changed], lgpl)
                self.refuses(error)
        self.write_components(self.licenses, parts, "See the LGPL.")
        self.refuses("needs the full text of the GNU Lesser General Public License")

    def test_lgpl_crate_is_refused(self):
        self.library("lgpl-library", buildtools.LGPL, buildtools.LGPL_FILE.read_text(encoding="utf-8"))
        self.depend_on("lgpl-library")
        self.refuses("lgpl-library")

    def test_font_license_needs_the_fonts_copyright_line(self):
        self.workspace([])
        terms = ("This Font Software is licensed under the SIL Open Font License, Version 1.1.\n"
                 '"Copyright Holder" refers to the holder.\n')
        entry = self.component("Example Font", license_id="OFL-1.1")
        self.write_components(self.licenses, [entry], "Copyright 2020 The Example Font Authors\n" + terms)
        self.assertIn("Copyright 2020 The Example Font Authors", self.generate())
        self.write_components(self.licenses, [entry], terms)
        self.refuses("needs the font's copyright line")

    def test_sell_variant_notice_is_accepted(self):
        text = ("Copyright 2010 Example Author\nPermission to use, copy, modify, distribute, and sell this software and its "
                "documentation for any purpose is hereby granted without fee.\n")
        self.library("protocol-library", "HPND-sell-variant", text)
        self.depend_on("protocol-library")
        self.assertIn(text, self.generate())

    def test_every_license_joined_with_and_needs_its_text(self):
        crate = self.library("joined-library", "MIT AND BSD-3-Clause", filename="LICENSE-MIT")
        self.depend_on("joined-library")
        self.refuses("joined-library 1.2.3: its license MIT AND BSD-3-Clause includes BSD-3-Clause, but the package has no text")
        bsd = ("Copyright 2020 Example. Redistribution and use in source and binary forms are permitted. Redistributions in "
               "binary form must reproduce the notice. Names may not be used to endorse or promote products.\n")
        (crate / "src/part").mkdir()
        (crate / "src/part/LICENSE").write_text(bsd, encoding="utf-8")
        output = self.generate()
        self.assertIn(bsd, output)
        self.assertIn("Permission is hereby granted", output)

    def test_jpeg_encoder_shows_the_terms_and_the_credit_sentence(self):
        crate = self.library("jpeg-encoder", "(MIT OR Apache-2.0) AND IJG", filename="LICENSE-MIT")
        (crate / "src/fdct.rs").write_text("/*\n * Ported from mozjpeg to rust\n *\n * The authors make NO WARRANTY.\n"
                                           " * assumed by the product vendor.\n */\n", encoding="utf-8")
        self.depend_on("jpeg-encoder")
        output = self.generate()
        self.assertIn("— IJG\n  Part of jpeg-encoder 1.2.3.\n"
                      "  this software is based in part on the work of the Independent JPEG Group\n", output)
        self.assertIn("\nThe authors make NO WARRANTY.\nassumed by the product vendor.\n", output)
        self.assertIn("### MIT\n\n- [jpeg-encoder]", output)

    def test_nested_license_of_bundled_code_is_printed_and_source_files_are_not(self):
        crate = self.library("nested-library")
        for name, text in (("third_party/part/LICENSE", "Nested part. Copyright 2015 Example Authors.\n"),
                           ("src/copying.rs", "fn not_a_license() {}\n"), ("tests/fonts/LICENSE", "Terms of a test font.\n")):
            (crate / name).parent.mkdir(parents=True, exist_ok=True)
            (crate / name).write_text(text, encoding="utf-8")
        self.depend_on("nested-library")
        output = self.generate()
        self.assertIn("### Further license files in these packages\n\n"
                      "- [nested-library](https://github.com/example/example-project) 1.2.3: third\\_party/part/LICENSE", output)
        self.assertIn("Nested part. Copyright 2015 Example Authors.", output)
        self.assertNotIn("not_a_license", output)
        self.assertNotIn("test font", output)

    def test_source_files_never_replace_the_standard_text(self):
        for name, files in (("foundation-library", ("src/copying.rs", "src/exception.rs", "src/tests/copying.rs")),
                            ("runtime-library", ("src/exception.rs", "src/ffi/exception.rs"))):
            crate = self.library(name, text=None)
            for file in files:
                (crate / file).parent.mkdir(parents=True, exist_ok=True)
                (crate / file).write_text("fn program_code() {}\n", encoding="utf-8")
        self.depend_on("foundation-library", "runtime-library")
        output = self.generate()
        self.assertNotIn("program_code", output)
        self.assertEqual(output.count("This package has no license file. The standard text is shown."), 2)

    def shared_text(self, text, crates, **changes):
        (self.licenses / "shared.txt").write_bytes(text.encode("utf-8"))
        entry = {"file": "shared.txt", "checksum": hashlib.sha256(text.encode("utf-8")).hexdigest(), "license": notices.LLVM,
                 "repository": PROJECT, "commit": "0" * 40, "path": "LICENSE", "crates": crates, **changes}
        lines = "\n".join(f"{key} = {json.dumps(value)}" for key, value in entry.items())
        (self.licenses / "about-clarify.toml").write_text(f"[[text]]\n{lines}\n", encoding="utf-8")

    def test_one_shared_text_serves_several_crates_and_names_its_origin(self):
        names = ["first-engine", "second-engine"]
        for name in names:
            self.library(name, notices.LLVM, None)
        self.depend_on(*names)
        self.refuses("first-engine 1.2.3: .* requires the complete LLVM exception")
        text = APACHE + "\n" + notices.LLVM_EXCEPTION
        self.shared_text(text, names)
        output = self.generate()
        self.assertEqual(output.count(text), 1)
        self.assertEqual(output.count(f"The text comes from the [repository]({PROJECT}), commit {'0' * 40}, LICENSE."), 2)
        self.shared_text(APACHE, names)
        self.refuses("first-engine 1.2.3: .* requires the complete LLVM exception")
        self.shared_text(notices.LLVM_EXCEPTION, names)
        self.refuses("first-engine 1.2.3: .* requires Apache-2.0 text")
        self.shared_text(text, names, checksum="0" * 64)
        self.refuses("text 1: checksum mismatch for shared.txt")

    def test_shared_text_cannot_change_a_license(self):
        self.library("plain-library", text=None)
        self.depend_on("plain-library")
        self.shared_text(APACHE, ["plain-library"], license="Apache-2.0")
        self.refuses("plain-library 1.2.3: a text for Apache-2.0 may not change license 'MIT'")
        self.shared_text(APACHE, ["plain-library"], license="GPL-3.0-only")
        self.refuses("license GPL-3.0-only is not accepted")

    def setup_stored_git_clarification(self, text):
        crate = self.library("git-clarified", "MIT", text=None, repository="https://github.com/Example/git-clarify")
        self.depend_on("git-clarified")
        checksum = hashlib.sha256(text.encode("utf-8")).hexdigest()
        revision = "0123456789abcdef" * 2 + "01234567"
        (self.licenses / "about-clarify.toml").write_text(f'''
[git-clarified.clarify]
license = "MIT"
override-git-commit = "{revision}"

[[git-clarified.clarify.git]]
path = "LICENSE"
checksum = "{checksum}"
''', encoding="utf-8")
        store = self.root / "texts"
        store.mkdir(exist_ok=True)
        self.enterContext(patch.object(notices, "STORED_TEXTS_DIR", store))
        url = f"https://raw.githubusercontent.com/Example/git-clarify/{revision}/LICENSE"
        return crate, store / f"{checksum}.txt", url, checksum

    def test_stored_git_text_is_used_without_network(self):
        text = "Copyright © 2026 Example Git Author\r\nPermission is hereby granted, free of charge.\r\n"
        _, stored, _, _ = self.setup_stored_git_clarification(text)
        stored.write_bytes(text.encode("utf-8"))

        def no_network(*args, **kwargs):
            raise AssertionError(f"network opener called: {args!r}")

        with (patch.object(notices.urllib.request, "urlopen", side_effect=no_network) as opener,
              patch.object(notices.time, "sleep", side_effect=AssertionError("paused")) as sleep):
            report = self.generate()
        self.assertIn(text, report)
        self.assertIn("### MIT\n", report)
        self.assertNotIn("The standard text is shown.", report)
        self.assertEqual(opener.call_count, 0)
        self.assertEqual(sleep.call_count, 0)
        self.assertEqual(list(notices.STORED_TEXTS_DIR.iterdir()), [stored])

    def test_damaged_stored_git_text_is_an_error_and_never_downloads(self):
        text = "Copyright © 2026 Example Git Author\nPermission is hereby granted, free of charge.\n"
        _, stored, _, _ = self.setup_stored_git_clarification(text)
        stored.write_bytes((text + "tampered\n").encode("utf-8"))
        with (patch.object(notices.urllib.request, "urlopen",
                           side_effect=AssertionError("must not download over a damaged stored text")) as opener,
              self.assertRaisesRegex(notices.NoticesError, re.escape(stored.name))):
            self.generate()
        opener.assert_not_called()

    def test_missing_stored_git_text_is_downloaded(self):
        text = "Copyright © 2026 Example Git Author\r\nPermission is hereby granted, free of charge.\r\n"
        _, stored, url, _ = self.setup_stored_git_clarification(text)
        self.assertFalse(stored.exists())
        raw = text.encode("utf-8")
        with patch.object(notices.urllib.request, "urlopen", return_value=io.BytesIO(raw)) as opener:
            report = self.generate()
        self.assertIn(text, report)
        self.assertNotIn("The standard text is shown.", report)
        self.assertEqual([call.args[0] for call in opener.call_args_list], [url])

        # Transient network errors are still retried when nothing is stored.
        with (patch.object(notices.urllib.request, "urlopen",
                           side_effect=[ConnectionResetError("reset"), io.BytesIO(raw)]) as opener,
              patch.object(notices.time, "sleep") as sleep):
            self.assertEqual(self.generate(), report)
        self.assertEqual(opener.call_count, 2)
        self.assertEqual([call.args[0] for call in sleep.call_args_list], [2])
        self.assertFalse(stored.exists())

    def test_stored_and_downloaded_git_text_keep_the_same_origin_and_notices(self):
        text = "Copyright © 2026 Example Git Author\r\nPermission is hereby granted, free of charge.\r\n"
        crate, stored, _, _ = self.setup_stored_git_clarification(text)
        raw = text.encode("utf-8")
        with patch.object(notices.urllib.request, "urlopen", return_value=io.BytesIO(raw)):
            downloaded_report = self.generate()

        accepted = set(notices.load_toml(notices.ACTION_DIR / "about.toml")["accepted"])
        clarifications = [notices.load_clarifications(self.licenses / "about-clarify.toml", accepted)]
        package = {
            "name": "git-clarified", "version": "1.2.3", "license": "MIT",
            "manifest_path": str(crate / "Cargo.toml"),
            "repository": "https://github.com/Example/git-clarify", "source": None,
        }
        with patch.object(notices.urllib.request, "urlopen", return_value=io.BytesIO(raw)):
            downloaded_texts = notices.clarification_texts(package, "MIT", clarifications)

        stored.write_bytes(raw)
        with patch.object(notices.urllib.request, "urlopen", side_effect=AssertionError("network used")) as opener:
            stored_texts = notices.clarification_texts(package, "MIT", clarifications)
            cached_report = self.generate()
        opener.assert_not_called()
        self.assertEqual(stored_texts, downloaded_texts)
        self.assertEqual(stored_texts, {text: ""})
        self.assertEqual(cached_report, downloaded_report)

    def test_texts_command_adds_only_missing_full_file_texts(self):
        text_a = "MIT terms for crate-a, Copyright © A.\n"
        text_b = "MIT terms for crate-b, Copyright © B.\n"
        sha_a = hashlib.sha256(text_a.encode()).hexdigest()
        sha_b = hashlib.sha256(text_b.encode()).hexdigest()
        sha_c = hashlib.sha256(b"section only").hexdigest()
        revision = "fedcba9876543210" * 2 + "fedcba98"
        clarify_dir = self.root / "program/licenses"
        clarify_dir.mkdir(parents=True)
        clarify_file = clarify_dir / "about-clarify.toml"
        clarify_file.write_text(f'''
[crate-a.clarify]
license = "MIT"
override-git-commit = "{revision}"
[[crate-a.clarify.git]]
path = "LICENSE"
checksum = "{sha_a}"

[crate-b.clarify]
license = "MIT"
override-git-commit = "{revision}"
[[crate-b.clarify.git]]
path = "LICENSE"
checksum = "{sha_b}"

[crate-c.clarify]
license = "MIT"
override-git-commit = "{revision}"
[[crate-c.clarify.git]]
path = "LICENSE"
start = "a"
end = "b"
checksum = "{sha_c}"
''', encoding="utf-8")
        store = self.root / "texts"
        store.mkdir()
        (store / f"{sha_b}.txt").write_bytes(text_b.encode())
        self.enterContext(patch.object(notices, "STORED_TEXTS_DIR", store))

        url_a = f"https://raw.githubusercontent.com/Example/crate-a/{revision}/LICENSE"
        packages = [
            {"id": "crate-a 1.0.0", "name": "crate-a", "version": "1.0.0", "source": None,
             "repository": "https://github.com/Example/crate-a", "manifest_path": str(self.root / "a/Cargo.toml")},
        ]

        def open_url(url, timeout=None):
            if url == url_a:
                return io.BytesIO(text_a.encode())
            raise AssertionError(f"unexpected download: {url}")

        with (patch.object(texts, "metadata_packages", return_value=packages) as metadata,
              patch.object(notices.urllib.request, "urlopen", side_effect=open_url) as opener,
              contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()) as stderr):
            self.assertEqual(texts.main([str(clarify_file)]), 0)
            self.assertIn("crate-c", stderr.getvalue())
            self.assertEqual(metadata.call_count, 1)
            self.assertEqual(opener.call_count, 1)

            self.assertEqual((store / f"{sha_a}.txt").read_bytes(), text_a.encode())
            self.assertEqual((store / f"{sha_b}.txt").read_bytes(), text_b.encode())
            self.assertFalse((store / f"{sha_c}.txt").exists())
            self.assertEqual(sorted(p.name for p in store.iterdir()), sorted([f"{sha_a}.txt", f"{sha_b}.txt"]))

            # Once everything is present, a second run downloads nothing and calls Cargo not at all.
            self.assertEqual(texts.main([str(clarify_file)]), 0)
            self.assertEqual(metadata.call_count, 1)
            self.assertEqual(opener.call_count, 1)

            # A damaged file in the folder is replaced with the verified download.
            (store / f"{sha_a}.txt").write_bytes(b"broken")
            self.assertEqual(texts.main([str(clarify_file)]), 0)
            self.assertEqual((store / f"{sha_a}.txt").read_bytes(), text_a.encode())

    def test_components_input_chooses_a_list_below_licenses(self):
        self.workspace([])
        (self.licenses / "components").mkdir()
        (self.licenses / "part.txt").write_text("Terms.", encoding="utf-8")
        (self.licenses / "components/worker.json").write_text(json.dumps([self.component("Worker part")]), encoding="utf-8")
        self.assertNotIn("Worker part", self.generate())
        self.assertIn("[Worker part]", self.generate(LINUX, "--components", "components/worker.json"))
        self.refuses("must be relative to licenses/", LINUX, "--components", "../components.json")

    def test_ios_library_with_several_manifests(self):
        self.library("first-library")
        self.library("second-library")
        self.workspace([], '[target.\'cfg(target_os = "ios")\'.dependencies]\nfirst-library = { path = "../first-library" }\n')
        other = self.library("other-program") / "Cargo.toml"
        with other.open("a", encoding="utf-8") as file:
            file.write('\n[dependencies]\nsecond-library = { path = "../second-library" }\n')
        notices.command(["cargo", "generate-lockfile", "--offline", "--manifest-path", other])
        target = self.work / "App/Resources/Notices.md"
        with (patch.object(notices, "install_cargo_about", return_value=ABOUT), contextlib.redirect_stdout(io.StringIO()),
              contextlib.redirect_stderr(io.StringIO())):
            self.assertEqual(notices.main(self.arguments("generate", "aarch64-apple-ios", "--manifest-paths", str(other),
                                                         "--output", str(target))), 0)
        output = target.read_text(encoding="utf-8")
        self.assertIn("[first-library]", output)
        self.assertIn("[second-library]", output)

    def test_program_without_rust_lists_only_its_components(self):
        arguments = ["generate", "--target", "x86_64-pc-windows-msvc", "--program-name", "Example Server"]

        def generate(*extra):
            return notices.generate_notices(notices.parse_args([*arguments, *extra])).decode("utf-8")

        with self.assertRaisesRegex(notices.NoticesError, "no manifest-paths, and .*components.json is empty"):
            generate()
        self.write_components(self.licenses, [self.component("Go")], "Go terms")
        output = generate()
        self.assertIn("## Other components\n\n- [Go](https://example.com/Go) 1 — MIT\n\n", output)
        for absent in ("Rust", "Mozilla", "Microsoft"):
            self.assertNotIn(absent, output)
        self.assertIn("[Microsoft C and C++ runtime libraries]", generate("--msvc-runtime", "static"))
        archive = self.zip({notices.NOTICE_NAME: output})
        with contextlib.redirect_stdout(io.StringIO()):
            self.assertEqual(notices.main(["check", *arguments[1:], "--archive", str(archive)]), 0)

    def vendored(self, name, version, license_id="MIT", body=""):
        """Add a crate to a local copy of the registry, so that two versions of it can be locked."""
        path = self.work / "vendor" / f"{name}-{version}"
        (path / "src").mkdir(parents=True)
        (path / "src/lib.rs").touch()
        (path / "LICENSE").write_text(MIT, encoding="utf-8")
        (path / ".cargo-checksum.json").write_text('{"files":{}}', encoding="utf-8")
        (path / "Cargo.toml").write_text(f'''[package]
name = "{name}"
version = "{version}"
edition = "2021"
license = "{license_id}"
repository = "{PROJECT}"
{body}''', encoding="utf-8")

    def test_crate_that_cargo_about_drops_is_still_listed(self):
        (self.work / ".cargo").mkdir()
        (self.work / ".cargo/config.toml").write_text(
            '[source.crates-io]\nreplace-with = "vendored"\n[source.vendored]\ndirectory = "vendor"\n', encoding="utf-8")
        self.vendored("deeper-library", "1.0.0")
        self.vendored("native-library", "2.0.0")
        self.vendored("native-library", "3.0.0", body='[dependencies]\ndeeper-library = "1"\n')
        self.vendored("forbidden-library", "1.0.0", "GPL-3.0-only")
        # cargo-about 0.9.3 looks only at the first declaration of native-library.
        self.vendored("keyring-library", "1.0.0", body='''
[target.'cfg(target_os = "ios")'.dependencies]
native-library = { version = "2", optional = true }
[target.'cfg(target_os = "macos")'.dependencies]
native-library = { version = "3", optional = true }
[target.'cfg(windows)'.dependencies]
forbidden-library = "1"
[features]
apple-native = ["dep:native-library"]
''')
        self.workspace(['keyring-library = { version = "1", features = ["apple-native"] }'])
        mac = self.generate("aarch64-apple-darwin")
        self.assertRegex(mac, r"\[native-library\]\(.*\) 3\.0\.0\n")
        self.assertIn("[deeper-library]", mac)
        self.assertNotIn("forbidden", mac)
        self.assertRegex(self.generate("aarch64-apple-ios"), r"\[native-library\]\(.*\) 2\.0\.0\n")
        self.assertNotIn("[native-library]", self.generate(LINUX))

    def test_recovery_keeps_registry_identity_and_both_locked_versions(self):
        (self.work / ".cargo").mkdir()
        (self.work / ".cargo/config.toml").write_text('''
[registries.example]
index = "sparse+https://example.invalid/"
[source.example]
registry = "sparse+https://example.invalid/"
replace-with = "vendored"
[source.vendored]
directory = "vendor"
''', encoding="utf-8")
        self.vendored("native-sys", "1.0.0", body='links = "example-native"\n')
        (self.work / "vendor/native-sys-1.0.0/build.rs").write_text("fn main() {}\n", encoding="utf-8")
        self.vendored("shared-library", "1.0.0")
        self.vendored("shared-library", "2.0.0")
        self.vendored("native-library", "1.0.0")
        self.vendored("native-library", "2.0.0", body='''
[dependencies]
native-sys = { version = "1", registry-index = "sparse+https://example.invalid/" }
shared-old = { version = "1", package = "shared-library", registry-index = "sparse+https://example.invalid/" }
shared-new = { version = "2", package = "shared-library", registry-index = "sparse+https://example.invalid/" }
''')
        self.library("platform-library")
        with (self.root / "platform-library/Cargo.toml").open("a", encoding="utf-8") as file:
            file.write('''
[target.'cfg(target_os = "ios")'.dependencies]
native-library = { version = "1", registry = "example", optional = true }
[target.'cfg(target_os = "macos")'.dependencies]
native-library = { version = "2", registry = "example", optional = true }
[features]
native = ["dep:native-library"]
''')
        self.workspace(['platform-library = { path = "../platform-library", features = ["native"] }'])
        lockfile = self.work / "Cargo.lock"
        original_lock = lockfile.read_bytes()
        # An unlocked probe could pick this newer compatible version.
        self.vendored("shared-library", "2.1.0")
        output = self.generate("aarch64-apple-darwin")
        for name, version in (("native-library", "2.0.0"), ("native-sys", "1.0.0"),
                              ("shared-library", "1.0.0"), ("shared-library", "2.0.0")):
            self.assertIn(f"[{name}]({PROJECT}) {version}\n", output)
        self.assertNotIn(f"[shared-library]({PROJECT}) 2.1.0", output)
        self.assertEqual(lockfile.read_bytes(), original_lock)

    def test_recovery_does_not_depend_on_binary_only_workspace_member(self):
        tool = self.work / "internal-tool"
        (tool / "src").mkdir(parents=True)
        (tool / "src/main.rs").write_text("fn main() {}\n", encoding="utf-8")
        (tool / "Cargo.toml").write_text('''
[package]
name = "internal-tool"
version = "0.1.0"
edition = "2021"
license = "GPL-3.0-only"
''', encoding="utf-8")
        vendor = self.work / "vendor"
        vendor.mkdir()
        self.library("shipped-library").rename(vendor / "shipped-library")
        shipped = self.work / "shipped-program"
        self.library("shipped-program").rename(shipped)
        (shipped / "src/lib.rs").unlink()
        (shipped / "src/main.rs").write_text("fn main() {}\n", encoding="utf-8")
        with (shipped / "Cargo.toml").open("a", encoding="utf-8") as file:
            file.write('\n[dependencies]\nshipped-library = { path = "../vendor/shipped-library" }\n')
        self.manifest = self.work / "Cargo.toml"
        self.manifest.write_text('''
[workspace]
members = ["shipped-program", "internal-tool"]
default-members = ["shipped-program"]
exclude = ["vendor/shipped-library"]
resolver = "2"
''', encoding="utf-8")
        notices.command(["cargo", "generate-lockfile", "--offline", "--manifest-path", self.manifest])
        self.manifest = shipped / "Cargo.toml"
        run = notices.run_cargo_about

        def omit_packages(about, manifest, *args, **kwargs):
            result = run(about, manifest, *args, **kwargs)
            if manifest == self.manifest:
                result["crates"] = [item for item in result["crates"]
                                    if item["package"]["name"] not in {"shipped-program", "shipped-library"}]
            return result

        # A binary listed by cargo tree but not by cargo-about cannot be recovered as a library.
        with patch.object(notices, "run_cargo_about", side_effect=omit_packages):
            output = self.generate("aarch64-apple-darwin")
        self.assertIn("[shipped-library]", output)
        self.assertNotIn("internal-tool", output)

    def test_recovery_refuses_a_crate_that_the_lockfile_does_not_have(self):
        self.library("lost-library")
        self.depend_on("lost-library")
        run, command = notices.run_cargo_about, notices.command

        def omit_library(about, manifest, *args, **kwargs):
            result = run(about, manifest, *args, **kwargs)
            if manifest == self.manifest:
                result["crates"] = [item for item in result["crates"] if item["package"]["name"] != "lost-library"]
            return result

        def add_newer(args, env=None, cwd=None):
            result = command(args, env=env, cwd=cwd)
            if args[:2] == ["cargo", "metadata"] and cwd is not None:
                resolution = json.loads(result.stdout)
                library = next(package for package in resolution["packages"] if package["name"] == "lost-library")
                resolution["packages"].append({**library, "id": "newer", "name": "newer-library"})
                return SimpleNamespace(stdout=json.dumps(resolution))
            return result

        with (patch.object(notices, "run_cargo_about", side_effect=omit_library),
              patch.object(notices, "command", side_effect=add_newer)):
            self.refuses("crates outside Cargo.lock: newer-library 1.2.3")

    def test_workspace_member_does_not_hide_a_library_with_the_same_name(self):
        (self.work / ".cargo").mkdir()
        (self.work / ".cargo/config.toml").write_text(
            '[source.crates-io]\nreplace-with = "vendored"\n[source.vendored]\ndirectory = "vendor"\n', encoding="utf-8")
        self.vendored("same-name", "1.2.3")
        self.library("same-name", text=None).rename(self.work / "same-name")
        self.workspace(['ours = { package = "same-name", path = "same-name" }',
                        'theirs = { package = "same-name", version = "1.2.3" }'])
        run = notices.run_cargo_about

        def omit_library(about, manifest, *args, **kwargs):
            result = run(about, manifest, *args, **kwargs)
            if manifest == self.manifest:
                result["crates"] = [item for item in result["crates"] if item["package"]["name"] != "same-name"]
            return result

        with patch.object(notices, "run_cargo_about", side_effect=omit_library):
            self.assertIn(f"[same-name]({PROJECT}) 1.2.3\n", self.generate())

    def test_crate_that_only_cargo_tree_lists_is_refused(self):
        self.library("first-library")
        self.depend_on("first-library")
        real = notices.cargo_tree
        with patch.object(notices, "cargo_tree", side_effect=lambda *a: real(*a) | {("lost-library", "2.0.0")}):
            self.refuses("lost-library 2.0.0: cargo tree lists this for the build")

    def git_library_repository(self):
        text = MIT.replace("Embark Studios", "Example Git Author")
        self.assertNotEqual(text, MIT)
        repository = self.library("git-repository", text=text, filename="LICENSE-MIT")
        for name in ("Cargo.toml", "src/lib.rs"):
            (repository / name).unlink()
        (repository / "src").rmdir()
        (repository / "Cargo.toml").write_text('[workspace]\nmembers = ["git-library"]\nresolver = "2"\n', encoding="utf-8")
        self.library("git-library", text=None).rename(repository / "git-library")
        for args in (["init", "-q"], ["add", "."], ["-c", "user.name=Example", "-c", "user.email=test@example.com",
                                                    "-c", "commit.gpgsign=false", "commit", "-qm", "Published library"]):
            notices.command(["git", "-C", repository, *args])
        self.enterContext(patch.dict(os.environ, {"CARGO_HOME": str(self.root / "cargo-home")}))
        with patch.dict(os.environ, {"CARGO_NET_OFFLINE": "false"}):
            real = notices.command

            def online(args, env=None, cwd=None):
                return real([arg for arg in args if arg != "--offline"], env=env, cwd=cwd)

            with patch.object(notices, "command", side_effect=online):
                self.workspace([f'git-library = {{ git = "{repository.as_uri()}" }}'])
        return repository

    def test_crate_from_git_shows_the_license_of_its_repository(self):
        self.git_library_repository()
        output = self.generate()
        self.assertIn("Example Git Author", output)
        self.assertNotIn("The standard text is shown", output)

    def test_recovery_keeps_git_at_its_locked_revision_offline(self):
        repository = self.git_library_repository()
        revision = notices.command(["git", "-C", repository, "rev-parse", "HEAD"]).stdout.strip()
        run = notices.run_cargo_about

        def omit_git(about, manifest, *args, **kwargs):
            result = run(about, manifest, *args, **kwargs)
            if manifest == self.manifest:
                result["crates"] = [item for item in result["crates"] if item["package"]["name"] != "git-library"]
            else:
                (package,) = [item["package"] for item in result["crates"] if item["package"]["name"] == "git-library"]
                self.assertEqual(package["source"], f"git+{repository.as_uri()}?rev={revision}#{revision}")
            return result

        with patch.object(notices, "run_cargo_about", side_effect=omit_git):
            output = self.generate()
        self.assertIn("Example Git Author", output)
        self.assertNotIn("The standard text is shown", output)

    def test_both_command_line_and_action_reuse_the_download_within_a_job(self):
        self.workspace([])
        env = {"GITHUB_ACTIONS": "true", "RUNNER_TEMP": str(self.root),
               "GITHUB_RUN_ID": "100", "GITHUB_RUN_ATTEMPT": "1", "GITHUB_JOB": "release"}
        for environment, expected in ((env, self.root / "third-party-notices-100-1-release"), ({"GITHUB_ACTIONS": ""}, None)):
            with (patch.dict(os.environ, environment), patch.object(notices, "install_cargo_about", return_value=ABOUT) as install):
                notices.generate_notices(notices.parse_args(self.arguments("generate")))
                self.assertEqual(install.call_args.kwargs["archive_cache"], expected)

    def test_action_installs_the_standard_library_sources_first(self):
        steps = (notices.ACTION_DIR / "action.yml").read_text(encoding="utf-8").split("runs:")[1]
        self.assertLess(steps.index("rustup component add rust-src"), steps.index("notices.py"))

    def test_every_step_of_the_action_is_pinned_to_a_commit(self):
        action = (notices.ACTION_DIR / "action.yml").read_text(encoding="utf-8")
        uses = re.findall(r"uses:\s*(\S+)", action)
        self.assertTrue(uses)
        for step in uses:
            self.assertRegex(step, r"^[\w./-]+@[0-9a-f]{40}$")

    def test_action_passes_every_input(self):
        action = (notices.ACTION_DIR / "action.yml").read_text(encoding="utf-8")
        inputs = re.findall(r"^  ([a-z0-9-]+):$", action.split("\noutputs:")[0], re.M)
        self.assertIn("msvc-runtime", inputs)
        environment = {"NOTICES_" + name.upper().replace("-", "_"): name for name in inputs}
        for variable, name in environment.items():
            self.assertIn(f"{variable}: ${{{{ inputs.{name} }}}}", action)
        environment["NOTICES_NO_DEFAULT_FEATURES"] = "true"
        with patch.dict(os.environ, environment):
            options = notices.action_options()
        for variable, name in environment.items():
            field = name.replace("-", "_") if variable != "NOTICES_NO_DEFAULT_FEATURES" else "no_default_features"
            expected = {"manifest_paths": ["manifest-paths"], "no_default_features": True}.get(field, name)
            self.assertEqual(getattr(options, field), expected)


class OurCrates(unittest.TestCase):
    """The lists that cortexkit-tokens and cortexkit-chatgpt-policy ship."""

    def names(self, crate, features):
        root = REPO / "crates" / crate
        manifest = notices.load_toml(root / "Cargo.toml")
        accepted = set(notices.load_toml(notices.ACTION_DIR / "about.toml")["accepted"])
        listed = notices.load_components(root / "licenses/components.json", root / "licenses", accepted, set(features),
                                         manifest["features"])
        return [component.name for component in listed]

    def test_tokens_names_only_the_enabled_vocabularies(self):
        always = self.names("cortexkit-tokens", [])
        self.assertEqual(len(always), 2)
        self.assertTrue(any("Oh My Pi" in name for name in always))
        self.assertTrue(any("o200k" in name for name in always))
        defaults = ["claude", "cl100k", "qwen", "deepseek", "glm", "gemma"]
        self.assertEqual(len(self.names("cortexkit-tokens", defaults)), 8)
        self.assertFalse(any("Kimi" in name for name in self.names("cortexkit-tokens", defaults)))
        self.assertTrue(any("Kimi" in name for name in self.names("cortexkit-tokens", ["kimi"])))

    def test_chatgpt_policy_names_both_origins(self):
        names = self.names("cortexkit-chatgpt-policy", [])
        self.assertEqual([name.split(" (")[0] for name in names], ["OpenAI Codex", "OpenCode"])

    def test_no_crate_here_hides_other_peoples_notices(self):
        for manifest in sorted(REPO.glob("crates/*/Cargo.toml")):
            with self.subTest(crate=manifest.parent.name):
                if not (manifest.parent / "licenses/components.json").is_file():
                    self.assertEqual(notices.foreign_notice_files(manifest.parent), [])


class WorkspaceSmoke(unittest.TestCase):
    def test_role_llm_runner_notices(self):
        manifest = REPO / "crates/cortexkit-role-llm-runner/Cargo.toml"
        with tempfile.TemporaryDirectory(prefix="notices-smoke-") as temporary:
            root = Path(temporary)
            (root / "licenses").mkdir()
            (root / "licenses/components.json").write_text("[]", encoding="utf-8")
            (root / "LICENSE").write_text(PROGRAM_LICENSE, encoding="utf-8")
            with contextlib.chdir(root), patch.object(notices, "install_cargo_about", return_value=ABOUT):
                for triple in (LINUX, WINDOWS):
                    with self.subTest(target=triple):
                        args = ["--manifest-paths", str(manifest), "--target", triple,
                                "--program-name", "Example Release"]
                        self.assertEqual(notices.main(["generate", *args]), 0)
                        report = (root / notices.NOTICE_NAME).read_bytes()
                        self.assertIn(b"[serde]", report)
                        self.assertIn(b"[ryu]", report)
                        self.assertIn(b"## Rust standard library (Rust ", report)
                        self.assertIn(b"### In-tree files and directories", report)
                        self.assertIn(b"### Out-of-tree crates", report)
                        self.assertNotIn(b"[cortexkit-role-llm-runner]", report)
                        with zipfile.ZipFile("release.zip", "w") as archive:
                            archive.writestr(notices.NOTICE_NAME, report)
                        self.assertEqual(notices.main(["check", *args, "--archive", "release.zip"]), 0)


if __name__ == "__main__":
    if len(sys.argv) < 2:
        sys.exit("usage: test_notices.py <pinned cargo-about binary> [unittest arguments]")
    ABOUT = Path(sys.argv.pop(1)).resolve(strict=True)
    unittest.main()
