#!/usr/bin/env python3
"""Offline self-tests for check-dep-floors.sh and check-unpublished-floors.sh.

Each test builds a small workspace with path dependencies on tiny sibling crates,
a Cargo local registry for published versions, and a `file://` sparse-index
directory for the index lookups. Cargo runs with `CARGO_NET_OFFLINE=true`, so no
test contacts crates.io or any other network address.
"""
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tarfile
import tempfile
import time
import unittest

SCRIPTS = Path(__file__).resolve().parent


def index_path(name):
    name = name.lower()
    if len(name) < 3:
        return f"{len(name)}/{name}"
    if len(name) == 3:
        return f"3/{name[0]}/{name}"
    return f"{name[:2]}/{name[2:4]}/{name}"


class Fixture:
    def __init__(self, root):
        self.root = Path(root)
        self.ws = self.root / "ws"
        self.registry = self.root / "registry"
        self.reg_index = self.registry / "index"
        self.index = self.root / "index"
        self.cargo_home = self.root / "cargo-home"
        self.tmp = self.root / "tmp"
        self.members = []

        for directory in (self.ws, self.reg_index, self.index, self.cargo_home, self.tmp):
            directory.mkdir(parents=True, exist_ok=True)
        (self.reg_index / "config.json").write_text(
            json.dumps({"dl": f"file://{self.registry}/{{crate}}/{{version}}/download"}) + "\n",
            encoding="utf-8")
        self._git("init", "-q", "-b", "main")
        self._git("config", "user.email", "test@example.invalid")
        self._git("config", "user.name", "test")

        # Cargo reads $CARGO_HOME/config.toml from every directory, including the
        # unpacked package the script builds outside this workspace.
        (self.cargo_home / "config.toml").write_text(
            "[source.crates-io]\n"
            'replace-with = "fixture-registry"\n\n'
            "[source.fixture-registry]\n"
            f'local-registry = "{self.registry}"\n',
            encoding="utf-8")

        # The scripts resolve the repository root from their own location, so
        # place them where they expect to be inside the fixture workspace.
        scripts = self.ws / "scripts"
        (scripts / "checks").mkdir(parents=True)
        for rel in ("check-dep-floors.sh", "check-unpublished-floors.sh"):
            shutil.copy2(SCRIPTS / rel, scripts / rel)
            (scripts / rel).chmod(0o755)
        shutil.copy2(SCRIPTS / "checks" / "unpublished-crates.py",
                     scripts / "checks" / "unpublished-crates.py")
        self._write_workspace_toml()

    def _git(self, *args):
        subprocess.run(["git", "-C", str(self.reg_index), *args], check=True,
                       stdout=subprocess.PIPE, stderr=subprocess.PIPE)

    def _write_workspace_toml(self):
        members = ", ".join(f'"crates/{name}"' for name in sorted(set(self.members)))
        (self.ws / "Cargo.toml").write_text(
            f'[workspace]\nmembers = [{members}]\nresolver = "2"\n', encoding="utf-8")

    def add_published(self, name, version, body, deps=(), yanked=False):
        """Add a published version to both Cargo's local registry and the file:// index."""
        source = self.root / "published-src" / f"{name}-{version}"
        (source / "src").mkdir(parents=True)
        dep_lines = "\n".join(f'{dep_name} = "{req}"' for dep_name, req in deps)
        manifest = f'[package]\nname = "{name}"\nversion = "{version}"\nedition = "2021"\n'
        if dep_lines:
            manifest += f"\n[dependencies]\n{dep_lines}\n"
        (source / "Cargo.toml").write_text(manifest, encoding="utf-8")
        (source / "src" / "lib.rs").write_text(body + "\n", encoding="utf-8")

        archive = self.registry / f"{name}-{version}.crate"
        with tarfile.open(archive, "w:gz") as tar:
            tar.add(source, arcname=f"{name}-{version}")
        checksum = hashlib.sha256(archive.read_bytes()).hexdigest()
        dep_rows = [{
            "name": dep_name, "req": req, "features": [], "optional": False,
            "default_features": True, "target": None, "kind": "normal",
        } for dep_name, req in deps]
        row = {
            "name": name, "vers": version, "deps": dep_rows, "cksum": checksum,
            "features": {}, "yanked": yanked,
        }
        for directory in (self.reg_index, self.index):
            path = directory / index_path(name)
            path.parent.mkdir(parents=True, exist_ok=True)
            with path.open("a", encoding="utf-8") as file:
                file.write(json.dumps(row) + "\n")
        self._git("add", ".")
        self._git("commit", "-q", "-m", f"{name} {version}")

    def add_member(self, name, version, deps=None, registry_deps=None, body="pub fn present() {}",
                   publish=True, features=""):
        self.members.append(name)
        directory = self.ws / "crates" / name
        (directory / "src").mkdir(parents=True)
        lines = []
        for dep_name, req in (deps or {}).items():
            lines.append(f'{dep_name} = {{ version = "{req}", path = "../{dep_name}" }}')
        for dep_name, req in (registry_deps or {}).items():
            lines.append(f'{dep_name} = "{req}"')
        publish_line = "" if publish else "publish = false\n"
        manifest = (
            f'[package]\nname = "{name}"\nversion = "{version}"\nedition = "2021"\n{publish_line}'
        )
        if features:
            manifest += f"\n[features]\n{features}\n"
        if lines:
            manifest += "\n[dependencies]\n" + "\n".join(lines) + "\n"
        (directory / "Cargo.toml").write_text(manifest, encoding="utf-8")
        (directory / "src" / "lib.rs").write_text(body + "\n", encoding="utf-8")
        self._write_workspace_toml()

    def env(self):
        env = {
            "PATH": os.environ["PATH"],
            "HOME": str(self.root),
            "CARGO_HOME": str(self.cargo_home),
            "TMPDIR": str(self.tmp),
            "CARGO_NET_OFFLINE": "true",
            "CARGO_TERM_COLOR": "never",
            "CK_DEP_FLOORS_INDEX": self.index.as_uri(),
        }
        # rustup keeps the toolchains below the real home folder unless it's told otherwise.
        env["RUSTUP_HOME"] = os.environ.get("RUSTUP_HOME") or str(Path.home() / ".rustup")
        if "RUSTUP_TOOLCHAIN" in os.environ:
            env["RUSTUP_TOOLCHAIN"] = os.environ["RUSTUP_TOOLCHAIN"]
        return env

    def run_script(self, args, extra_env=None):
        env = self.env()
        if extra_env:
            env.update(extra_env)
        return subprocess.run(args, cwd=self.ws, env=env, text=True,
                              stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=180)


