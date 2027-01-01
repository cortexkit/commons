# Third-party notices for releases

Run this action before you package your program. It writes one
`THIRD-PARTY-NOTICES.md` that names what other people wrote in your download:
Cargo dependencies, code inside CortexKit crates, C code that crates compile,
code that the build tools link in, and the parts you list yourself. Run it again
in `check` mode on the finished ZIP before you publish. Check mode generates
fresh notices and compares the bytes in the ZIP.

Its rule: naming too much is fine, naming too little isn't, and an unknown
license stops the release.

- [What you get without doing anything](#what-you-get-without-doing-anything)
- [Set up a program](#set-up-a-program)
- [Set up a crate that contains other people's work](#set-up-a-crate-that-contains-other-peoples-work)
- [Inputs](#inputs)
- [What build tools link in](#what-build-tools-link-in)
- [Fix a failure](#fix-a-failure)

## What you get without doing anything

A program owner doesn't have to list:

- **Cargo dependencies** and the Rust standard library.
- **Other people's work inside CortexKit crates.** `cortexkit-tokens`, for
  example, names Oh My Pi and each vocabulary that your features turn on.
- **C and assembler code that known crates compile**, such as SQLite, Zstandard,
  liblzma, Oniguruma, QuickJS, jemalloc, OpenSSL, D-Bus and FreeType. The version
  and text come from the crate's package. [bundled.toml](bundled.toml) is the
  list. A crate with C code that isn't in it gives a warning with its name. Read
  these warnings: the step can't know what such a crate leaves out.
- **Microsoft's C runtime** in `*-pc-windows-msvc` programs.
- **Zig's libraries**, if you set `linker: zig`.

You list everything else: fonts, icons, embedded servers, JavaScript bundles, and
files that a build script downloads.

## Set up a program

1. Add `licenses/components.json` at the root of your repository. Use `[]` if you
   have nothing to list. Otherwise add one entry for each part. Put its full
   license text, with copyright and notices, under `licenses/`.

   ```json
   [
     {
       "name": "Example Font",
       "version": "1.2.3",
       "license": "OFL-1.1",
       "source": "https://example.org/font/releases/1.2.3",
       "text_file": "example-font.txt"
     }
   ]
   ```

   | Field | Meaning |
   |---|---|
   | `name`, `version` | What it is |
   | `license` | An SPDX identifier from [about.toml](about.toml), or one of the pinned licenses below |
   | `source` | Link to this version. For MPL-2.0, link to its exact source code |
   | `text_file` | License text, relative to `licenses/` |
   | `declared_at` | Optional. If the source has no license file: link to the page that names the license. Use the standard text; the notices say so |
   | `attribution` | Only for CC-BY-4.0: name the authors and say what you changed |
   | `feature` | Optional, only for crates: list the part only if this Cargo feature is enabled |
   | `file`, `public_source` | Only for [a single file under the LGPL](#a-single-file-under-the-lgpl) |
   | `rebuild`, `public_source` | Only for [a library under the LGPL](#a-library-under-the-lgpl) |

   For OFL-1.1, the text must include the font's own copyright line.

2. Add the two steps to your release workflow. Check out the repository and set up
   Rust first. Commit `Cargo.lock`. Use the same inputs in both steps, the same
   Rust toolchain for the build and both steps, and the options of your build.
   The target is that of the program, not of the runner. Pin the action to a
   reviewed commit SHA.

   ```yaml
   - name: Generate third-party notices
     uses: cortexkit/commons/.github/actions/third-party-notices@<commit>
     with:
       manifest-paths: |
         crates/example-app/Cargo.toml
         crates/example-worker/Cargo.toml
       target: x86_64-unknown-linux-gnu
       features: release-ui
       program-name: Example
       output: staging/THIRD-PARTY-NOTICES.md
   ```

   Put `staging/THIRD-PARTY-NOTICES.md` at the root of the ZIP with that exact
   name. For a macOS app, put it in `Example.app/Contents/Resources/` before
   signing and packaging. Don't edit the file.

   After packaging and before any upload:

   ```yaml
   - name: Check third-party notices in the release ZIP
     uses: cortexkit/commons/.github/actions/third-party-notices@<commit>
     with:
       mode: check
       manifest-paths: |
         crates/example-app/Cargo.toml
         crates/example-worker/Cargo.toml
       target: x86_64-unknown-linux-gnu
       features: release-ui
       program-name: Example
       archive: dist/example.zip
   ```

**Your program's own license** comes first in the notices, because a download is a
copy that must contain it. The step takes `LICENSE` at the root of your repository
and stops if there is none. If your files have other names, list them in
`own-license`, one per line; with several, people may choose one. Set it to `none`
if the program has no open-source license.

An iPhone app or another result that isn't a ZIP needs only the first step.
`generate` writes to any path and works for `aarch64-apple-ios`.

**Several programs in one repository** can each have a list. Set `components` to
its path relative to `licenses/`, such as `components/worker.json`. `text_file`
stays relative to `licenses/`.

**A program without Rust code** leaves out `manifest-paths`. The notices then
contain only the components list, which must not be empty.

**A fork in your workspace** is treated as your own code. Keep forks out of your
workspace members, as a `[patch]` or Git dependency with their original name,
license and repository. Otherwise list them in `components.json`.

### A single file under the LGPL

The LGPL isn't accepted for a crate, and for a library only
[with instructions](#a-library-under-the-lgpl). You can list one file under
LGPL-2.1-or-later, such as a protocol description that your build generates code
from. Set `file` to its name and `public_source` to your program's public
repository. The text must be the full LGPL.

```json
{
  "name": "KDE blur protocol",
  "version": "1.2.3",
  "license": "LGPL-2.1-or-later",
  "source": "https://example.org/kde/blur.xml",
  "text_file": "lgpl-2.1.txt",
  "file": "blur.xml",
  "public_source": "https://github.com/cortexkit/example"
}
```

The notices then say that the complete source and build steps of the program are
public, so anyone can rebuild it with a changed version of the file. **Don't
release a program with such an entry while its repository is private.** The step
can't check that. The same goes for aarch64 Linux programs linked by Zig, which
contain [one such file](#what-build-tools-link-in).

### A library under the LGPL

A program that contains a whole library under the LGPL must let people use it with
their own changed copy of that library. Linking it into the program is allowed if you
tell them how. First ask the owner of the product. Then list the library with its
license, LGPL-2.0-or-later or LGPL-2.1-or-later, and two more fields:

```json
{
  "name": "TinyCC",
  "version": "05f0fafaa3be",
  "license": "LGPL-2.0-or-later",
  "source": "https://github.com/example/tinycc/tree/05f0fafaa3be",
  "text_file": "texts/tinycc.txt",
  "public_source": "https://github.com/cortexkit/example",
  "rebuild": "notes/lgpl.txt"
}
```

`rebuild` is a text file that you write. It says where the exact source of the library
is, including your changes to it, and how to build the program with another copy. It
must contain both links, `source` and `public_source`. Several libraries can share one
file; the notices show it once. **Follow the steps yourself before a release, and don't
release the program while its repository is private.** The step can't check either.

## Set up a crate that contains other people's work

Programs leave CortexKit crates out of the crate list. So a CortexKit crate with
copied code, data or vocabularies must say what it contains:

1. Add `licenses/components.json` in the crate's own directory, next to its
   `Cargo.toml`. It has the same format as a program's list.
2. Put the license texts into the same `licenses/` directory.
3. If a part is only built with one Cargo feature, name the feature in `feature`.
4. Make sure the files are published. If `Cargo.toml` has `include`, add
   `"licenses/*"`. Check with `cargo package --list`.
5. Release a new version. Programs get the entries with their next update.

A crate with files such as `NOTICE.md`, `THIRD-PARTY-NOTICES.md`, `LICENSES/`,
`LICENSE-something` or `data/LICENSE.*` but no `licenses/components.json` stops
every program that uses it. Its own `LICENSE`, `LICENSE-MIT` and `LICENSE-APACHE`
are fine, and so are files in test directories. If none of the work reaches a
program, use `[]`.

The step reads enabled features from `cargo metadata`, which combines what all
kinds of dependencies ask for. So it can name a part that your build leaves out,
but not the other way around.

If two crates list the same name and version with the same license and text, it
appears once. If license or text differ, the step refuses and names both crates.

**Forks.** A fork keeps its original name, authors, license and repository. Then
it is listed like any other crate. A renamed fork is listed too if its authors or
the copyright holders in its license are all outside CortexKit.

## Inputs

| Input | Meaning | Default |
|---|---|---|
| `mode` | `generate` or `check` | `generate` |
| `manifest-paths` | `Cargo.toml` paths, one per line. Leave it out for a program without Rust | none |
| `target` | Rust target of the program. It can end in a glibc version, as for cargo-zigbuild: `aarch64-unknown-linux-gnu.2.28` | required |
| `features`, `no-default-features` | Cargo features of the build | Cargo's defaults |
| `program-name` | Name shown in the notices | required |
| `components` | Components list, relative to `licenses/` | `components.json` |
| `linker` | `zig` if Zig linked the program. The Zig that did the build must be on `PATH` in both steps | none |
| `repository` | Public repository of the program. Needed only if its `Cargo.toml` names none and an entry needs it | from `Cargo.toml` |
| `msvc-runtime` | `dynamic` for a `*-pc-windows-msvc` program built without `+crt-static` | `static` with Rust code |
| `own-license` | License files of your program, relative to the repository root, one per line; or `none` | `LICENSE` |
| `programs-with-own-notices` | For `check`: finished programs in the ZIP that another release built, one per line as `program=notices`, both as paths in the ZIP. See [below](#a-finished-program-from-another-release) | none |
| `output` | Path to write | `THIRD-PARTY-NOTICES.md` |
| `archive` | Finished ZIP for `check` | none |
| `notices`, `notices-sha256` | For `check`: the file that `generate` wrote earlier in the same run, and that step's `sha256` output. See [below](#check-without-generating-again) | none |

Separate features with spaces or commas. A feature written as `package/feature`
goes only to manifests that build that package. Cargo's `dependency/feature`
syntax also works. A qualified feature that applies to no manifest is an error.
Features without a prefix still go to every manifest.

### A finished program from another release

A ZIP can also contain a program that its own release has already built and
checked, such as an installer that brings the `ck` program along. This build
can't name the parts of that program. Take its notices file from the same
release, put it into the ZIP under another name than `THIRD-PARTY-NOTICES.md`,
and name both in the check step:

```yaml
programs-with-own-notices: |
  resources/ck=resources/ck-THIRD-PARTY-NOTICES.md
```

The check then leaves that one program out of its search for LLVM's unwinder. It
refuses the ZIP if one of the two files is missing, if the second isn't a notices
file of this step, or if the program contains the unwinder and the file doesn't
name it. It can't tell whether the two files belong together: verify both
against the release that they come from before you package them.

### Check without generating again

To generate the notices of a large program takes minutes, and a job that packs
several ZIPs pays them for each check. In the same job you can hand the finished
file on:

```yaml
- name: Generate third-party notices
  id: notices
  uses: cortexkit/commons/.github/actions/third-party-notices@<commit>
  with:
    # as above

- name: Check third-party notices in the release ZIP
  uses: cortexkit/commons/.github/actions/third-party-notices@<commit>
  with:
    mode: check
    # the same inputs as above, and:
    notices: staging/THIRD-PARTY-NOTICES.md
    notices-sha256: ${{ steps.notices.outputs.sha256 }}
    archive: dist/example.zip
```

Everything else about the ZIP is checked as always. The checksum comes from the
step that generated the file, so a file from an earlier run can't pass. What this
check can't notice any more is a `Cargo.lock` that changed between the two steps:
leave the two inputs out if something in between can change it.

### Run locally

The script has the same options, with `--` in front. Run it from the root of the
program's repository. It needs Python 3.11 or newer and Cargo.

```sh
python3 path/to/notices.py generate --manifest-paths Cargo.toml --target x86_64-unknown-linux-gnu --program-name Example
python3 path/to/notices.py check --manifest-paths Cargo.toml --target x86_64-unknown-linux-gnu --program-name Example --archive dist/example.zip
```

It downloads the pinned cargo-about 0.9.3 for Linux x64 and arm64, macOS arm64, or
Windows x64 and arm64. Within one GitHub job, all runs share the download. Each
run verifies the archive again. Outside GitHub nothing is kept.

## Which text goes in the notices?

The report uses files in the package that match the accepted license chosen by
cargo-about. For a dual-licensed crate it prints only the chosen license.

- **`AND` expressions:** every license needs its text in the package, in a
  clarification or in `bundled.toml`. Otherwise the step refuses and names it.
- **Further license files** in the package, such as those of bundled code in
  subdirectories, are printed too. Program source files don't count as license
  files because of their name, and test directories are skipped.
- **No match:** if a package has license files but none matches, all of them are
  printed under the crate's declared license. The log names the crate and files.
- **No license file:** the report prints the standard text and credits the authors
  in Cargo metadata, or links to the project. The log names these crates. For a
  crate from Git, the step first looks for license files further up in its
  repository.

Some licenses are accepted only for a component, not for a crate, and only with one
exact text, pinned by checksum. Any other text or `LicenseRef-` is refused.

| License | Text file |
|---|---|
| `APAFML`, for Adobe's width tables of the 14 standard PDF fonts | [APAFML.txt](https://spdx.org/licenses/APAFML.txt) |
| `CC-BY-4.0`, for data such as recordings | [legalcode.txt](https://creativecommons.org/licenses/by/4.0/legalcode.txt). The entry also needs `attribution` |
| `GPL-3.0-or-later WITH GCC-exception-3.1`, for GCC's runtime libraries | [COPYING.RUNTIME](https://github.com/gcc-mirror/gcc/blob/releases/gcc-14.2.0/COPYING.RUNTIME) |
| `LicenseRef-Dijkstra-Sqrt-Public-Domain` | [common_audio/third_party/spl_sqrt_floor/LICENSE](https://webrtc.googlesource.com/src/+/95554e4a0c5c343fdc989387d9d0ce18e2a2294b/common_audio/third_party/spl_sqrt_floor/LICENSE) in WebRTC |
| `LicenseRef-Kimi-K2-Modified-MIT` | `data/LICENSE.kimi` in `cortexkit-tokens` |
| `LicenseRef-NVIDIA-CUDA-Toolkit-EULA`, NVIDIA's own terms for the parts of the CUDA Toolkit in a program. Not an open-source license | `LICENSE` in NVIDIA's [libnvvm 13.2.78 archive](https://developer.download.nvidia.com/compute/cuda/redist/libnvvm/windows-x86_64/libnvvm-windows-x86_64-13.2.78-archive.zip) |
| `LicenseRef-Ooura-FFT` | [common_audio/third_party/ooura/LICENSE](https://webrtc.googlesource.com/src/+/95554e4a0c5c343fdc989387d9d0ce18e2a2294b/common_audio/third_party/ooura/LICENSE) in WebRTC |
| `LicenseRef-PFFFT-FFTPACK` | [pffft/LICENSE](https://chromium.googlesource.com/chromium/src/third_party/+/8a83e63525b495aa7f35648a3b4b676279deb864/pffft/LICENSE) in Chromium, used by WebRTC |
| `LicenseRef-SpanDSP-G711-Public-Domain` | [modules/third_party/g711/LICENSE](https://webrtc.googlesource.com/src/+/95554e4a0c5c343fdc989387d9d0ce18e2a2294b/modules/third_party/g711/LICENSE) in WebRTC |
| `LicenseRef-SpanDSP-G722-Public-Domain-CMU` | [modules/third_party/g722/LICENSE](https://webrtc.googlesource.com/src/+/95554e4a0c5c343fdc989387d9d0ce18e2a2294b/modules/third_party/g722/LICENSE) in WebRTC |
| `LicenseRef-XZ-Utils-Public-Domain` | `COPYING` in the `liblzma-sys` package |

The Rust standard library section uses the active toolchain's
`share/doc/rust/COPYRIGHT-library.html` and never uses the network.
The toolchain generator can omit the optional `std/backtrace` dependencies, so
for non-MSVC targets the step fills those gaps from the checksummed crate
packages pinned in [std-backtrace.toml](std-backtrace.toml) and skips entries
already present. The versions come from `library/Cargo.lock` in `rust-src`, which
the action installs with `rustup`. When you run `notices.py` yourself, install it
with `rustup component add rust-src`; only Rust 1.99.0 and 1.100.0 also work
without it. A crate version that `std-backtrace.toml` doesn't list stops the
release rather than guessing.

### Clarify a crate's license text

`licenses/about-clarify.toml` is optional. It can't allow a new license or change
the license a crate declares.

To point to a file in the package that automatic matching misses, pin its
checksum:

```toml
[example-crate.clarify]
license = "MIT"

[[example-crate.clarify.files]]
path = "LICENSE"
checksum = "<SHA-256 of the file>"
```

For an expression with several licenses, set `license` on each file. `files`
paths start at the crate root. `git` paths start at the root of the GitHub or
GitLab repository and use the exact source commit. If Cargo doesn't record one,
add a full hash as `override-git-commit`. If you pin a section with `start` and
`end`, the report still carries the whole file.

Full-file `git` texts (without `start` or `end`) can also be kept beside this action
in [`texts/`](texts/) as `<SHA-256>.txt`; the step then reads them from there without
the network and stops if a stored copy doesn't match that checksum. To add missing
texts from a program's `licenses/about-clarify.toml`, run
`python3 <commons>/.github/actions/third-party-notices/texts.py licenses/about-clarify.toml`
from that program's checkout, where `<commons>` is a checkout of
[cortexkit/commons](https://github.com/cortexkit/commons). It reads Cargo metadata in
the program's checkout to find each crate's commit. Commit `texts/` in that
`cortexkit/commons` checkout and update the action commit pinned in the release workflow.

If the package has no such file, keep a copy under `licenses/` and say where it
comes from. One copy can serve many crates:

```toml
[[text]]
file = "wasmtime.txt"
checksum = "<SHA-256 of the file>"
license = "Apache-2.0 WITH LLVM-exception"
repository = "https://github.com/bytecodealliance/wasmtime"
commit = "<full commit hash>"
path = "LICENSE"
crates = ["cranelift-assembler-x64", "pulley-interpreter", "pulley-macros"]
```

The notices print the source. The step reads this file itself and never passes it
to cargo-about.

## What build tools link in

| Program | Linked in | In the notices | How we know |
|---|---|---|---|
| Linux gnu, x86_64 and aarch64, linked by Zig | LLVM's libunwind and Zig's compiler-rt, which includes code ported from LLVM and musl. With C++ code also libc++ and libc++abi | All of them, always, with `linker: zig`. The texts come from the installed Zig | Read cargo-zigbuild 0.23.4: `linker_args.rs` replaces `-lgcc_s` with `-lunwind`. Built Rust programs with Zig 0.15.2 and 0.16.0: `_Unwind_*` and `__unw_*` are defined in the program and libgcc_s isn't needed. Built a C++ program with Zig 0.16.0 |
| Linux gnu, x86_64, normal linker | No unwinder: the program loads `libgcc_s.so.1`. Start-up code of GCC and glibc | Nothing. GCC's `crtstuff.c` and `libgcc2.c` are under the GPL with the GCC Runtime Library Exception (read in the headers of GCC 14, not the exception's text) | Built with GCC 14, glibc 2.41, LLD and GNU ld. aarch64 with the normal linker isn't checked |
| macOS arm64 | Nothing found | Nothing | Built with Rust 1.99: `_Unwind_*` is undefined and the program loads only `libSystem` |
| Windows MSVC, `+crt-static` | Parts of Microsoft's C runtime | One fixed entry with links to Microsoft's terms | Rust's `libc` crate links `libcmt` with `crt-static`. Read in Microsoft's documentation only: static linking uses `libcmt`, `libvcruntime` and `libucrt` |
| Windows MSVC, `msvc-runtime: dynamic` | Not the runtime | Nothing | Read in Microsoft's documentation only: such a program loads `vcruntime` and `ucrtbase` DLLs |

If your build links GCC's libraries statically, as with `-static-libstdc++` or
`-static-libgcc`, list libstdc++ and libgcc yourself. The step doesn't notice it.

The step can't tell before packaging whether a program has C++ code, so it always
lists libc++ and libc++abi with `linker: zig`. In `check` mode it refuses a Linux
gnu ZIP with a Rust program that contains LLVM's libunwind if `linker` is missing.
It looks for libunwind's messages, which stay in a stripped program, and for a
missing `libgcc_s`. Other files, such as programs without Rust code, aren't tested.

For Windows the input decides, not the program's import table: notices are
generated before the program is packaged.

### glibc start-up code

Zig compiles these files from glibc into a program. They are under
LGPL-2.1-or-later. We read each header in Zig 0.15.2 and 0.16.0.

| File | Permission to distribute linked programs without conditions | In the notices |
|---|---|---|
| `sysdeps/x86_64/start.S`, `start-2.33.S` | Yes | Nothing needed |
| `sysdeps/aarch64/start.S` (glibc 2.34 and newer) | Yes | Nothing needed |
| `sysdeps/aarch64/start-2.33.S` (glibc 2.33 and older) | **No** | Listed with the LGPL, its source, and the sentence that the program's source is public. Listed too if `target` has no glibc version |
| `csu/abi-note.S`, `csu/elf-init-2.33.c` | Yes | Nothing needed |
| `libc_nonshared`: `atexit.c`, `at_quick_exit.c`, `pthread_atfork.c`, `stack_chk_fail_local.c`, `io/*-2.32.c` | Yes | Nothing needed |
| `csu/init.c` | **No** | Not in the program, see below |
| `csu/static-reloc.c` (not used by Zig) | **No** | Not in the program, see below |
| `crti.S`, `crtn.S` (not used by Zig; read in glibc 2.39 and 2.41) | Yes | Nothing needed |

`csu/init.c` and `csu/static-reloc.c` have the plain LGPL header. They aren't in
the program because the linker drops them (`--gc-sections`, which Rust sets). We
checked the symbol tables of unstripped builds: x86_64 and aarch64 with Zig
0.16.0, and x86_64 with LLD and GNU ld. Not checked: aarch64 linked natively with
GNU ld, and C programs built without `--gc-sections`. A program linked without
`--gc-sections` needs its own entry in `components.json`.

## Crates that cargo-about leaves out

cargo-about 0.9.3 drops a crate, and everything below it, if another crate
declares it as an optional dependency for several targets with different versions.
`keyring` 3.6.3 does this with `security-framework`, so macOS programs lost it.
We also saw it drop `foldhash` below `serde_json` and don't know why.

The step therefore compares cargo-about's list with `cargo tree` for the same
target and features. It skips workspace members in this comparison, but still
checks the third-party crates they bring into the shipped programs.

The second run reads only the missing crates. It uses exact registry versions
and Git revisions, and paths only for local crates. It uses a copy of the
original `Cargo.lock` and refuses if it cannot recover the exact crates needed.
Once a newer cargo-about lists them, `read_missing` in `notices.py` can go.
Keep the comparison.

## Fix a failure

- **Missing components or text:** Add `licenses/components.json` and the named
  UTF-8 text files. Check paths and capitalization.
- **A CortexKit crate has notices but no list:** Update the crate if a newer
  version ships `licenses/components.json`. Otherwise its owner
  [adds one](#set-up-a-crate-that-contains-other-peoples-work).
- **Two crates list different licenses or texts:** Update both crates to versions
  that agree.
- **Unaccepted license:** Use a dependency version with an accepted license, or
  replace the dependency. For an SPDX `OR` expression, the generator can choose an
  accepted alternative. Clarifications don't change this policy.
- **No text for a license, or LLVM exception text missing:** Add a checksummed
  copy with `[[text]]`. For the LLVM exception it must contain both the Apache
  license and the full exception.
- **A crate lists or bundles code that the table doesn't know:** Check the crate's
  C sources. List what its license text doesn't cover in `components.json`, and
  propose an entry for `bundled.toml`.
- **The ZIP contains LLVM's libunwind:** Set `linker: zig` in both steps. If the
  program comes finished from another release, name it in
  [`programs-with-own-notices`](#a-finished-program-from-another-release).
- **Missing or unreadable Rust copyright file:** Use the same complete Rust
  toolchain for the build and both steps. It must supply
  `share/doc/rust/COPYRIGHT-library.html` and the referenced license texts under
  the sysroot reported by `rustc --print sysroot`.
- **MPL source unavailable:** Use a published crates.io version or a GitHub or
  GitLab source whose exact commit can be linked. Check that the source is
  available to recipients of the release.
- **ZIP check failed:** Verify the file's location and use the same inputs for
  both steps. Regenerate and repackage rather than editing the notices.

Development and build dependencies aren't listed, except build dependencies that
hold C code for a crate, such as `openssl-src`. cargo-about still checks the
declared licenses of workspace members and CortexKit crates.

## Test the action

From the repository root, set `RUNNER_TEMP` to a temporary directory, then run:

```sh
python3 -B .github/actions/third-party-notices/notices.py install --directory "$RUNNER_TEMP/notices"
python3 -B .github/actions/third-party-notices/test_notices.py "$RUNNER_TEMP/notices/cargo-about" -v
```
