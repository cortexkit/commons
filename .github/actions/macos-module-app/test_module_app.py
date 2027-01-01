"""Exercise the macOS module app step.

Most tests run anywhere: they build small Mach-O headers and ZIPs by hand and
replace Apple's tools with FakeMac. RealToolsTests needs a Mac. It signs a tiny C
program ad hoc, without a certificate.
"""

import contextlib
import hashlib
import io
import json
import os
import plistlib
import signal
import stat
import struct
import subprocess
import sys
import tempfile
import unittest
import zipfile
from pathlib import Path
from unittest import mock

import module_app

MODULE = "fusiform"
PROGRAM = "ck-fusiform"
APP = "Model Catalog.app"
ARCHIVE = f"{PROGRAM}-darwin-arm64.zip"
VERSION = "1.2.3"
TEAM = "ABCDE12345"
IDENTITY = f"Developer ID Application: Example Person ({TEAM})"
FINGERPRINT = "A" * 40
FOLDERS = ("DocumentsFolder", "DesktopFolder", "DownloadsFolder", "FileProviderDomain")
VOLUMES = ("RemovableVolumes", "NetworkVolumes")
ON_MAC = sys.platform == "darwin"
INTEL = 0x01000007


def mach_o(command=0x32, platform=1, minos=(13, 4, 0), cpu=0x0100000C, kind=2):
    """The start of a program. An unrelated load command comes before the one with the version."""
    version = minos[0] << 16 | minos[1] << 8 | minos[2]
    other = struct.pack("<4I", 0x1B, 16, 0, 0)
    fields = (platform, version, version, 0) if command == 0x32 else (version, version)
    build = struct.pack(f"<{2 + len(fields)}I", command, 8 + 4 * len(fields), *fields)
    return struct.pack("<8I", 0xFEEDFACF, cpu, 0, kind, 2, len(other + build), 0, 0) + other + build


class FakeMac:
    """Apple's tools as far as the step uses them, and one Developer ID certificate."""

    def __init__(self):
        self.identities = {FINGERPRINT: IDENTITY}
        self.calls = []
        self.identifier = None
        self.team = None
        self.authority = None
        self.flags = "0x10000(runtime)"
        self.timestamp = True
        self.entitlements = None
        self.notary = "Accepted"
        self.staple = 0
        # What Apple's tools say before they answer, one for each call.
        self.troubles = []
        self.says = f"{PROGRAM} {VERSION}\n"

    def __call__(self, command, **_):
        self.calls.append(command)
        name = Path(command[0]).name
        action = command[1]
        if name == "security":
            lines = [f'  {i}) {mark} "{who}"' for i, (mark, who) in enumerate(self.identities.items(), 1)]
            return self.answer("\n".join([*lines, f"     {len(lines)} valid identities found"]))
        if name == "codesign":
            return self.codesign(command)
        if name == "ditto":
            return self.ditto(Path(command[-2]), Path(command[-1]))
        if name == "xcrun":
            return self.xcrun(command)
        if name == PROGRAM and action == "--version":
            return self.answer(self.says)
        raise AssertionError(command)

    @staticmethod
    def answer(out="", err="", code=0):
        out = out if isinstance(out, bytes) else out.encode()
        return subprocess.CompletedProcess([], code, out, err.encode())

    def codesign(self, command):
        app = Path(command[-1])
        if "--sign" in command:
            seal = app / module_app.SIGNATURE
            seal.parent.mkdir()
            seal.write_text("seal")
            # As the real codesign leaves them on GitHub's Macs.
            seal.chmod(0o600)
            seal.parent.chmod(0o700)
            self.entitlements = b""
            if "--entitlements" in command:
                self.entitlements = Path(command[command.index("--entitlements") + 1]).read_bytes()
        elif "--entitlements" in command:
            return self.answer(self.entitlements)
        elif "-d" in command:
            info = plistlib.loads((app / "Contents/Info.plist").read_bytes())
            return self.answer(err="\n".join([
                f"Identifier={self.identifier or info['CFBundleIdentifier']}",
                f"CodeDirectory v=20500 size=306 flags={self.flags} hashes=3+3 location=embedded",
                f"Authority={self.authority or IDENTITY}",
                "Authority=Developer ID Certification Authority",
                *(["Timestamp=24 Dec 2026 at 12:00:00"] if self.timestamp else []),
                f"TeamIdentifier={self.team or TEAM}",
            ]))
        return self.answer()

    def ditto(self, app, archive):
        with zipfile.ZipFile(archive, "w") as content:
            for path in (app, *sorted(app.rglob("*"))):
                content.write(path, path.relative_to(app.parent))
        return self.answer()

    def xcrun(self, command):
        tool, action = command[1:3]
        if self.troubles:
            return self.answer(err=self.troubles.pop(0), code=1)
        if (tool, action) == ("notarytool", "submit"):
            return self.answer(json.dumps({"id": "submission", "status": self.notary}))
        if (tool, action) == ("notarytool", "log"):
            return self.answer("the program isn't signed")
        if (tool, action) == ("stapler", "staple") and not self.staple:
            ticket = Path(command[-1]) / module_app.TICKET
            ticket.write_text("ticket")
            ticket.chmod(0o600)
        return self.answer(err="no ticket", code=self.staple)

    def did(self, *words):
        return [command for command in self.calls if all(word in command for word in words)]