def media_like_fixture(scratch, requirement="0.1.0"):
    """An unpublished sibling with a new function and a crate using it."""
    fixture = Fixture(scratch)
    for patch in (0, 1, 12):
        fixture.add_published("ck-budget", f"0.1.{patch}", "pub fn old_item() {}")
    fixture.add_member("ck-budget", "0.1.13",
                       body="pub fn old_item() {} pub fn new_item() {}")
    fixture.add_member("ck-media", "0.3.4", deps={"ck-budget": requirement},
                       body="pub fn f() { ck_budget::new_item(); }",
                       features='extra = []\n')
    return fixture


class BeforeReleaseFloors(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory(prefix="dep-floors-test-")
        self.addCleanup(self._tmp.cleanup)

    def fixture_path(self, name):
        return Path(self._tmp.name) / name

    def test_published_floor_fails_even_though_sibling_version_is_unpublished(self):
        fixture = media_like_fixture(self.fixture_path("low"))
        result = fixture.run_script(
            ["bash", "scripts/check-dep-floors.sh", "--before-release", "ck-media"])
        self.assertNotEqual(result.returncode, 0, result.stdout)
        self.assertIn("failed to compile with published floor 0.1.0", result.stdout)
        self.assertNotIn("from this tree", result.stdout)

    def test_unpublished_sibling_comes_from_tree_when_requirement_admits_it(self):
        fixture = Fixture(self.fixture_path("tree"))
        # Many published versions make Cargo abbreviate its mismatch list with
        # ", ..." and reject non-last floors; all of them must be skipped cleanly.
        for patch in range(20):
            fixture.add_published("ck-budget", f"0.1.{patch}", "pub fn old_item() {}")
        fixture.add_member("ck-budget", "0.1.20",
                           body="pub fn old_item() {} pub fn new_item() {}")
        fixture.add_member("ck-media", "0.3.4", deps={"ck-budget": "0.1.20"},
                           body="pub fn f() { ck_budget::new_item(); }",
                           features='extra = []\n')
        result = fixture.run_script(
            ["bash", "scripts/check-dep-floors.sh", "--before-release", "ck-media"])
        self.assertEqual(result.returncode, 0, result.stdout)
        self.assertIn("passed with unpublished version 0.1.20 from this tree", result.stdout)
        self.assertNotIn("could not resolve", result.stdout)

    def test_next_admitted_published_floor_is_tried_from_registry(self):
        fixture = Fixture(self.fixture_path("next"))
        fixture.add_published("ck-budget", "0.1.0", "pub fn old_item() {}")
        fixture.add_published("ck-budget", "0.1.4", "pub fn old_item() {}")
        fixture.add_published("ck-budget", "0.1.5", "pub fn old_item() {} pub fn new_item() {}")
        fixture.add_member("ck-budget", "0.1.13",
                           body="pub fn old_item() {} pub fn new_item() {}")
        fixture.add_member("ck-media", "0.3.4", deps={"ck-budget": "0.1.5"},
                           body="pub fn f() { ck_budget::new_item(); }")
        result = fixture.run_script(
            ["bash", "scripts/check-dep-floors.sh", "--before-release", "ck-media"])
        self.assertEqual(result.returncode, 0, result.stdout)
        self.assertIn("passed at published floor 0.1.5", result.stdout)
        self.assertNotIn("passed with unpublished version 0.1.5", result.stdout)

    def test_transitive_requirement_excludes_old_floors_even_when_list_is_abbreviated(self):
        fixture = Fixture(self.fixture_path("third"))
        for patch in range(20):
            fixture.add_published("ck-budget", f"0.1.{patch}", "pub fn old_item() {}")
        fixture.add_published("ck-third", "0.5.0", "pub fn third() {}",
                              deps=[("ck-budget", ">=0.1.10")])
        fixture.add_member("ck-budget", "0.1.20", body="pub fn old_item() {}")
        fixture.add_member("ck-media", "0.3.4", deps={"ck-budget": "0.1.0"},
                           registry_deps={"ck-third": "0.5.0"},
                           body="pub fn f() { ck_budget::old_item(); }")
        result = fixture.run_script(
            ["bash", "scripts/check-dep-floors.sh", "--before-release", "ck-media"])
        self.assertEqual(result.returncode, 0, result.stdout)
        self.assertIn("passed at published floor 0.1.10", result.stdout)
        self.assertNotIn("could not resolve published floor", result.stdout)

    def test_other_unpublished_sibling_stays_from_tree_while_floors_are_checked(self):
        fixture = Fixture(self.fixture_path("mixed"))
        fixture.add_published("ck-leaf", "0.2.0", "pub fn leaf_old() {}")
        fixture.add_published("ck-budget", "0.1.0", "pub fn old_item() {}")
        fixture.add_member("ck-leaf", "0.2.3", body="pub fn leaf_old() {} pub fn leaf_new() {}")
        fixture.add_member("ck-budget", "0.1.13", body="pub fn old_item() {}")
        fixture.add_member(
            "ck-media", "0.3.4", deps={"ck-budget": "0.1.0", "ck-leaf": "0.2.0"},
            body="pub fn f() { ck_budget::old_item(); ck_leaf::leaf_new(); }")
        result = fixture.run_script(
            ["bash", "scripts/check-dep-floors.sh", "--before-release", "ck-media"])
        # ck-budget's floor passes only because ck-leaf came from the tree, and then
        # ck-leaf's own old published floor fails because it lacks leaf_new.
        self.assertNotEqual(result.returncode, 0, result.stdout)
        self.assertIn("ck-budget (requirement ^0.1.0): passed at published floor 0.1.0", result.stdout)
        self.assertIn("ck-leaf (requirement ^0.2.0): failed to compile with published floor 0.2.0",
                      result.stdout)

    def test_mode_without_option_still_uses_registry_versions(self):
        fixture = media_like_fixture(self.fixture_path("release"))
        result = fixture.run_script(["bash", "scripts/check-dep-floors.sh", "ck-media"])
        self.assertNotEqual(result.returncode, 0, result.stdout)
        self.assertIn("failed to compile with published floor 0.1.0", result.stdout)
        self.assertNotIn("from this tree", result.stdout)


class UnpublishedJob(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory(prefix="dep-floors-job-test-")
        self.addCleanup(self._tmp.cleanup)

    def test_job_checks_only_publishable_crates_missing_from_crates_io(self):
        fixture = Fixture(Path(self._tmp.name))
        fixture.add_published("ck-sib", "0.1.0", "pub fn old_item() {}")
        fixture.add_published("ck-published-app", "1.4.0", "pub fn present() {}")
        # Two poison crates that fail check-dep-floors.sh if the job runs them:
        # one whose version is already published, one not publishable at all.
        fixture.add_published("ck-bad-sib", "0.1.0", "pub fn old_only() {}")
        fixture.add_member("ck-published-app", "1.4.0", registry_deps={"ck-bad-sib": "0.1.0"},
                           body="pub fn f() { ck_bad_sib::brand_new(); }")
        fixture.add_member("ck-private-app", "0.1.0", registry_deps={"ck-bad-sib": "0.1.0"},
                           body="pub fn f() { ck_bad_sib::brand_new(); }", publish=False)
        fixture.add_member("ck-unpub-app", "0.2.0", registry_deps={"ck-sib": "0.1.0"},
                           body="pub fn f() { ck_sib::old_item(); }")
        fixture.add_member("ck-unpub-second", "0.5.0", registry_deps={"ck-sib": "0.1.0"},
                           body="pub fn f() { ck_sib::old_item(); }")

        result = fixture.run_script(["bash", "scripts/check-unpublished-floors.sh"])
        self.assertEqual(result.returncode, 0, result.stdout)
        self.assertIn("ck-unpub-app 0.2.0", result.stdout)
        self.assertIn("PASS: ck-unpub-app 0.2.0 dependency floors", result.stdout)
        self.assertIn("PASS: ck-unpub-second 0.5.0 dependency floors", result.stdout)
        self.assertNotIn("==> ck-published-app", result.stdout)
        self.assertNotIn("==> ck-private-app", result.stdout)
        self.assertNotIn("==> ck-sib", result.stdout)

    def test_job_ends_at_once_when_no_version_is_missing_from_crates_io(self):
        fixture = Fixture(Path(self._tmp.name))
        fixture.add_published("ck-published-app", "1.4.0", "pub fn present() {}")
        fixture.add_member("ck-published-app", "1.4.0")
        # Replace check-dep-floors.sh with a tripwire that records any invocation.
        marker = Path(self._tmp.name) / "called.log"
        tripwire = fixture.ws / "scripts" / "check-dep-floors.sh"
        tripwire.write_text(
            f'#!/usr/bin/env bash\necho called >> "{marker}"\nexit 42\n', encoding="utf-8")

        start = time.monotonic()
        result = fixture.run_script(["bash", "scripts/check-unpublished-floors.sh"])
        elapsed = time.monotonic() - start
        self.assertEqual(result.returncode, 0, result.stdout)
        self.assertIn("nothing to check", result.stdout)
        self.assertFalse(marker.exists(), "check-dep-floors.sh ran with no unpublished version")
        self.assertLess(elapsed, 30, f"job took {elapsed:.1f}s with nothing to check")

    def test_job_fails_and_names_crate_when_a_new_version_has_a_bad_floor(self):
        fixture = media_like_fixture(Path(self._tmp.name), requirement="0.1.0")
        result = fixture.run_script(["bash", "scripts/check-unpublished-floors.sh"])
        self.assertNotEqual(result.returncode, 0, result.stdout)
        self.assertIn("Dependency floors before release failed for: ck-media", result.stdout)


if __name__ == "__main__":
    unittest.main(verbosity=2)
