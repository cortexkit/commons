#!/usr/bin/env python3
"""Turn a CortexKit module's macOS program into a small signed app, or check a finished one.

macOS puts a program's file name, such as "ck-callosum", into its permission
windows. Only an app can bring a readable name and a sentence that says why.
modules.json holds these names and sentences. README.md explains the inputs.
This needs only Python, and Apple's own tools for signing and packing.
"""

import argparse
import contextlib
import hashlib
import json
import os
import plistlib
import re
import shutil
import signal
import stat
import struct
import subprocess
import sys
import tempfile
import time
import zipfile
from pathlib import Path, PurePosixPath
from typing import NamedTuple, Optional
from xml.parsers.expat import ExpatError

HERE = Path(__file__).resolve().parent
TABLE = HERE / "modules.json"
ICON = HERE / "CortexKit.icns"
NOTICES = "THIRD-PARTY-NOTICES.md"
AD_HOC = "ad-hoc"
VERSION = re.compile(r"\d+\.\d+\.\d+(?:[-+][0-9A-Za-z.+-]+)?")
TEAM = re.compile(r"[0-9A-Z]{10}")
SENTENCE_KEY = re.compile(r"NS[A-Za-z]+UsageDescription")
BONJOUR_TYPE = re.compile(r"_[a-z0-9-]{1,15}\._(?:tcp|udp)")
SIGNATURE = "Contents/_CodeSignature/CodeResources"
# Where macOS looks for the notarization ticket that stapler adds.
TICKET = "Contents/CodeResources"


class Module(NamedTuple):
    id: str
    program: str
    name: str
    identifier: str
    sentences: dict
    bonjour: list

    @property
    def app(self):
        return f"{self.name}.app"


class Signer(NamedTuple):
    """Who signs or must have signed. A signature without a certificate has no team."""

    team: Optional[str] = None
    authority: Optional[str] = None
    fingerprint: str = "-"


# The table


def refuse_repeated_keys(pairs):
    """json.loads would silently keep only the last of two equal keys."""
    keys = [key for key, _ in pairs]
    if repeated := {key for key in keys if keys.count(key) > 1}:
        raise ValueError(f"{TABLE.name} repeats {', '.join(sorted(repeated))}")
    return dict(pairs)


def read_table(text=None):
    """All modules by id. Every use checks the whole table, so a mistake can't reach a release."""
    apps = json.loads(text or TABLE.read_text(encoding="utf-8"), object_pairs_hook=refuse_repeated_keys)["apps"]
    modules, programs, identifiers = {}, set(), set()
    for app in apps:
        name, identifier = app["name"], app["identifier"]
        if not re.fullmatch(r"[A-Za-z][A-Za-z ]*", name):
            raise ValueError(f"the name {name!r} may have only letters and spaces")
        # macOS stores one answer for each identifier and may show the name and
        # sentence of any program that has it. So each identifier stands here
        # once, and all its programs share that entry.
        if identifier in identifiers:
            raise ValueError(f"two apps have the identifier {identifier}")
        identifiers.add(identifier)
        if not app["modules"]:
            raise ValueError(f"{identifier} has no modules")
        if len(app["modules"]) == 1 and identifier != f"io.cortexkit.{next(iter(app['modules']))}":
            raise ValueError(f"{identifier}: a module with its own identifier must have io.cortexkit.<module id>")
        sentences = {}
        for sentence, keys in app["sentences"].items():
            for key in keys:
                if not SENTENCE_KEY.fullmatch(key):
                    raise ValueError(f"{identifier}: {key!r} isn't a name such as NSCameraUsageDescription")
                if key in sentences:
                    raise ValueError(f"{identifier} has two sentences for {key}")
                sentences[key] = sentence
        # Apple asks an app to name the services that it offers or looks for on the network.
        bonjour = app.get("bonjour-services", [])
        if wrong := [kind for kind in bonjour if not BONJOUR_TYPE.fullmatch(kind)]:
            raise ValueError(f"{identifier}: {wrong[0]!r} isn't a Bonjour type such as _example._tcp")
        for module_id, program in app["modules"].items():
            if module_id in modules or program in programs:
                raise ValueError(f"{module_id} ({program}) stands in two apps")
            programs.add(program)
            modules[module_id] = Module(module_id, program, name, identifier, sentences, bonjour)
    # People who read a permission window don't know our internal names.
    internal = re.compile(rf"\b(?:agents?|{'|'.join(map(re.escape, [*modules, *programs]))})\b", re.IGNORECASE)
    for module in modules.values():
        for sentence in module.sentences.values():
            if found := internal.search(sentence):
                raise ValueError(f"{module.identifier}: the sentence {sentence!r} contains the internal word {found[0]!r}")
            if sentence != sentence.strip() or not sentence.endswith("."):
                raise ValueError(f"{module.identifier}: {sentence!r} isn't a sentence")
    return modules