class Case(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name)
        self.program = self.root / PROGRAM
        self.program.write_bytes(mach_o())
        self.notices = self.root / "notices.md"
        self.notices.write_text("Notices of a sample.\n", encoding="utf-8")
        self.out = self.root / "out"
        self.zip = self.root / "finished" / ARCHIVE
        self.zip.parent.mkdir()
        self.outputs = self.root / "outputs"
        environment = mock.patch.dict(os.environ, {"GITHUB_OUTPUT": str(self.outputs)})
        environment.start()
        self.addCleanup(environment.stop)
        self.addCleanup(signal.signal, signal.SIGTERM, signal.getsignal(signal.SIGTERM))

    def step(self, *arguments):
        """Run the step and return what it printed."""
        with contextlib.redirect_stdout(io.StringIO()) as output:
            module_app.main([str(argument) for argument in arguments])
        return output.getvalue()

    def refused(self, reason, *arguments):
        with self.assertRaises(SystemExit) as stopped:
            self.step(*arguments)
        self.assertIn(reason, str(stopped.exception.code))

    def build(self, *extra, version=VERSION):
        return ("build", "--module-id", MODULE, "--program", self.program, "--version", version,
                "--notices", self.notices, "--output", self.out, *extra)

    def check(self, *extra):
        return ("check", "--module-id", MODULE, "--archive", self.zip, *extra)

    def entitlements(self, value):
        path = self.root / "entitlements.plist"
        path.write_bytes(plistlib.dumps(value))
        return path


