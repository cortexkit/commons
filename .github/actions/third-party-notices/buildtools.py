"""Name the code that a linker or compiler adds to a program without a Cargo dependency."""

import hashlib
import os
import re
import shutil
import subprocess
import sys
from pathlib import Path

from common import Component, NoticesError, public_build_note, text_file


LLVM = "Apache-2.0 WITH LLVM-exception"
LGPL = "LGPL-2.1-or-later"
# COPYING.LIB of glibc 2.41. The Zig distribution has no copy of the LGPL.
LGPL_FILE = Path(__file__).resolve().parent / "LGPL-2.1.txt"
LGPL_SHA256 = "dc626520dcd53a22f727af3ee42c770e56c97a64fe3adb063799d8ab032fe551"
# This one start-up file has no permission to distribute linked programs without
# conditions. It is byte-identical in Zig 0.15.2 and 0.16.0.
ARM_START = "libc/glibc/sysdeps/aarch64/start-2.33.S"
ARM_START_SHA256 = "32a1e8179cba14fdaa319e494a303f54dffbbc66c8637088fc40679bf289bbef"
MSVC_TARGET = re.compile(r"[a-z0-9_]+-pc-windows-msvc")
GNU_TARGET = re.compile(r"(x86_64|aarch64)-unknown-linux-gnu")

MICROSOFT_TEXT = """\
The program file contains parts of Microsoft's C and C++ runtime libraries.
Microsoft's build tools linked them in. These parts belong to Microsoft and are
not open source.

Microsoft's terms for distributing such code inside a program are in the
"Distributable Code" section of the Visual Studio license terms, in the lists of
distributable files for Visual Studio, and in the lists of distributable files
for the Windows SDK, which name the static Universal C Runtime libraries:

https://visualstudio.microsoft.com/license-terms/
https://learn.microsoft.com/en-us/visualstudio/releases/2022/redistribution
https://learn.microsoft.com/en-us/visualstudio/releases/2026/redistribution
https://learn.microsoft.com/en-us/legal/windows-sdk/redist
"""


def microsoft_runtime():
    return Component(
        name="Microsoft C and C++ runtime libraries", version="",
        license="Microsoft Software License Terms, not open source",
        source="https://visualstudio.microsoft.com/license-terms/", text=MICROSOFT_TEXT,
    )


def split_target(target):
    """Split cargo-zigbuild's target notation, which can end in a glibc version."""
    match = re.fullmatch(r"(.+-linux-gnu)\.(\d+)\.(\d+)", target)
    return (match[1], (int(match[2]), int(match[3]))) if match else (target, None)


def zig_command():
    """Find Zig in the same places as cargo-zigbuild."""
    configured = os.environ.get("CARGO_ZIGBUILD_ZIG_PATH")
    if configured:
        return [configured]
    found = shutil.which("zig")
    return [found] if found else [sys.executable, "-m", "ziglang"]


def zig_distribution():
    """Return the version and library directory of the installed Zig."""
    zig = zig_command()
    try:
        version = subprocess.run([*zig, "version"], capture_output=True, encoding="utf-8", check=True).stdout.strip()
        environment = subprocess.run([*zig, "env"], capture_output=True, encoding="utf-8", check=True).stdout
    except (OSError, subprocess.CalledProcessError) as error:
        raise NoticesError("linker zig needs the Zig that did the build on PATH, for its version and "
                           f"license files: {' '.join(zig)} failed") from error
    # `zig env` prints JSON up to 0.15 and Zig's own notation after that. The
    # directory can be relative to the current one.
    match = re.search(r'"?lib_dir"?\s*[:=]\s*"((?:[^"\\]|\\.)*)"', environment)
    if not version or not match:
        raise NoticesError("cannot read the version and library directory from zig version and zig env")
    library = Path(match[1].replace("\\\\", "\\")).resolve()
    return version, library


def zig_license(library):
    # Next to lib/ in the official archive and the PyPI package, one level
    # higher in packages that install the library as lib/zig.
    for directory in (library.parent, library.parent.parent):
        if (directory / "LICENSE").is_file():
            return text_file(directory / "LICENSE")
    raise NoticesError(f"the Zig distribution at {library.parent} has no LICENSE file")


def zig_components(target, glibc, program, repository):
    if not GNU_TARGET.fullmatch(target):
        raise NoticesError(f"linker zig is only checked for x86_64 and aarch64 *-unknown-linux-gnu, not {target}")
    version, library = zig_distribution()
    shipped = f"as shipped in Zig {version}"
    tree = f"https://codeberg.org/ziglang/zig/src/tag/{version}/lib"
    unwind = text_file(library / "libunwind/LICENSE.TXT")
    components = [
        Component("LLVM libunwind", shipped, LLVM, f"{tree}/libunwind", unwind),
        Component("LLVM libc++", shipped, LLVM, f"{tree}/libcxx", text_file(library / "libcxx/LICENSE.TXT")),
        Component("LLVM libc++abi", shipped, LLVM, f"{tree}/libcxxabi", text_file(library / "libcxxabi/LICENSE.TXT")),
        Component("Zig compiler-rt", version, "MIT", f"{tree}/compiler_rt", zig_license(library)),
        Component("LLVM compiler-rt code in Zig compiler-rt", version, LLVM, f"{tree}/compiler_rt", unwind,
                  notes=("Zig has no separate license file for this code. "
                         "The LLVM license from its libunwind directory is shown.",)),
        Component("musl math code in Zig compiler-rt", version, "MIT", f"{tree}/compiler_rt",
                  text_file(library / "libc/musl/COPYRIGHT")),
    ]
    # Zig picks this file for glibc 2.33 and older. If the version is unknown, list it.
    if target.startswith("aarch64-") and (glibc is None or glibc <= (2, 33)):
        components.append(arm_start(version, library, tree, program, repository))
    return components


def arm_start(version, library, tree, program, repository):
    if not repository:
        raise NoticesError("the program contains glibc's start-2.33.S under the LGPL, so the notices must link to the "
                           "program's public source; add repository to its Cargo.toml or set the repository input")
    path = library / ARM_START
    data = text_file(path)
    if hashlib.sha256(path.read_bytes()).hexdigest() != ARM_START_SHA256:
        raise NoticesError(f"{path} is not the reviewed version of this file; its license needs a new review")
    license_bytes = LGPL_FILE.read_bytes()
    if hashlib.sha256(license_bytes).hexdigest() != LGPL_SHA256:
        raise NoticesError(f"SHA-256 mismatch for bundled {LGPL_FILE.name}")
    owner = re.search(r"Copyright \(C\)[^\n]*", data)[0].strip()
    return Component(
        "glibc start-2.33.S (sysdeps/aarch64)", f"glibc 2.33, as shipped in Zig {version}", LGPL,
        f"{tree}/{ARM_START}", license_bytes.decode("utf-8"), file="start-2.33.S",
        notes=(owner, public_build_note(program, repository, "this file")),
    )


def has_unlisted_unwinder(data):
    """Tell whether a dynamic Linux program made with Rust contains LLVM's unwinder.

    The normal linker makes such a program load libgcc_s. The messages and the
    names of needed libraries stay in a stripped program.
    """
    return (data.startswith(b"\x7fELF") and b"libunwind: " in data and b"/rustc/" in data
            and b"libc.so.6\0" in data and b"libgcc_s.so.1\0" not in data)