def find_module(module_id):
    modules = read_table()
    if module_id not in modules:
        raise ValueError(f"{TABLE.name} doesn't list the module {module_id!r}; it has {', '.join(modules)}")
    return modules[module_id]


# The app


# CortexKit supports no older macOS. Compilers often write an older one into a
# program than it was ever tried on.
OLDEST_SUPPORTED = (15, 0)
# The processors that CortexKit has packages for: how a program's file names them, and
# how the names of our ZIPs do.
PROCESSORS = {0x0100000C: "arm64", 0x01000007: "x64"}


def minimum_macos(program):
    """The oldest macOS for the app: the one that the program names, or CortexKit's own limit."""
    _, named = read_program(program)
    needs = max(named, OLDEST_SUPPORTED)
    major, minor, *patch = needs
    return f"{major}.{minor}" + (f".{patch[0]}" if patch and patch[0] else "")


def processor(program):
    """The program's processor, as in the name of its ZIP."""
    return read_program(program)[0]


def read_program(program):
    """The program's processor, and the oldest macOS that it says it runs on, as numbers."""
    with open(program, "rb") as file:
        header = file.read(32)
        if len(header) == 32:
            magic, cpu, _, kind, count, size = struct.unpack("<6I", header[:24])
            # 64-bit Mach-O for one processor, executable.
            if (magic, kind) == (0xFEEDFACF, 2) and cpu in PROCESSORS:
                commands = file.read(size)
                offset = 0
                for _ in range(count):
                    if offset + 16 > len(commands):
                        break
                    command, length, first, second = struct.unpack_from("<4I", commands, offset)
                    # LC_BUILD_VERSION for macOS, or the older LC_VERSION_MIN_MACOSX.
                    version = second if (command, first) == (0x32, 1) else first if command == 0x24 else None
                    if version is not None:
                        return PROCESSORS[cpu], (version >> 16, version >> 8 & 0xFF, version & 0xFF)
                    if length < 8:
                        break
                    offset += length
    raise ValueError(f"{Path(program).name} isn't a macOS program for one processor, Apple silicon or Intel, "
                     "that names its oldest macOS")


def info_plist(module, version, minimum):
    return {
        "CFBundleIdentifier": module.identifier,
        "CFBundleName": module.name,
        "CFBundleDisplayName": module.name,
        "CFBundleExecutable": module.program,
        "CFBundlePackageType": "APPL",
        "CFBundleVersion": version,
        "CFBundleShortVersionString": version,
        "CFBundleIconFile": ICON.name,
        # The app has no window, so it must not appear in the Dock.
        "LSUIElement": True,
        "LSMinimumSystemVersion": minimum,
        **({"NSBonjourServices": module.bonjour} if module.bonjour else {}),
        **module.sentences,
    }


def assemble(module, program, version, notices, folder):
    """Write the unsigned app into an existing folder and return its path."""
    app = folder / module.app
    contents = app / "Contents"
    for part in (contents / "MacOS", contents / "Resources"):
        part.mkdir(parents=True)
    # Copying only the bytes leaves out attributes such as the download mark,
    # which would travel into the ZIP.
    shutil.copyfile(program, contents / "MacOS" / module.program)
    shutil.copyfile(ICON, contents / "Resources" / ICON.name)
    shutil.copyfile(notices, contents / "Resources" / NOTICES)
    (contents / "Info.plist").write_bytes(plistlib.dumps(info_plist(module, version, minimum_macos(program))))
    open_for_everyone(module, app)
    return app