class TableTests(unittest.TestCase):
    def setUp(self):
        self.table = json.loads(module_app.TABLE.read_text(encoding="utf-8"))
        self.modules = module_app.read_table()

    def test_every_module_has_its_name_and_identifier(self):
        projects = ("CortexKit", "io.cortexkit.projects")
        tools = ("Agent Foundational Toolkit", "io.cortexkit.code-tools")
        expected = {
            "entorhinal": ("ck-entorhinal", *projects),
            "prefrontal": ("ck-prefrontal", *projects),
            "engram": ("ck-engram", *projects),
            "magic-context": ("ck-mc", *projects),
            "basal": ("ck-basal", *projects),
            "occipital": ("ck-occipital", *projects),
            "motor": ("ck-motor", *projects),
            "aft": ("ck-aft", *tools),
            "thalamus-harness": ("ck-thalamus-harness", *tools),
            "mcp-stdio-adapter": ("ck-mcp-stdio-adapter", *tools),
            "callosum": ("ck-callosum", "Connected Devices", "io.cortexkit.callosum"),
            "broca": ("ck-broca", "Model Runner", "io.cortexkit.broca"),
            "claustrum": ("ck-claustrum", "Credential Vault", "io.cortexkit.claustrum"),
            "cingulate": ("ck-cingulate", "Approvals", "io.cortexkit.cingulate"),
            "striatum": ("ck-striatum", "AI Model Routing", "io.cortexkit.striatum"),
            "insula": ("ck-insula", "Usage Limits", "io.cortexkit.insula"),
            "astrocyte": ("ck-astrocyte", "Spending Tracker", "io.cortexkit.astrocyte"),
            "colliculus": ("ck-colliculus", "Voice and Media", "io.cortexkit.colliculus"),
            "plexus": ("ck-plexus", "Service Connections", "io.cortexkit.plexus"),
            "fusiform": ("ck-fusiform", "Model Catalog", "io.cortexkit.fusiform"),
            "synapse": ("ck-synapse", "Local AI Engine", "io.cortexkit.synapse"),
            "wernicke": ("ck-wernicke", "Chat Bots", "io.cortexkit.wernicke"),
            "cerebellum": ("ck-cerebellum", "Browser and Computer Use", "io.cortexkit.cerebellum"),
            "cerebellum-pim": ("ck-cerebellum-pim", "Calendars and Contacts for Fonsos", "io.cortexkit.cerebellum-pim"),
            "cerebellum-fda": ("ck-cerebellum-fda", "Mail and Messages for Fonsos", "io.cortexkit.cerebellum-fda"),
        }
        self.assertEqual({m.id: (m.program, m.name, m.identifier) for m in self.modules.values()}, expected)

    def test_every_module_says_why_it_asks(self):
        network = "CortexKit reaches this address because your settings name it."
        special = {
            "callosum": "Your computers and phones find each other on this network.",
            "broca": "CortexKit reaches the model servers that you set up on this network, or the internet through its proxy.",
            "fusiform": "CortexKit loads its list of models through the proxy that's set on this Mac.",
        }
        projects = {**dict.fromkeys(FOLDERS, "Your Fonsos work on projects in this folder."),
                    **dict.fromkeys(VOLUMES, "Your Fonsos work on projects on this drive.")}
        # The names come from the permission service of macOS 27.3.1. Those for location and
        # the local network aren't in it and were added. README.md says how to redo the list.
        command = ("AppData AppleEvents AppleMusic AudioCapture BluetoothAlways BluetoothPeripheral Calendars"
                   " CalendarsFullAccess CalendarsWriteOnlyAccess Camera Contacts FocusStatus HomeKit LocalNetwork"
                   " Location LocationAlways LocationAlwaysAndWhenInUse LocationWhenInUse Microphone Motion"
                   " PhotoLibrary PhotoLibraryAdd Reminders RemindersFullAccess Siri SpeechRecognition"
                   " SystemAdministration").split()
        for module in self.modules.values():
            expected = {"LocalNetwork": special.get(module.id, network)}
            if module.identifier == "io.cortexkit.projects":
                expected = {**projects, "LocalNetwork": "CortexKit connects to a computer in your network that you set up for it."}
            elif module.identifier == "io.cortexkit.code-tools":
                expected = {**projects, **dict.fromkeys(command, "A command that a Fonso runs asks for this.")}
            elif module.id == "astrocyte":
                expected |= dict.fromkeys(FOLDERS + VOLUMES, "One of your AI apps keeps its data here, and CortexKit counts what it used.")
            elif module.id == "synapse":
                expected |= dict.fromkeys(FOLDERS + VOLUMES, "The AI model that you chose lies in this folder.")
            # These three open no connection to the network. Full Disk Access, which the
            # third one needs, has no sentence.
            elif module.id == "cerebellum":
                expected = {"AppleEvents": "Your Fonsos use Mail, Notes and Photoshop with this, only in the ways you allow."}
            elif module.id == "cerebellum-pim":
                allowed = "you choose, and change them only where you allow it."
                expected = {
                    "CalendarsFullAccess": f"Your Fonsos read the calendars {allowed}",
                    "RemindersFullAccess": f"Your Fonsos read the reminder lists {allowed}",
                    "Contacts": f"Your Fonsos read contacts in the groups or accounts {allowed}",
                }
            elif module.id == "cerebellum-fda":
                expected = {}
            with self.subTest(module=module.id):
                self.assertEqual(module.sentences, {f"NS{key}UsageDescription": text for key, text in expected.items()})

    def test_only_connected_devices_names_a_service_on_the_network(self):
        for module in self.modules.values():
            with self.subTest(module=module.id):
                info = module_app.info_plist(module, "1.2.3", "13.0")
                expected = ["_cortexkit._tcp"] if module.id == "callosum" else None
                self.assertEqual(info.get("NSBonjourServices"), expected)

    def test_mistakes_in_the_table_are_refused(self):
        def app(number, **changes):
            return lambda table: table["apps"][number].update(changes)

        def sentence(text, keys=("NSCameraUsageDescription",)):
            return lambda table: table["apps"][2]["sentences"].update({text: list(keys)})

        for reason, change in [
            ("only letters and spaces", app(0, name="CortexKit 2")),
            ("only letters and spaces", app(0, name=" CortexKit")),
            ("only letters and spaces", app(0, name="../CortexKit")),
            ("two apps have the identifier", app(1, identifier="io.cortexkit.projects")),
            ("must have io.cortexkit.<module id>", app(2, identifier="io.cortexkit.other")),
            ("has no modules", app(0, modules={})),
            ("stands in two apps", app(0, modules={"aft": "ck-other", "engram": "ck-engram"})),
            ("stands in two apps", app(0, modules={"other": "ck-aft", "engram": "ck-engram"})),
            ("internal word 'agent'", sentence("Your agent asks for this.")),
            ("internal word 'Broca'", sentence("Broca asks for this.")),
            ("internal word 'ck-mc'", sentence("The program ck-mc asks for this.")),
            ("isn't a sentence", sentence("No end")),
            ("isn't a name such as", sentence("Fine.", ["NSCameraUsage"])),
            ("isn't a Bonjour type", app(2, **{"bonjour-services": ["cortexkit"]})),
            ("two sentences for NSLocalNetworkUsageDescription", sentence("Fine.", ["NSLocalNetworkUsageDescription"])),
        ]:
            with self.subTest(reason=reason):
                table = json.loads(json.dumps(self.table))
                change(table)
                with self.assertRaisesRegex(ValueError, reason):
                    module_app.read_table(json.dumps(table))
        with self.assertRaisesRegex(ValueError, "repeats name"):
            module_app.read_table('{"apps": [{"name": "A", "name": "B"}]}')

    def test_every_use_checks_the_table(self):
        with tempfile.TemporaryDirectory() as scratch:
            broken = Path(scratch) / "modules.json"
            self.table["apps"][0]["name"] = "Cortex-Kit"
            broken.write_text(json.dumps(self.table), encoding="utf-8")
            with mock.patch.object(module_app, "TABLE", broken):
                for arguments in (
                    ["check", "--module-id", MODULE, "--archive", "none.zip", "--contents-only"],
                    ["build", "--module-id", MODULE, "--program", "p", "--version", VERSION, "--notices", "n",
                     "--output", "o"],
                ):
                    with self.subTest(mode=arguments[0]), self.assertRaises(SystemExit) as stopped:
                        module_app.main(arguments)
                    self.assertIn("only letters and spaces", str(stopped.exception.code))


