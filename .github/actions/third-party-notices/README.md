# Third-party notices for release ZIPs

Run this action before you package your program. It writes one
`THIRD-PARTY-NOTICES.md` from the Cargo dependencies and other parts of your
release. Run it again in `check` mode on the finished ZIP before you publish.
Check mode generates fresh notices and compares the bytes in the ZIP.

## Set up the repository

1. Add `licenses/components.json`. Use `[]` if you ship no non-Rust components.
   Otherwise add one entry for each component, such as a font, embedded server,
   runtime, or bundle. Put its full license text, including copyright and
   notices, under `licenses/`. `text_file` is relative to that directory. Use
   an accepted SPDX identifier from [about.toml](about.toml). For MPL-2.0,
   `source` must link to the exact version's source code.

   ```json
   [
     {
       "name": "Example Font",
       "version": "1.2.3",
       "license": "MIT",
       "source": "https://example.org/font/releases/1.2.3",
       "text_file": "example-font.txt"
     }
   ]
   ```

2. `licenses/about-clarify.toml` is optional. Use it when automatic matching
   misses the text and you need to point to a specific original file. Keep the
   crate's declared SPDX expression and pin the file's SHA-256 checksum. This
   file cannot allow a new license or change a crate's license.

   ```toml
   [example-crate.clarify]
   license = "MIT"

   [[example-crate.clarify.files]]
   path = "LICENSE"
   checksum = "<64 hex digits from the original file>"
   ```

   For an expression with multiple licenses, set `license` on each file to the
   SPDX identifier it covers. `files` paths start at the crate root.
   `git` paths start at the GitHub or GitLab repository root and use the exact
   source commit. If Cargo does not record one, supply a full hash as
   `override-git-commit`. If you pin a subsection with `start` and `end`, the
   report still carries the whole file.

## Add the workflow steps

Check out the repository and set up Rust first. Use the same manifests, target,
features and program name in both steps. Use the same Rust toolchain for the
build, generate and check steps. Match the options used for the build.
You can inspect a Windows target on Linux; the target is not the runner's OS.
Commit `Cargo.lock`. The action does not update it.

Paste the first step before your ZIP packaging step. Change the example input
values for your program. List multiple manifests on separate lines.
Omit `features` and `no-default-features` if your build uses Cargo defaults.
In a release workflow, pin the action reference to a reviewed commit SHA.

```yaml
- name: Generate third-party notices
  uses: cortexkit/commons/.github/actions/third-party-notices@master
  with:
    manifest-paths: |
      crates/example-app/Cargo.toml
      crates/example-worker/Cargo.toml
    target: x86_64-unknown-linux-gnu
    features: release-ui
    no-default-features: 'true'
    program-name: Example
    output: staging/THIRD-PARTY-NOTICES.md
```

Put `staging/THIRD-PARTY-NOTICES.md` at the root of the ZIP with that exact
name. For a macOS app, put it in `Example.app/Contents/Resources/` before
signing and packaging. Do not edit the file after generation.

Paste the second step after packaging and before any upload or publish step.

```yaml
- name: Check third-party notices in the release ZIP
  uses: cortexkit/commons/.github/actions/third-party-notices@master
  with:
    mode: check
    manifest-paths: |
      crates/example-app/Cargo.toml
      crates/example-worker/Cargo.toml
    target: x86_64-unknown-linux-gnu
    features: release-ui
    no-default-features: 'true'
    program-name: Example
    archive: dist/example.zip
```

## Run locally

From the program repository's root, run the script from a checkout of this
action. It needs Python 3.11 or newer and Cargo. It downloads the pinned
cargo-about 0.9.3 release for Linux x64 and arm64, macOS arm64, or Windows x64
and arm64, and verifies the archive before running it.
In GitHub Actions, generate and check can reuse the download within the same
job. Each invocation verifies the archive again. Nothing is cached across runs.

```sh
python3 path/to/notices.py generate --manifest-paths Cargo.toml --target x86_64-unknown-linux-gnu --program-name Example
python3 path/to/notices.py check --manifest-paths Cargo.toml --target x86_64-unknown-linux-gnu --program-name Example --archive dist/example.zip
```

## Which text goes in the notices?

The report uses files that match the accepted license chosen by cargo-about.
It prints only the chosen alternative for a dual-licensed crate if that text
can be found. A checksummed clarification can point to the right text if
automatic matching misses it.

If the package has license files but no matching or clarified text, the report
includes all of those files under the crate's declared expression. It keeps
their content and decodes non-UTF-8 files as Latin-1. The log names the crate
and files. This does not allow any additional licenses.

If the package has no license file, the report labels the standard text and
credits the authors in Cargo metadata, or links to the project if Cargo names
no authors. The log names these crates too.

The Rust standard library section uses the active toolchain's
`share/doc/rust/COPYRIGHT-library.html`. It keeps all in-tree entries and
selects licenses for the listed crates using the same accepted list. License
text comes from the document or the toolchain's own license files. For an
MPL-2.0 entry with no text in either place, the action uses a checksum-verified
copy of the standard text and lists the crate's author and exact source link.
Reading these toolchain notices never uses the network.

## Fix a failure

- **Missing components or text:** Add `licenses/components.json` and the
  named UTF-8 text files. Check paths and capitalization.
- **Unaccepted license:** Use a dependency version with an accepted license,
  or replace the dependency. For an SPDX `OR` expression, the generator can
  choose an accepted alternative. Clarifications do not change this policy.
- **Missing or unreadable Rust copyright file:** Use the same complete Rust
  toolchain for the build and both notices steps. It must supply
  `share/doc/rust/COPYRIGHT-library.html` and the referenced license text under
  the sysroot reported by `rustc --print sysroot`.
- **LLVM exception text missing:** Use a crate release that includes both
  the Apache license and the full LLVM exception in its license files, or has an
  accepted alternative without the exception.
- **MPL source unavailable:** Use a published crates.io version or a GitHub
  or GitLab source whose exact commit can be linked. Check that the source
  is available to recipients of the release.
- **ZIP check failed:** Verify the file's location and use the same release
  inputs for both steps. Regenerate and repackage rather than editing the
  notices inside the archive.

Dev and build dependencies are not listed. Workspace members, and crates with
a CortexKit prefix and repository, are left out of the report. Cargo-about
still checks their declared licenses while it resolves the dependency graph.