def open_for_everyone(module, app):
    """Let other people on the Mac read and start the app, whatever this shell's umask is."""
    for path in (app, *app.rglob("*")):
        path.chmod(0o755 if path.is_dir() or path.name == module.program else 0o644)


def app_files(module):
    """Every file that a finished app may hold. Only the ticket can be missing."""
    return {
        "Contents/Info.plist",
        f"Contents/MacOS/{module.program}",
        f"Contents/Resources/{ICON.name}",
        f"Contents/Resources/{NOTICES}",
        SIGNATURE,
        TICKET,
    }


def unpack(module, archive, folder):
    """Unpack the ZIP and return the app, refusing anything that this step didn't put there."""
    allowed = {f"{module.app}/{name}" for name in app_files(module)}
    folders = {str(parent) for name in allowed for parent in PurePosixPath(name).parents}
    seen = set()
    with zipfile.ZipFile(archive) as content:
        entries = content.infolist()
        tops = {entry.filename.split("/")[0] for entry in entries}
        if tops != {module.app}:
            raise ValueError(f"the ZIP must hold {module.app} and nothing beside it, not {sorted(tops)}")
        for entry in entries:
            name, mode = entry.filename, entry.external_attr >> 16
            # 0 means that the ZIP says nothing about the kind.
            if stat.S_IFMT(mode) not in (0, stat.S_IFREG, stat.S_IFDIR):
                raise ValueError(f"{name} is a link or another special file; the app must hold only plain files")
            if name in seen:
                raise ValueError(f"{name} is in the ZIP twice")
            seen.add(name)
            # A ZIP without modes leaves them to the program that unpacks it.
            needed = 0o555 if entry.is_dir() else 0o444
            if mode and mode & needed != needed:
                raise ValueError(f"{name} can't be read by everyone")
            if entry.is_dir():
                if name.rstrip("/") not in folders:
                    raise ValueError(f"{name} doesn't belong into the app")
                continue
            if name not in allowed:
                raise ValueError(f"{name} doesn't belong into the app")
            is_program = PurePosixPath(name).name == module.program
            if is_program and mode & 0o111 != 0o111:
                raise ValueError(f"{name} isn't executable for everyone")
            target = folder / name
            target.parent.mkdir(parents=True, exist_ok=True)
            with content.open(entry) as source, open(target, "wb") as copy:
                shutil.copyfileobj(source, copy)
            target.chmod(0o755 if is_program else 0o644)
    if missing := sorted(allowed - seen - {f"{module.app}/{TICKET}"}):
        raise ValueError(f"the ZIP lacks {', '.join(missing)}")
    return folder / module.app


def check_contents(module, app, version=None, notices=None):
    """Compare the app with the table and return its version."""
    contents = app / "Contents"
    try:
        info = plistlib.loads((contents / "Info.plist").read_bytes())
    except (ExpatError, ValueError) as error:
        raise ValueError(f"Info.plist can't be read: {error}") from error
    if not isinstance(info, dict):
        raise ValueError("Info.plist isn't a dictionary")
    found = info.get("CFBundleShortVersionString")
    if not isinstance(found, str) or not VERSION.fullmatch(found):
        raise ValueError(f"Info.plist has the version {found!r}, which is not a version such as 0.1.0")
    if version and found != version:
        raise ValueError(f"the app has the version {found}, not {version}")
    expected = info_plist(module, found, minimum_macos(contents / "MacOS" / module.program))
    # In Python, True equals 1. The type tells <true/> from <integer>1</integer>.
    wrong = [
        f"{key} is {info.get(key)!r}, expected {expected.get(key)!r}"
        for key in sorted(info.keys() | expected.keys())
        if (type(info.get(key)), info.get(key)) != (type(expected.get(key)), expected.get(key))
    ]
    if wrong:
        raise ValueError("Info.plist: " + "; ".join(wrong))
    text = (contents / "Resources" / NOTICES).read_bytes()
    if not text.strip():
        raise ValueError(f"{NOTICES} is empty")
    if notices and text != notices.read_bytes():
        raise ValueError(f"{NOTICES} in the app differs from {notices}")
    if (contents / "Resources" / ICON.name).read_bytes() != ICON.read_bytes():
        raise ValueError(f"{ICON.name} isn't the icon of this step")
    return found