class AppTests(Case):
    def test_the_oldest_macos_is_the_programs_or_the_one_that_cortexkit_supports(self):
        for content, expected in [
            (mach_o(), "15.0"),
            (mach_o(minos=(9, 9, 9)), "15.0"),
            (mach_o(minos=(15, 0, 0)), "15.0"),
            (mach_o(minos=(15, 4, 1)), "15.4.1"),
            (mach_o(command=0x24, minos=(26, 0, 0)), "26.0"),
            (mach_o(cpu=INTEL, minos=(15, 4, 1)), "15.4.1"),
        ]:
            with self.subTest(expected=expected):
                self.program.write_bytes(content)
                self.assertEqual(module_app.minimum_macos(self.program), expected)
        for name, content in {
            "32-bit": mach_o(cpu=7), "both": b"\xca\xfe\xba\xbe" + mach_o(), "library": mach_o(kind=6), "for iPhones": mach_o(platform=2),
            "cut": mach_o()[:50], "empty": b"", "script": b"#!/bin/sh\necho a program needs more than this\n",
        }.items():
            with self.subTest(name=name), self.assertRaisesRegex(ValueError, "isn't a macOS program for one processor"):
                self.program.write_bytes(content)
                module_app.minimum_macos(self.program)

    def test_the_app_holds_the_program_the_icon_the_notices_and_the_facts(self):
        self.program.chmod(0o600)
        old = os.umask(0o077)
        try:
            app = module_app.assemble(module_app.find_module(MODULE), self.program, VERSION, self.notices, self.root)
        finally:
            os.umask(old)
        self.assertEqual(app.name, APP)
        files = {path.relative_to(app).as_posix(): path for path in app.rglob("*") if path.is_file()}
        self.assertEqual(set(files), {"Contents/Info.plist", f"Contents/MacOS/{PROGRAM}",
                                      "Contents/Resources/CortexKit.icns",
                                      "Contents/Resources/THIRD-PARTY-NOTICES.md"})
        self.assertEqual(files[f"Contents/MacOS/{PROGRAM}"].read_bytes(), mach_o())
        self.assertEqual(files["Contents/Resources/THIRD-PARTY-NOTICES.md"].read_bytes(), self.notices.read_bytes())
        for name, path in {**files, "app": app, "folder": app / "Contents/MacOS"}.items():
            wanted = 0o755 if path.is_dir() or path.name == PROGRAM else 0o644
            self.assertEqual(stat.S_IMODE(path.stat().st_mode), wanted, name)
        self.assertEqual(plistlib.loads(files["Contents/Info.plist"].read_bytes()), {
            "CFBundleIdentifier": "io.cortexkit.fusiform",
            "CFBundleName": "Model Catalog",
            "CFBundleDisplayName": "Model Catalog",
            "CFBundleExecutable": PROGRAM,
            "CFBundlePackageType": "APPL",
            "CFBundleVersion": VERSION,
            "CFBundleShortVersionString": VERSION,
            "CFBundleIconFile": "CortexKit.icns",
            "LSUIElement": True,
            "LSMinimumSystemVersion": "15.0",
            "NSLocalNetworkUsageDescription": "CortexKit loads its list of models through the proxy that's set on this Mac.",
        })

    def test_the_icon_has_every_size(self):
        data = module_app.ICON.read_bytes()
        self.assertEqual((data[:4], int.from_bytes(data[4:8], "big")), (b"icns", len(data)))
        kinds, offset = set(), 8
        while offset < len(data):
            kinds.add(data[offset:offset + 4])
            offset += int.from_bytes(data[offset + 4:offset + 8], "big")
        # 128, 256 and 512 points, each also for screens with double density.
        self.assertLessEqual({b"ic07", b"ic08", b"ic09", b"ic10", b"ic13", b"ic14"}, kinds)


