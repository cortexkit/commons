# cortexkit-windows-program-info

> [!WARNING]
> **Alpha.** cortexkit-windows-program-info is in early development and is not yet released for general use.
> Breaking changes will happen between versions, including changes to its settings,
> stored data and interfaces. Pin an exact version if you depend on it.

Windows shows a person the name, the version and the icon that stand inside a program's file. A Rust or Go program has none of them unless its build puts them there. This crate does that for CortexKit's programs.

| Where a person looks | Without this crate | With it |
|---|---|---|
| Task Manager, the list of programs that start at login, and the firewall's question | `ck-callosum.exe` | Connected Devices |
| The file's properties, page "Details" | no name and no version | Connected Devices, 0.5.0, CortexKit |
| The file in Explorer | the general picture of a program | CortexKit's icon |

It needs no resource compiler: neither `rc.exe` from the Windows SDK nor `windres`. So the program can also be built for Windows on Linux or macOS. The crate has no dependencies.

For macOS and Linux it does nothing. You don't need a condition around the call.

## Add it to a package

In `Cargo.toml`. The second part is for [the test](#the-test):

```toml
[build-dependencies]
cortexkit-windows-program-info = "0.1"

[target.'cfg(windows)'.dev-dependencies]
cortexkit-windows-program-info = "0.1"
```

In `build.rs`:

```rust
use cortexkit_windows_program_info::{embed, module_name, Program};

fn main() {
    embed(&Program {
        file: "ck-callosum",
        description: module_name("callosum"),
        version: env!("CARGO_PKG_VERSION"),
    });
}
```

- **`file`** is the program's name in cargo, without `.exe`. If the package has no program of that name, cargo stops the build.
- **`description`** is the name a person reads. `module_name` gives a CortexKit module's plain name for its id. The names stand in [`src/modules.rs`](src/modules.rs), and an id that isn't there stops the build. For a program that isn't a module, write the name yourself: `description: "Local MCP servers"`.
- **`version`** is the version number that the program's `--version` prints. `CARGO_PKG_VERSION` is right if the program prints its package's version. If it prints another one, pass that one.

**If you already have a `build.rs`,** add the call to its `main`. `embed` prints `cargo:rerun-if-changed=build.rs`. From then on cargo runs the script only when something changes that the script names. So if your script reads other files or variables, it has to name them with `cargo:rerun-if-changed` or `cargo:rerun-if-env-changed`.

**On a processor that the crate doesn't know, the build stops.** It knows x64 and Arm64. This is on purpose: otherwise a program without a name could be released and nobody would notice. It only happens in a build for Windows.

## Several programs in one package

Call `embed` once for each. Every program gets only its own information:

```rust
use cortexkit_windows_program_info::{embed, Program};

fn main() {
    for (file, description) in [
        ("ck-example", "Example Service"),
        ("ck-example-setup", "Example Setup"),
    ] {
        embed(&Program {
            file,
            description,
            version: env!("CARGO_PKG_VERSION"),
        });
    }
}
```

## The test

A program without the information builds and runs as before, so nobody notices when the call gets lost. Add this test as `tests/windows_program_info.rs`. It asks Windows what it reads from the finished program:

```rust
#![cfg(windows)]

use cortexkit_windows_program_info::{check_program, module_name, Program};

#[test]
fn windows_shows_the_programs_name_version_and_icon() {
    check_program(
        env!("CARGO_BIN_EXE_ck-callosum").as_ref(),
        &Program {
            file: "ck-callosum",
            description: module_name("callosum"),
            version: env!("CARGO_PKG_VERSION"),
        },
    )
    .unwrap_or_else(|wrong| panic!("{wrong}"));
}
```

If something is wrong, it says what:

```text
C:\...\ck-callosum.exe: the name is "Callosum" instead of "Connected Devices"; there is no icon
```

The test needs Windows, so run it in a Windows job. On other systems the file is empty. With several programs, call `check_program` for each.

`check_program` takes the path of any program. If you build the release on Linux, a Windows job can check the released file with it. `version_text`, `icon_count` and `has_manifest` give the single values, for a test that needs more.

The program also gets a manifest inside (`asInvoker`, nothing else), so Windows ignores a `<program>.exe.manifest` file beside it. Don't pass `/MANIFEST:EMBED` to the linker: Windows can't find its manifest beside this library's resources. A program that needs another manifest can't use this library yet.

## Programs that cargo doesn't build

The example [`object`](examples/object.rs) writes the same information into an object file. The Go linker takes every `.syso` file that lies beside the sources and is named for the system and processor:

```sh
cargo install cortexkit-windows-program-info --version 0.1.1 --example object --root tools
tools/bin/object ck-example "Example Service" 1.2.3 amd64 program_info_windows_amd64.syso
GOOS=windows GOARCH=amd64 go build -o ck-example.exe .
```

For Arm64, write `arm64` in place of `amd64`.

## License

[MIT](LICENSE).