# Apple's tools


def need_mac():
    if sys.platform != "darwin":
        raise ValueError("signatures can only be made and checked on a Mac")


def run(*command, timeout=None):
    """Run a tool and return what it wrote. Its own words explain a failure best."""
    try:
        result = subprocess.run([*map(str, command)], capture_output=True, timeout=timeout, check=False)
    except subprocess.TimeoutExpired as error:
        raise ValueError(f"{Path(command[0]).name} didn't end within {timeout} seconds") from error
    if result.returncode:
        said = (result.stderr + result.stdout).decode(errors="replace").strip()
        raise ValueError(f"{Path(command[0]).name} {command[1]} failed ({result.returncode}): {said}")
    return result


def choose_signer(wanted):
    """The caller's Developer ID certificate. Without a wish there must be exactly one."""
    if wanted == AD_HOC:
        return Signer()
    listing = run("security", "find-identity", "-v", "-p", "codesigning").stdout.decode(errors="replace")
    identities = dict(re.findall(r'^\s*\d+\)\s+([0-9A-F]{40})\s+"([^"\n]+)"', listing, re.MULTILINE))
    usable = {mark: name for mark, name in identities.items() if name.startswith("Developer ID Application:")}
    if not usable:
        others = ", ".join(sorted(set(identities.values()))) or "nothing"
        raise ValueError(f"the keychain has no Developer ID Application certificate, only {others}")
    chosen = {mark: name for mark, name in usable.items() if not wanted or wanted == name or wanted.upper() == mark}
    if not chosen:
        raise ValueError(f"the keychain has no Developer ID Application certificate {wanted!r}")
    if len(chosen) > 1:
        raise ValueError("several Developer ID Application certificates fit; name one by its SHA-1 fingerprint")
    ((fingerprint, name),) = chosen.items()
    team = re.search(rf"\(({TEAM.pattern})\)$", name)
    if not team:
        raise ValueError(f"the certificate {name!r} names no team")
    return Signer(team[1], name, fingerprint)


def sign(app, signer, entitlements):
    # Apple's time server refuses a signature without a certificate.
    options = ["--timestamp" if signer.team else "--timestamp=none"]
    if entitlements:
        options += ["--entitlements", entitlements]
    run("codesign", "--force", "--options", "runtime", *options, "--sign", signer.fingerprint, app)


def read_entitlements(path):
    try:
        found = plistlib.loads(path.read_bytes())
    except (ExpatError, ValueError) as error:
        raise ValueError(f"{path}: the entitlements can't be read: {error}") from error
    if not isinstance(found, dict):
        raise ValueError(f"{path}: the entitlements aren't a dictionary")
    return found


def check_signature(module, app, signer, entitlements):
    verify = ["codesign", "--verify", "--strict"]
    if signer.team:
        # Anyone can write a team into a certificate of their own. This also asks
        # that Apple issued it, as a Developer ID Application certificate.
        verify += ["-R", "=anchor apple generic and certificate 1[field.1.2.840.113635.100.6.2.6] exists"
                   " and certificate leaf[field.1.2.840.113635.100.6.1.13] exists"
                   f' and certificate leaf[subject.OU] = "{signer.team}"']
    run(*verify, app)
    lines = run("codesign", "-d", "--verbose=4", app).stderr.decode(errors="replace").splitlines()
    facts = {}
    for line in lines:
        key, equals, value = line.partition("=")
        # The first authority is the certificate itself, the next ones its issuers.
        if equals:
            facts.setdefault(key, value)
    if facts.get("Identifier") != module.identifier:
        raise ValueError(f"the signature has the identifier {facts.get('Identifier')}, not {module.identifier}")
    team = facts.get("TeamIdentifier", "not set")
    if team != (signer.team or "not set"):
        raise ValueError(f"the signature has the team {team}, expected {signer.team or 'none'}")
    if signer.authority and facts.get("Authority") != signer.authority:
        raise ValueError(f"the signature is by {facts.get('Authority')}, not {signer.authority}")
    directory = next((line for line in lines if line.startswith("CodeDirectory ")), "")
    flags = re.search(r"flags=0x[0-9a-f]+\(([^)]*)\)", directory)
    if not flags or "runtime" not in flags[1].split(","):
        raise ValueError("the signature lacks the hardened runtime")
    if signer.team and "Timestamp" not in facts:
        raise ValueError("the signature lacks a timestamp")
    signed = run("codesign", "-d", "--entitlements", "-", "--xml", app).stdout
    actual = plistlib.loads(signed) if signed.strip() else {}
    # Bytes, because in Python True equals 1.
    if plistlib.dumps(actual) != plistlib.dumps(entitlements):
        raise ValueError(f"the signed entitlements are {actual}, expected {entitlements}")