class CheckTests(Case):
    """`check` of ZIPs made by hand, without a signature that macOS would accept."""

    def setUp(self):
        super().setUp()
        module = module_app.find_module(MODULE)
        self.info = module_app.info_plist(module, VERSION, "15.0")

    def pack(self, changes=None, extra=(), modes=None):
        """Write the ZIP. A change to None leaves a file out; extra are further (name, bytes, mode)."""
        files = {
            "Contents/Info.plist": plistlib.dumps(self.info),
            f"Contents/MacOS/{PROGRAM}": mach_o(),
            "Contents/Resources/CortexKit.icns": module_app.ICON.read_bytes(),
            "Contents/Resources/THIRD-PARTY-NOTICES.md": self.notices.read_bytes(),
            "Contents/_CodeSignature/CodeResources": b"seal",
            **(changes or {}),
        }
        entries = [(f"{APP}/{name}", data, 0o100755 if name.endswith(PROGRAM) else 0o100644)
                   for name, data in files.items() if data is not None]
        with zipfile.ZipFile(self.zip, "w") as content:
            for name, data, mode in [(f"{APP}/", b"", 0o040755), (f"{APP}/Contents/", b"", 0o040755), *entries, *extra]:
                entry = zipfile.ZipInfo(name)
                entry.external_attr = (modes or {}).get(name, mode) << 16
                # The duplicate that one test needs makes zipfile warn.
                with mock.patch("warnings.warn"):
                    content.writestr(entry, data)

    def contents(self, *extra):
        return self.check("--contents-only", *extra)

    def test_a_good_zip_passes_and_stays_as_it_is(self):
        self.pack()
        before = self.zip.read_bytes()
        said = self.step(*self.contents("--version", VERSION, "--notices", self.notices))
        self.assertIn(f"{APP} {VERSION}", said)
        self.assertIn("The signature wasn't checked", said)
        self.assertIn("the checksum wasn't compared", said)
        self.assertEqual(self.zip.read_bytes(), before)
        self.assertEqual([path.name for path in self.zip.parent.iterdir()], [ARCHIVE])
        self.pack({"Contents/CodeResources": b"ticket"})
        self.step(*self.contents())

    def test_anything_beside_the_apps_own_files_is_refused(self):
        program = f"{APP}/Contents/MacOS/{PROGRAM}"
        for reason, extra in [
            ("nothing beside it", ("README.md", b"text", 0o100644)),
            ("nothing beside it", ("__MACOSX/._Model Catalog.app", b"", 0o100644)),
            ("nothing beside it", ("../outside", b"", 0o100644)),
            ("nothing beside it", ("/outside", b"", 0o100644)),
            ("nothing beside it", ("CortexKit.app/Contents/Info.plist", b"", 0o100644)),
            ("doesn't belong", (f"{APP}/../outside", b"", 0o100644)),
            ("doesn't belong", (f"{APP}/Contents/MacOS/ck-other", b"", 0o100755)),
            ("doesn't belong", (f"{APP}/Contents/Helpers/", b"", 0o040755)),
            ("is a link", (f"{APP}/Contents/Resources/link", b"/etc/passwd", 0o120777)),
            ("twice", (program, b"other", 0o100755)),
        ]:
            with self.subTest(entry=extra[0]):
                self.pack(extra=[extra])
                self.refused(reason, *self.contents())
        # A link in the place of a file that belongs there.
        self.pack(modes={program: 0o120777})
        self.refused("is a link", *self.contents())
        self.pack(modes={program: 0o100644})
        self.refused("isn't executable", *self.contents())
        # Files and folders that only the first owner could read.
        for name, mode in ((f"{APP}/{module_app.SIGNATURE}", 0o100600), (f"{APP}/Contents/", 0o040700)):
            with self.subTest(closed=name):
                self.pack(modes={name: mode})
                self.refused("can't be read by everyone", *self.contents())

    def test_missing_files_are_refused(self):
        for name in ("Contents/Info.plist", f"Contents/MacOS/{PROGRAM}", "Contents/Resources/CortexKit.icns",
                     "Contents/Resources/THIRD-PARTY-NOTICES.md", "Contents/_CodeSignature/CodeResources"):
            with self.subTest(name=name):
                self.pack({name: None})
                self.refused(f"the ZIP lacks {APP}/{name}", *self.contents())

    def test_another_modules_app_is_refused(self):
        self.pack()
        self.refused("must hold CortexKit.app", "check", "--module-id", "engram", "--archive", self.zip,
                     "--contents-only")

    def test_every_fact_in_the_property_list_counts(self):
        good = dict(self.info)
        for key, value in [
            ("CFBundleIdentifier", "io.cortexkit.projects"), ("CFBundleName", "Other"), ("CFBundleVersion", "1.2.4"),
            ("CFBundleExecutable", "ck-other"), ("LSUIElement", 1), ("LSMinimumSystemVersion", "12.0"),
            ("NSLocalNetworkUsageDescription", "Because."), ("NSLocalNetworkUsageDescription", None),
            ("NSCameraUsageDescription", "Added."),
        ]:
            with self.subTest(key=key, value=value):
                self.info = {name: text for name, text in {**good, key: value}.items() if text is not None}
                self.pack()
                self.refused(f"Info.plist: {key} is", *self.contents())
        self.info = {**good, "CFBundleShortVersionString": "v1"}
        self.pack()
        self.refused("not a version", *self.contents())
        for content in (b"no list", b"<plist><dict>", plistlib.dumps(["a list"])):
            self.pack({"Contents/Info.plist": content})
            self.refused("Info.plist", *self.contents())

    def test_version_notices_icon_and_checksum_must_fit(self):
        self.pack()
        self.refused("the version 1.2.3, not 1.2.4", *self.contents("--version", "1.2.4"))
        other = self.root / "other.md"
        other.write_text("Other notices.\n", encoding="utf-8")
        self.refused("differs from", *self.contents("--notices", other))
        checksum = self.zip.with_name(f"{ARCHIVE}.sha256")
        checksum.write_text(f"{'0' * 64}  {ARCHIVE}\n", encoding="utf-8")
        self.refused("doesn't fit the ZIP", *self.contents())
        checksum.write_text(f"{hashlib.sha256(self.zip.read_bytes()).hexdigest()}  {ARCHIVE}\n", encoding="utf-8")
        self.assertNotIn("checksum", self.step(*self.contents()))
        checksum.unlink()
        self.pack({"Contents/Resources/THIRD-PARTY-NOTICES.md": b" \n"})
        self.refused("is empty", *self.contents())
        self.pack({"Contents/Resources/CortexKit.icns": b"icns"})
        self.refused("isn't the icon", *self.contents())

    def test_the_signature_is_never_skipped_unasked(self):
        self.pack()
        self.refused("the team must be", *self.check())
        self.refused("the team must be", *self.check("--team-id", "Example"))
        with mock.patch.object(module_app.sys, "platform", "linux"):
            self.refused("only be made and checked on a Mac", *self.check("--team-id", TEAM))
            self.refused("only be made and checked on a Mac", *self.build())

    def test_a_file_that_is_no_zip_is_refused(self):
        self.zip.write_bytes(b"not a ZIP")
        self.refused("not a zip file", *self.contents())


