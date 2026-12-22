"""Offline Cargo fixtures and a smoke test using the commons lockfile."""

import contextlib
import hashlib
import io
import os
import sys
import tarfile
import tempfile
import unittest
import zipfile
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

import notices


REPO = notices.ACTION_DIR.parents[2]
MIT = (REPO / "third_party/tryhard/LICENSE-MIT").read_text(encoding="utf-8")
APACHE = (REPO / "third_party/tryhard/LICENSE-APACHE").read_text(encoding="utf-8")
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
        self.root = Path(scratch)
        self.work = self.root / "workspace"
        self.licenses = self.work / "licenses"
        self.licenses.mkdir(parents=True)
        self.components = self.licenses / "components.json"
        self.components.write_text("[]", encoding="utf-8")
        self.enterContext(contextlib.chdir(self.work))
        self.enterContext(patch.dict(os.environ, {"CARGO_NET_OFFLINE": "true"}))
        sysroot = self.root / "sysroot"
        self.std_doc = sysroot / "share/doc/rust/COPYRIGHT-library.html"
        self.std_licenses = self.std_doc.parent / "licenses"
        self.std_licenses.mkdir(parents=True)
        self.std_doc.write_text(STD_HTML, encoding="utf-8")
        (self.std_licenses / "MIT.txt").write_text(STD_TEXT, encoding="utf-8")
        command = notices.command

        def fake_rustc(args, env=None):
            if args[0] == "rustc":
                assert env is not None
                self.assertEqual(env["RUSTUP_AUTO_INSTALL"], "0")
            if args == ["rustc", "--version"]:
                return SimpleNamespace(stdout="rustc 1.88.0 (fake)\n")
            if args == ["rustc", "--print", "sysroot"]:
                return SimpleNamespace(stdout=str(sysroot) + "\n")
            return command(args, env=env)

        self.enterContext(patch.object(notices, "command", side_effect=fake_rustc))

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

    def check(self, archive, error=None):
        with (patch.object(notices, "install_cargo_about", return_value=ABOUT),
              contextlib.redirect_stderr(io.StringIO()) as stderr,
              contextlib.redirect_stdout(io.StringIO())):
            status = notices.main(self.arguments("check", LINUX, "--archive", str(archive)))
        if error is None:
            self.assertEqual(status, 0, stderr.getvalue())
        else:
            self.assertEqual(status, 1, stderr.getvalue())
            self.assertIn(error, stderr.getvalue())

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

    def test_std_notices_fail_by_crate_and_license(self):
        self.workspace([])
        self.std_doc.write_text(STD_HTML.replace("GPL-3.0-only OR MIT", "GPL-3.0-only"), encoding="utf-8")
        with self.assertRaisesRegex(notices.NoticesError, "dual-example 1.2.3: license GPL-3.0-only is not accepted"):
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
        self.library("cortexkit-owned", repository="https://github.com/cortexkit/example")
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


class WorkspaceSmoke(unittest.TestCase):
    def test_role_llm_runner_notices(self):
        manifest = REPO / "crates/cortexkit-role-llm-runner/Cargo.toml"
        with tempfile.TemporaryDirectory(prefix="notices-smoke-") as temporary:
            root = Path(temporary)
            (root / "licenses").mkdir()
            (root / "licenses/components.json").write_text("[]", encoding="utf-8")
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
