//! Version information and an icon for Windows programs.
//!
//! Windows takes the name it shows for a program (in the notice that a
//! program starts at login, in Task Manager, in firewall and "Do you want to
//! allow this app" questions) from the version information inside the file.
//! Without it, a person reads a file name such as `ck-callosum.exe`.
//!
//! The usual way there is a resource compiler: `rc.exe` from the Windows SDK,
//! or `windres` for a GNU cross build. This crate needs neither. It writes the
//! resources as a COFF object, the format both linkers read directly, so the
//! released build and the cross build get the same bytes. The Go linker reads
//! it too (as a `.syso` file).
//!
//! A build script calls [`embed`]. The README shows the lines for it, and a test
//! that asks Windows what it shows for the finished program.

mod coff;
mod modules;
mod resources;

pub use modules::module_name;

#[cfg(windows)]
mod read;
#[cfg(windows)]
pub use read::{check_program, has_manifest, icon_count, version_text};

use std::path::PathBuf;

/// CortexKit's mark, in the sizes Windows asks for. Made from the picture that
/// the macOS menu app uses, with white inside the ring so that the mark can
/// also be seen on a dark background.
const ICON: &[u8] = include_bytes!("../assets/cortexkit.ico");

/// What Windows can say about one program.
#[derive(Clone, Copy, Debug)]
pub struct Program<'a> {
    /// The program's file name without `.exe`. For [`embed`] it's the name of the
    /// `[[bin]]` target.
    pub file: &'a str,
    /// The name a person reads.
    pub description: &'a str,
    /// The version number that the program's `--version` prints.
    pub version: &'a str,
}

/// The processor a program is built for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Machine {
    X64,
    Arm64,
}

impl Machine {
    /// From the name Rust (`x86_64`, `aarch64`) or Go (`amd64`, `arm64`) uses.
    pub fn from_arch(arch: &str) -> Option<Machine> {
        match arch {
            "x86_64" | "amd64" => Some(Machine::X64),
            "aarch64" | "arm64" => Some(Machine::Arm64),
            _ => None,
        }
    }
}

/// The COFF object that holds `program`'s version information and the icon.
pub fn object(program: &Program<'_>, machine: Machine) -> Vec<u8> {
    let (section, addresses) = resources::section(program, ICON);
    coff::object(&section, &addresses, machine)
}

/// For build scripts: gives the package's program `file` its version
/// information and icon when the build is for Windows, and does nothing for
/// another system.
///
/// It tells cargo to run the build script again when `build.rs` changes. Cargo
/// then no longer runs it after every change in the package, so a script that
/// reads other files has to name them with `cargo:rerun-if-changed` too.
///
/// # Panics
///
/// If the object can't be written, or if the build is for Windows on a processor
/// other than x64 and Arm64. The build stops then, because a program without
/// version information would otherwise go out unnoticed.
pub fn embed(program: &Program<'_>) {
    // Without this line cargo runs the script again after any change in the
    // package.
    println!("cargo:rerun-if-changed=build.rs");
    let var = |name: &str| std::env::var(name).unwrap_or_default();
    if var("CARGO_CFG_TARGET_OS") != "windows" {
        return;
    }
    let arch = var("CARGO_CFG_TARGET_ARCH");
    let machine = Machine::from_arch(&arch).unwrap_or_else(|| {
        panic!("cortexkit-windows-program-info writes nothing for Windows on {arch:?}, only for x86_64 and aarch64")
    });
    let path = PathBuf::from(var("OUT_DIR")).join(format!("{}-info.o", program.file));
    std::fs::write(&path, object(program, machine))
        .unwrap_or_else(|error| panic!("write {}: {error}", path.display()));
    println!(
        "cargo:rustc-link-arg-bin={}={}",
        program.file,
        path.display()
    );
}