class SigningTests(Case):
    """The order of the work and every refusal, with FakeMac in place of Apple's tools."""

    def setUp(self):
        super().setUp()
        self.mac = FakeMac()
        for patch in (mock.patch.object(module_app.sys, "platform", "darwin"),
                      mock.patch.object(module_app.subprocess, "run", self.mac)):
            patch.start()
            self.addCleanup(patch.stop)
        self.key = self.root / "key.p8"
        self.key.write_text("not a real key")
        self.credentials = ("--api-key-path", self.key, "--api-key-id", "KEY", "--api-issuer-id", "ISSUER")

    def nothing_left(self):
        self.assertFalse(self.out.exists(), "the output folder is still there")

    def failed(self, reason, *extra):
        self.refused(reason, *self.build(*extra))
        self.nothing_left()

    def test_without_credentials_it_stops_after_the_signed_zip(self):
        said = self.step(*self.build())
        self.assertIn("Stopped after the signed ZIP", said)
        self.assertEqual({path.name for path in self.out.iterdir()}, {APP, ARCHIVE, f"{ARCHIVE}.sha256"})
        self.assertEqual((self.out / f"{ARCHIVE}.sha256").read_bytes(),
                         f"{hashlib.sha256((self.out / ARCHIVE).read_bytes()).hexdigest()}  {ARCHIVE}\n".encode())
        self.assertEqual(self.outputs.read_text(encoding="utf-8").splitlines(), [
            f"app={self.out / APP}", f"archive={self.out / ARCHIVE}",
            f"checksum={self.out / ARCHIVE}.sha256", "notarized=false"])
        self.assertFalse(self.mac.did("xcrun"))
        (sign,) = self.mac.did("--sign")
        self.assertEqual(sign[:-1], ["codesign", "--force", "--options", "runtime", "--timestamp", "--sign", FINGERPRINT])
        self.assertTrue(self.mac.did("ditto", "-c", "-k", "--keepParent"))
        verify = self.mac.did("codesign", "--verify", "--strict")[0]
        self.assertIn(f'certificate leaf[subject.OU] = "{TEAM}"', verify[verify.index("-R") + 1])
        # The program starts from a renamed copy of the whole app.
        (start,) = self.mac.did("--version")
        self.assertRegex(start[0], rf"/ckdev-{MODULE}\.app/Contents/MacOS/{PROGRAM}$")

    def test_with_credentials_the_zip_holds_the_stapled_app(self):
        self.step(*self.build(*self.credentials, "--asset-name", "sample"))
        archive = self.out / "sample-darwin-arm64.zip"
        with zipfile.ZipFile(archive) as content:
            self.assertEqual(content.read(f"{APP}/{module_app.TICKET}"), b"ticket")
            for entry in content.infolist():
                started = entry.is_dir() or entry.filename.endswith(f"/{PROGRAM}")
                self.assertEqual(stat.S_IMODE(entry.external_attr >> 16), 0o755 if started else 0o644, entry.filename)
        self.assertIn(hashlib.sha256(archive.read_bytes()).hexdigest(),
                      (self.out / f"{archive.name}.sha256").read_text(encoding="utf-8"))
        self.assertIn("notarized=true", self.outputs.read_text(encoding="utf-8"))
        (submit,) = self.mac.did("notarytool")
        self.assertIn("--wait", submit)
        # What Apple gets was checked before, so the first start precedes the submission.
        names = [Path(command[0]).name for command in self.mac.calls]
        self.assertLess(names.index(PROGRAM), self.mac.calls.index(submit))
        self.assertEqual(names.count(PROGRAM), 2)
        self.zip.write_bytes(archive.read_bytes())
        self.step(*self.check("--team-id", TEAM))

    def test_the_zip_is_named_after_the_programs_processor(self):
        self.program.write_bytes(mach_o(cpu=INTEL))
        self.step(*self.build())
        intel = f"{PROGRAM}-darwin-x64.zip"
        self.assertEqual({path.name for path in self.out.iterdir()}, {APP, intel, f"{intel}.sha256"})
        content = (self.out / intel).read_bytes()
        checked = ("--team-id", TEAM, "--notarized", "false")
        for name, reason in [
            (intel, None),
            (ARCHIVE, f"{ARCHIVE} holds a program for x64"),
            # A name of somebody's own says nothing about the processor.
            ("downloaded.zip", None),
        ]:
            with self.subTest(name=name):
                self.zip = self.root / "finished" / name
                self.zip.write_bytes(content)
                if reason:
                    self.refused(reason, *self.check(*checked))
                    self.refused(reason, *self.check("--contents-only"))
                else:
                    self.step(*self.check(*checked))

    def test_a_refused_notarization_leaves_nothing(self):
        self.mac.notary = "Invalid"
        self.failed("Apple didn't accept the app (Invalid): the program isn't signed", *self.credentials)
        self.mac.notary, self.mac.staple = "Accepted", 65
        self.failed("no ticket", *self.credentials)

    def test_apple_is_asked_again_only_when_it_gave_no_answer(self):
        offline = "Error: HTTPError(statusCode: nil, error: Error Domain=NSURLErrorDomain Code=-1009"
        busy = "Error: HTTPError(statusCode: Optional(503), error: nil)"
        refused = "Error: HTTPError(statusCode: Optional(403), error: nil)"
        with mock.patch.object(module_app.time, "sleep") as sleep, contextlib.redirect_stderr(io.StringIO()):
            self.mac.troubles = [refused]
            self.failed("Optional(403)", *self.credentials)
            sleep.assert_not_called()
            self.mac.troubles = [offline] * 4
            self.failed("Code=-1009", *self.credentials)
            self.assertEqual([call.args for call in sleep.call_args_list], [(30,), (60,), (120,)])
            self.mac.troubles = [offline, busy]
            self.mac.calls.clear()
            self.step(*self.build(*self.credentials))
        self.assertEqual(len(self.mac.did("notarytool", "submit")), 3)

    def test_credentials_must_be_complete_and_need_a_certificate(self):
        self.failed("needs all three", *self.credentials[:4])
        self.failed("only an app that is signed with a Developer ID", *self.credentials, "--identity", "ad-hoc")
        self.failed("missing.p8", "--api-key-path", self.root / "missing.p8", *self.credentials[2:])
        self.assertFalse(self.mac.calls)

    def test_the_certificate_is_chosen_from_the_keychain(self):
        other = "Developer ID Application: Other Person (ZZZZZ12345)"
        for identities, wanted, reason in [
            ({}, "", "only nothing"),
            ({"B" * 40: "Apple Development: Example Person (ABCDE12345)"}, "", "only Apple Development"),
            ({FINGERPRINT: IDENTITY, "B" * 40: other}, "", "several"),
            # The old and the renewed certificate have the same name.
            ({FINGERPRINT: IDENTITY, "B" * 40: IDENTITY}, IDENTITY, "several"),
            ({FINGERPRINT: IDENTITY}, other, "no Developer ID Application certificate 'Developer ID"),
            ({FINGERPRINT: "Developer ID Application: Nobody"}, "", "names no team"),
        ]:
            with self.subTest(identities=identities, wanted=wanted):
                self.mac.identities = identities
                self.failed(reason, "--identity", wanted)
        self.mac.identities = {FINGERPRINT: IDENTITY, "B" * 40: other}
        for wanted in (IDENTITY, FINGERPRINT.lower()):
            self.assertEqual(module_app.choose_signer(wanted), (TEAM, IDENTITY, FINGERPRINT))

    def test_a_wrong_signature_is_refused(self):
        for field, value, reason in [
            ("identifier", PROGRAM, f"the identifier {PROGRAM}, not io.cortexkit.fusiform"),
            ("team", "ZZZZZ12345", "the team ZZZZZ12345"),
            ("authority", "Developer ID Application: Other Person (ABCDE12345)", "is by Developer ID"),
            ("flags", "0x0(none)", "lacks the hardened runtime"),
            ("timestamp", False, "lacks a timestamp"),
            ("says", "ck-fusiform 1.2.30\n", "not 1.2.3"),
            ("says", "", "not 1.2.3"),
        ]:
            with self.subTest(field=field), mock.patch.object(self.mac, field, value):
                self.failed(reason)

    def test_the_entitlements_are_exactly_the_given_ones(self):
        given = self.entitlements({"com.apple.security.cs.allow-jit": True})
        self.step(*self.build("--entitlements", given))
        self.zip.write_bytes((self.out / ARCHIVE).read_bytes())
        rehearsal = self.check("--team-id", TEAM, "--notarized", "false")
        self.assertIn("The notarization wasn't checked", self.step(*rehearsal, "--entitlements", given))
        self.refused("the signed entitlements are", *rehearsal)
        self.mac.entitlements = plistlib.dumps({"com.apple.security.cs.allow-jit": 1})
        self.refused("the signed entitlements are", *rehearsal, "--entitlements", given)
        self.refused("carries no notarization ticket", *self.check("--team-id", TEAM, "--entitlements", self.entitlements(
            {"com.apple.security.cs.allow-jit": 1})))
        given.write_text("no list")
        self.refused("can't be read", *rehearsal, "--entitlements", given)

    def test_nothing_that_exists_is_overwritten(self):
        self.out.mkdir()
        for name in (APP, ARCHIVE, f"{ARCHIVE}.sha256"):
            with self.subTest(name=name):
                path = self.out / name
                # A link to nowhere counts as well.
                path.symlink_to("nowhere")
                self.refused("isn't overwritten", *self.build())
                self.assertEqual(list(self.out.iterdir()), [path])
                path.unlink()
        self.assertFalse(self.mac.calls)

    def test_a_late_conflict_takes_back_what_was_placed(self):
        self.out.mkdir()
        taken = self.out / ARCHIVE

        def start(*_):
            taken.write_text("from somebody else")
        with mock.patch.object(module_app, "check_start", start):
            self.refused("isn't overwritten", *self.build())
        self.assertEqual(list(self.out.iterdir()), [taken])
        self.assertEqual(taken.read_text(), "from somebody else")

    def test_a_canceled_workflow_leaves_nothing(self):
        def cancel(*_):
            signal.raise_signal(signal.SIGTERM)
        with mock.patch.object(module_app, "check_start", cancel):
            self.failed("stopped")

    def test_wrong_inputs_are_refused(self):
        self.refused("doesn't list the module 'unknown'", "build", "--module-id", "unknown", *self.build()[3:])
        for version in ("v1.2.3", "1.2", ""):
            self.refused("is not a version", *self.build(version=version))
        self.failed("can't be the name of a release file", "--asset-name", "../sample")
        self.notices.write_text("\n")
        self.failed("is empty")
        self.program.write_bytes(b"#!/bin/sh\n")
        self.failed("isn't a macOS program for one processor")
        self.program = self.root / "ck-other"
        self.failed("program is ck-fusiform, not ck-other")