def check_start(module, app, version):
    """Start the signed program: the hardened runtime can stop one whose signature is fine."""
    # A program copied out of its app is killed by macOS, so the whole app moves.
    # The other name keeps this run apart from an installed module.
    renamed = app.with_name(f"ckdev-{module.id}.app")
    app.rename(renamed)
    output = run(renamed / "Contents" / "MacOS" / module.program, "--version", timeout=300).stdout
    said = output.decode(errors="replace").strip()
    if not re.search(rf"(?<![\w.+-])v?{re.escape(version)}(?![\w.+-])", said):
        raise ValueError(f"{module.program} --version says {said!r}, not {version}")


def check_archive(module, archive, signer, entitlements, *, notarized, version=None, notices=None):
    """Check a ZIP without changing it. Without a signer only its contents are checked."""
    # macOS can take many minutes to let a new program in $TMPDIR start, but not in /tmp.
    with tempfile.TemporaryDirectory(prefix="module-app-", dir="/tmp" if sys.platform == "darwin" else None) as scratch:
        app = unpack(module, archive, Path(scratch))
        found = check_contents(module, app, version, notices)
        built_for = processor(app / "Contents" / "MacOS" / module.program)
        named = re.search(rf"-darwin-({'|'.join(PROCESSORS.values())})\.zip$", archive.name)
        if named and named[1] != built_for:
            raise ValueError(f"{archive.name} holds a program for {built_for}")
        if signer:
            check_signature(module, app, signer, entitlements)
            if notarized:
                if not (app / TICKET).exists():
                    raise ValueError("the app carries no notarization ticket")
                run("xcrun", "stapler", "validate", app)
            check_start(module, app, found)
        return found


# Building


def checksum_line(archive):
    """The same line that `shasum -a 256` writes, so that `shasum -c` accepts it."""
    digest = hashlib.sha256()
    with open(archive, "rb") as file:
        while block := file.read(1 << 20):
            digest.update(block)
    return f"{digest.hexdigest()}  {archive.name}\n"


def pack(module, app, archive):
    archive.unlink(missing_ok=True)
    # codesign writes its seal for this account alone. Without it, macOS can't check
    # the app for anybody else. The signature doesn't cover a file's mode.
    open_for_everyone(module, app)
    run("ditto", "-c", "-k", "--keepParent", app, archive)


# How notarytool and stapler say that Apple didn't answer, or answered that its own service has a fault.
UNREACHED = re.compile(r"statusCode: (nil|Optional\(5\d\d\))|NSURLErrorDomain")
PAUSES = (30, 60, 120)


def ask_apple(*command):
    """Run a tool that talks to Apple, again after a pause if Apple couldn't be reached.

    A release counts only when it was built in one go, so one second without a network would cost all of it.
    Sending the same ZIP twice is harmless. An answer from Apple is never asked for again."""
    for pause in PAUSES:
        try:
            return run(*command)
        except ValueError as error:
            if not UNREACHED.search(str(error)):
                raise
            print(f"Apple couldn't be reached, next try in {pause} seconds: {error}", file=sys.stderr, flush=True)
            time.sleep(pause)
    return run(*command)


