# macOS app for a module

macOS puts a program's file name into its permission windows: **"ck-callosum"
would like to find devices on your local network.** Nobody knows that name. Only
an app can bring a readable name and a sentence that says why it asks. This step
puts your module's program into such an app, signs it, has Apple check it, and
packs it. The program itself stays the same.

- [Change your release workflow](#change-your-release-workflow)
- [What changes for your program](#what-changes-for-your-program)
- [Check a finished ZIP](#check-a-finished-zip)
- [Inputs](#inputs)
- [Names and sentences](#names-and-sentences)
- [Test the action](#test-the-action)

## Change your release workflow

Replace the commands that sign, pack and notarize your module's macOS program
with this step. Everything around them stays: the build, the certificate's
import into the keychain, the notices, and the upload. The ZIP and its `.sha256`
file keep their names. Only the content changes: `<Name>.app` in place of the
program and its notices.

Commands and helpers of the same release, such as `ck-basal-worker`, stay plain
programs. Go on signing and packing them as you do today. They ask people for
nothing, so they need no name.

A complete example for the module `fusiform`, on a runner with Apple silicon such as `macos-latest`:

```yaml
- name: Build
  run: cargo build --release --locked --target aarch64-apple-darwin --bin ck-fusiform
- name: Generate third-party notices
  uses: cortexkit/commons/.github/actions/third-party-notices@<commit>
  with:
    manifest-paths: Cargo.toml
    target: aarch64-apple-darwin
    program-name: ck-fusiform
    output: staging/THIRD-PARTY-NOTICES.md
# Your steps that import the certificate and write the App Store Connect key stay here.
- name: Make the app
  id: app
  uses: cortexkit/commons/.github/actions/macos-module-app@<commit>
  with:
    module-id: fusiform
    program: target/aarch64-apple-darwin/release/ck-fusiform
    version: ${{ needs.verify.outputs.version }}
    notices: staging/THIRD-PARTY-NOTICES.md
    api-key-path: ${{ runner.temp }}/app-store-connect.p8
    api-key-id: ${{ secrets.APP_STORE_CONNECT_API_KEY_ID }}
    api-issuer-id: ${{ secrets.APP_STORE_CONNECT_API_ISSUER_ID }}
- name: Check the finished ZIP
  uses: cortexkit/commons/.github/actions/macos-module-app@<commit>
  with:
    mode: check
    module-id: fusiform
    archive: ${{ steps.app.outputs.archive }}
    version: ${{ needs.verify.outputs.version }}
    notices: staging/THIRD-PARTY-NOTICES.md
    team-id: 5R5846NBPW # CortexKit's, as in every signature of ours
- name: Upload the ZIP and its checksum
  uses: actions/upload-artifact@<commit>
  with:
    name: macos
    path: |
      ${{ steps.app.outputs.archive }}
      ${{ steps.app.outputs.checksum }}
```

Pin the step to a reviewed commit SHA, because it handles what customers start.

**For Macs with an Intel processor,** run the same steps on the same runner with
`x86_64-apple-darwin` in place of `aarch64-apple-darwin`. The step reads the processor
from the program and calls the ZIP `…-darwin-x64.zip`. It starts the Intel program
with Rosetta, which GitHub's Macs have. That's no test on a real Intel Mac, so let
another job start the finished ZIP on `macos-15-intel`. A program for both processors
in one file is refused.

On your own Mac with Apple silicon, the step doesn't start an Intel program, and says
so. macOS would show a warning there that the app won't open in a later macOS.

**A rehearsal** leaves out the three `api-` inputs. The step then stops after the
signed ZIP and says so. Without a certificate, set `identity: ad-hoc`. Such an
app runs on the Mac that built it, but Apple refuses to notarize it.

If anything fails, the step leaves neither an app nor a ZIP. It never overwrites
an existing one, so give it an empty `output` folder.

The program must print its version for `--version` and end. The step starts it
once after signing, because the hardened runtime can stop a program whose
signature is fine.

## What changes for your program

- **Copy the whole app folder, never the program alone.** The signature names the
  app's `Info.plist`; macOS kills a copy that lacks it. If your module starts
  copies of itself, and its own path with links resolved lies at
  `<X>.app/Contents/MacOS/<program>`, copy `<X>.app`.
- **Make no hard links to the program.** macOS then takes the module itself for
  the file at the link, finds its signature broken, and refuses folders without
  asking anyone.
- **Look for helpers beside the path you were started by, not beside the resolved
  one.** `bin/<program>` becomes a link into the app, and the helpers stay in
  `bin/`.

## Check a finished ZIP

`mode: check` is the last gate before a release, for owners and for the release
list. It changes nothing. It refuses a ZIP unless:

- it holds the module's app with the right name, nothing beside it, no links, and
  no file that this step didn't put there;
- identifier, name, sentences, icon and oldest macOS are those of
  [modules.json](modules.json) and of the program;
- the program is for the processor in the ZIP's name, `darwin-arm64` or `darwin-x64`;
- the notices are there, and are the same as `notices` if you give them;
- the version is the same everywhere, also in what the program prints;
- the signature is intact and by your team, with a certificate from Apple, the
  hardened runtime, a timestamp, and exactly the given entitlements;
- Apple's notarization ticket is in the app;
- the `.sha256` file fits, if it lies beside the ZIP.

For a rehearsal, set `notarized: false`, or `team-id: ad-hoc` for a build without
a certificate.

Signatures can only be checked on a Mac. On another computer, the script can
check the rest, and says what it left out:

```sh
python3 path/to/module_app.py check --module-id fusiform --archive ck-fusiform-darwin-x64.zip --contents-only
```

## Inputs

| Input | Meaning | Default |
|---|---|---|
| `mode` | `build` or `check` | `build` |
| `module-id` | Module id as in [modules.json](modules.json) | required |
| `version` | Version without the `v` | required to build; to check: what the app says |
| `notices` | The program's `THIRD-PARTY-NOTICES.md` | required to build |
| `entitlements` | Property list with exactly the app's entitlements | none |
| `program` | The program, for Apple silicon or for Intel. Its file name must be the one in the table | required to build |
| `output` | Folder for the app, the ZIP and its checksum file | `macos-app` |
| `asset-name` | Start of the ZIP's name, before `-darwin-arm64.zip` or `-darwin-x64.zip` | the program's name |
| `identity` | Name or SHA-1 fingerprint of a Developer ID Application certificate in the keychain, or `ad-hoc` | the only one in the keychain |
| `api-key-path`, `api-key-id`, `api-issuer-id` | App Store Connect key for the notarization. All three or none | none |
| `archive` | The finished ZIP | required to check |
| `team-id` | Apple team that must have signed, or `ad-hoc` | required to check |
| `notarized` | `false` to check a ZIP that Apple hasn't notarized | `true` |

A build has the outputs `app`, `archive`, `checksum` and `notarized`.

## Names and sentences

[modules.json](modules.json) is the only place for them. macOS stores a person's
answer under the app's identifier, and may show the name and sentence of any
program that has it. The identifier `io.cortexkit.code-tools` is older than the
name beside it and stays, because a new one would ask everybody again. So modules share an identifier only when they need the same
thing, and then they share one entry with one name and one set of sentences.

The step checks the table at each use. Names have only letters and spaces. No two
entries have the same identifier. A sentence contains neither a module's internal
name nor the word "agent", because customers know neither.

Connected Devices also has `bonjour-services`. Apple asks an app to name the
services that it offers or looks for on the local network.

**Agent Foundational Toolkit has a sentence for every kind of data**, because the
commands that a Fonso (an AI agent in CortexKit) runs count as that app, and macOS ends a
program that touches, say, the microphone without a sentence. The list was made on 24 December 2026 on macOS 27.3.1. Apple's
Terminal.app can't serve as a pattern: it has no such sentences there. The names
come from macOS's own permission service. To redo the list on a newer macOS:

```sh
strings -a - /System/Library/PrivateFrameworks/TCC.framework/Support/tccd | grep -oE 'NS[A-Za-z]+UsageDescription' | sort -u
```

- Added by hand: `NSLocalNetworkUsageDescription` and the four `NSLocation` names.
  Other parts of macOS look after them.
- Left out: what only iPhones and iPads have or a command can't reach, such as
  `NSFallDetectionUsageDescription`, `NSFaceIDUsageDescription` and
  `NSUserTrackingUsageDescription`. Also left out: `NSAppBundlesUsageDescription`,
  for changing other apps.

`CortexKit.icns` is CortexKit's icon for its programs, the coloured brain on night
blue, in every size that macOS wants. The Windows programs have the same one
(`crates/cortexkit-windows-program-info/assets/cortexkit.ico`).

## Test the action

From the repository root:

```sh
python3 -B .github/actions/macos-module-app/test_module_app.py -v
```

The tests need Python 3.11 or newer. On a Mac they also sign a tiny program
without a certificate, which needs Apple's command line tools. Elsewhere those
tests are skipped.