@unittest.skipUnless(ON_MAC, "codesign exists only on macOS")
class RealToolsTests(Case):
    """Apple's own tools with an ad-hoc signature, which needs no certificate."""

    def setUp(self):
        super().setUp()
        source = self.root / "program.c"
        source.write_text(f'#include <stdio.h>\nint main(void) {{ puts("{PROGRAM} {VERSION}"); return 0; }}\n')
        subprocess.run(["clang", "-arch", "arm64", "-mmacosx-version-min=13.4", source, "-o", self.program], check=True)

    def build_and_check(self, *extra):
        said = self.step(*self.build("--identity", "ad-hoc", *extra))
        self.zip = self.out / ARCHIVE
        self.assertIn("isn't notarized", said)
        return self.step(*self.check("--team-id", "ad-hoc", "--version", VERSION, "--notices", self.notices, *extra))

    def test_build_and_check(self):
        self.build_and_check()
        app = self.out / APP
        subprocess.run(["codesign", "--verify", "--strict", app], check=True)
        # shasum wrote and read these files in the owners' workflows.
        subprocess.run(["shasum", "-a", "256", "-c", f"{ARCHIVE}.sha256"], cwd=self.out, check=True, capture_output=True)
        info = plistlib.loads((app / "Contents/Info.plist").read_bytes())
        self.assertEqual(info["LSMinimumSystemVersion"], "15.0")
        self.refused("failed", *self.check("--team-id", TEAM))
        self.refused("isn't overwritten", *self.build("--identity", "ad-hoc"))

    def test_entitlements(self):
        given = self.entitlements({"com.apple.security.cs.allow-jit": True})
        self.build_and_check("--entitlements", given)
        self.refused("the signed entitlements are", *self.check("--team-id", "ad-hoc"))

    def test_a_change_after_signing_is_refused(self):
        self.build_and_check()
        with zipfile.ZipFile(self.zip) as content:
            entries = [(entry, content.read(entry)) for entry in content.infolist()]
        self.zip = self.root / "finished" / ARCHIVE
        with zipfile.ZipFile(self.zip, "w") as content:
            for entry, data in entries:
                content.writestr(entry, b"Other notices.\n" if entry.filename.endswith(module_app.NOTICES) else data)
        self.step(*self.check("--contents-only"))
        self.refused("codesign --verify failed", *self.check("--team-id", "ad-hoc"))

    def test_a_signature_without_the_hardened_runtime_is_refused(self):
        module = module_app.find_module(MODULE)
        app = module_app.assemble(module, self.program, VERSION, self.notices, self.root)
        subprocess.run(["codesign", "--force", "--sign", "-", app], check=True, capture_output=True)
        with self.assertRaisesRegex(ValueError, "hardened runtime"):
            module_app.check_signature(module, app, module_app.Signer(), {})


if __name__ == "__main__":
    unittest.main()