def notarize(app, archive, credentials):
    """Have Apple check the signed ZIP and fasten Apple's ticket to the app."""
    key, key_id, issuer = credentials
    login = ("--key", key, "--key-id", key_id, "--issuer", issuer)
    answer = json.loads(ask_apple("xcrun", "notarytool", "submit", archive, *login, "--wait", "--output-format", "json").stdout)
    # notarytool also ends without an error when Apple refuses the app.
    if answer.get("status") != "Accepted":
        reasons = ask_apple("xcrun", "notarytool", "log", answer.get("id"), *login).stdout.decode(errors="replace")
        raise ValueError(f"Apple didn't accept the app ({answer.get('status')}): {reasons}")
    # A ZIP can't carry the ticket, but the app can.
    ask_apple("xcrun", "stapler", "staple", app)
    ask_apple("xcrun", "stapler", "validate", app)


@contextlib.contextmanager
def workshop(output):
    """A folder inside the output folder. It goes away in every case, and so does a new output folder on failure."""
    created = not output.exists()
    output.mkdir(parents=True, exist_ok=True)
    scratch = Path(tempfile.mkdtemp(prefix=".module-app.", dir=output))
    try:
        yield scratch
    except BaseException:
        shutil.rmtree(scratch, ignore_errors=True)
        if created:
            with contextlib.suppress(OSError):
                output.rmdir()
        raise
    shutil.rmtree(scratch)


def publish(finished, output):
    """Move all finished files to their places, or none of them."""
    placed = []
    try:
        for path in finished:
            target = output / path.name
            refuse_existing(target)
            path.rename(target)
            placed.append(target)
    except BaseException:
        for target in placed:
            shutil.rmtree(target) if target.is_dir() else target.unlink()
        raise
    return placed


def refuse_existing(path):
    if os.path.lexists(path):
        raise ValueError(f"{path} exists already and isn't overwritten")


def write_outputs(**values):
    # Set only inside a GitHub workflow step.
    if outputs := os.environ.get("GITHUB_OUTPUT"):
        with open(outputs, "a", encoding="utf-8") as file:
            file.writelines(f"{name}={value}\n" for name, value in values.items())


def build(args):
    module = find_module(args.module_id)
    if not VERSION.fullmatch(args.version):
        raise ValueError(f"{args.version!r} is not a version such as 0.1.0")
    if args.program.name != module.program:
        raise ValueError(f"{module.id}'s program is {module.program}, not {args.program.name}")
    minimum_macos(args.program)
    if not args.notices.read_bytes().strip():
        raise ValueError(f"{args.notices} is empty")
    asset = args.asset_name or module.program
    if not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._-]*", asset):
        raise ValueError(f"{asset!r} can't be the name of a release file")
    entitlements = read_entitlements(args.entitlements) if args.entitlements else {}
    credentials = (args.api_key_path, args.api_key_id, args.api_issuer_id)
    if any(credentials) and not all(credentials):
        raise ValueError("notarization needs all three: the key's path, the key's id and the issuer's id")
    if any(credentials):
        if args.identity == AD_HOC:
            raise ValueError("Apple notarizes only an app that is signed with a Developer ID")
        with open(args.api_key_path, "rb"):
            pass
    archive_name = f"{asset}-darwin-{processor(args.program)}.zip"
    for name in (module.app, archive_name, f"{archive_name}.sha256"):
        refuse_existing(args.output / name)
    need_mac()
    signer = choose_signer(args.identity)
    expected = {"version": args.version, "notices": args.notices}
    with workshop(args.output) as scratch:
        app = assemble(module, args.program, args.version, args.notices, scratch)
        sign(app, signer, args.entitlements)
        archive = scratch / archive_name
        pack(module, app, archive)
        check_archive(module, archive, signer, entitlements, notarized=False, **expected)
        if any(credentials):
            notarize(app, archive, credentials)
            pack(module, app, archive)
            check_archive(module, archive, signer, entitlements, notarized=True, **expected)
        checksum = scratch / f"{archive_name}.sha256"
        checksum.write_text(checksum_line(archive), encoding="ascii")
        app, archive, checksum = publish((app, archive, checksum), args.output)
    notarized = str(any(credentials)).lower()
    write_outputs(app=app, archive=archive, checksum=checksum, notarized=notarized)
    print(f"Built {app} and {archive}, signed by {signer.authority or 'nobody (ad hoc)'}")
    if notarized == "false":
        print("Stopped after the signed ZIP: no App Store Connect credentials were given, so it isn't notarized.")


def check(args):
    module = find_module(args.module_id)
    signer = None
    if not args.contents_only:
        if args.team_id != AD_HOC and not TEAM.fullmatch(args.team_id):
            raise ValueError(f"the team must be Apple's ten letters and digits or {AD_HOC}, not {args.team_id!r}")
        need_mac()
        signer = Signer() if args.team_id == AD_HOC else Signer(args.team_id)
    entitlements = read_entitlements(args.entitlements) if args.entitlements else {}
    checksum = args.archive.with_name(f"{args.archive.name}.sha256")
    if checksum.exists() and checksum.read_text(encoding="utf-8") != checksum_line(args.archive):
        raise ValueError(f"{checksum} doesn't fit the ZIP")
    notarized = bool(signer and signer.team) and args.notarized == "true"
    version = check_archive(module, args.archive, signer, entitlements,
                            notarized=notarized, version=args.version, notices=args.notices)
    print(f"{args.archive} holds {module.app} {version} ({module.program}) as {TABLE.name} describes it")
    if not signer:
        print("The signature wasn't checked. That needs a Mac.")
    elif not notarized:
        print("The notarization wasn't checked.")
    if not checksum.exists():
        print(f"There is no {checksum.name} beside the ZIP, so the checksum wasn't compared.")


def optional_path(value):
    return Path(value) if value else None


def main(arguments=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    modes = parser.add_subparsers(dest="mode", required=True)
    building = modes.add_parser("build", help="make, sign and pack the app")
    checking = modes.add_parser("check", help="check a finished ZIP without changing it")
    for mode in (building, checking):
        mode.add_argument("--module-id", required=True, help="such as striatum")
        mode.add_argument("--entitlements", type=optional_path, help="property list with exactly the app's entitlements")
    building.add_argument("--program", type=Path, required=True)
    building.add_argument("--version", required=True)
    building.add_argument("--notices", type=Path, required=True, help=f"the program's {NOTICES}")
    building.add_argument("--output", type=Path, required=True, help="folder for the app, the ZIP and its checksum")
    building.add_argument("--asset-name", default="", help="start of the ZIP's name; default: the program's name")
    building.add_argument("--identity", default="",
                          help=f"name or SHA-1 fingerprint of a Developer ID Application certificate, or {AD_HOC}; "
                          "default: the only one in the keychain")
    building.add_argument("--api-key-path", default="", help="App Store Connect key; without it nothing is notarized")
    building.add_argument("--api-key-id", default="")
    building.add_argument("--api-issuer-id", default="")
    checking.add_argument("--archive", type=Path, required=True, help="the finished ZIP")
    checking.add_argument("--version", default="", help="expected version; default: the one that the app names")
    checking.add_argument("--notices", type=optional_path, help="compare the notices with this file")
    checking.add_argument("--team-id", default="", help=f"team that must have signed, or {AD_HOC}")
    checking.add_argument("--notarized", choices=("true", "false"), default="true",
                          help="false for a rehearsal that Apple hasn't seen")
    checking.add_argument("--contents-only", action="store_true",
                          help="skip the signature, for computers without macOS")
    args = parser.parse_args(arguments)

    def stop(*_):
        raise SystemExit("module app: stopped")

    # A canceled workflow sends this signal. The default would leave half-made files behind.
    signal.signal(signal.SIGTERM, stop)
    try:
        {"build": build, "check": check}[args.mode](args)
    except KeyError as error:
        sys.exit(f"module app: {TABLE.name} lacks the field {error}")
    # RuntimeError and NotImplementedError are zipfile's words for an encrypted or unusual ZIP.
    except (OSError, ValueError, RuntimeError, zipfile.BadZipFile) as error:
        sys.exit(f"module app: {error}")


if __name__ == "__main__":
    main()
