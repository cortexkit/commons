//! Builds small packages with the lines from the README, as the owner of a program
//! does, and reads the finished programs.

mod common;

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const README: &str = include_str!("../README.md");

/// The README's code block that contains `part`.
fn readme_block(part: &str) -> &'static str {
    let mut found = README
        .split("\n```")
        .skip(1)
        .step_by(2)
        .filter(|block| block.contains(part));
    let block = found
        .next()
        .unwrap_or_else(|| panic!("no block has {part}"));
    assert!(found.next().is_none(), "more than one block has {part}");
    block.split_once('\n').unwrap().1
}

fn readme_build_script() -> &'static str {
    readme_block("description: module_name(\"callosum\"),\n        version: env!(\"CARGO_PKG_VERSION\"),\n    });\n}")
}

/// A package outside this workspace that takes this crate from its folder.
struct Package {
    folder: PathBuf,
}

impl Package {
    fn new(folder: &str, build_script: &str, programs: &[&str]) -> Package {
        let package = Package {
            folder: Path::new(env!("CARGO_TARGET_TMPDIR")).join(folder),
        };
        let version = concat!(
            "\"",
            env!("CARGO_PKG_VERSION_MAJOR"),
            ".",
            env!("CARGO_PKG_VERSION_MINOR"),
            "\""
        );
        let dependencies = readme_block("[build-dependencies]");
        assert_eq!(dependencies.matches(version).count(), 2, "{dependencies}");
        // A path between single quotes may contain the backslashes of Windows.
        let dependencies = dependencies.replace(
            version,
            &format!("{{ path = '{}' }}", env!("CARGO_MANIFEST_DIR")),
        );
        package.write(
            "Cargo.toml",
            &format!(
                "[package]\nname = \"{}\"\nversion = \"0.5.0\"\nedition = \"2021\"\n\n\
                 [workspace]\n\n{dependencies}",
                programs[0]
            ),
        );
        package.write("build.rs", build_script);
        for program in programs {
            package.write(&format!("src/bin/{program}.rs"), "fn main() {}\n");
        }
        package
    }

    fn write(&self, file: &str, text: &str) {
        let path = self.folder.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn cargo(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO"))
            .args(args)
            .arg("--offline")
            .current_dir(&self.folder)
            .env("CARGO_TARGET_DIR", self.folder.join("target"))
            .output()
            .unwrap()
    }

    fn build(&self, args: &[&str]) -> String {
        let output = self.cargo(&[&["build"], args].concat());
        let all = everything(&output);
        assert!(output.status.success(), "{all}");
        all
    }
}

fn everything(output: &Output) -> String {
    [&output.stdout[..], &output.stderr]
        .map(String::from_utf8_lossy)
        .concat()
}

/// `-vv` shows what a build script prints for cargo.
#[cfg(not(windows))]
#[test]
fn a_build_for_another_system_gets_nothing() {
    let package = Package::new("other-system", readme_build_script(), &["ck-callosum"]);
    // Cargo repeats a script's output only when it runs the script again.
    let _ = std::fs::remove_dir_all(package.folder.join("target"));
    let said = package.build(&["-vv"]);
    assert!(said.contains("cargo:rerun-if-changed=build.rs"), "{said}");
    assert!(!said.contains("cargo:rustc-link-arg"), "{said}");
}

/// Reads a program that this computer can't run: the linker has to keep the resources
/// and to turn the addresses in them into those of the finished program.
#[cfg(not(windows))]
#[test]
#[ignore = "needs the Rust target x86_64-pc-windows-gnu and the MinGW linker"]
fn a_cross_built_program_holds_its_own_name_version_and_icon() {
    const TARGET: &str = "x86_64-pc-windows-gnu";
    for (folder, build_script, programs) in [
        (
            "cross-one",
            readme_build_script(),
            &[("ck-callosum", "Connected Devices")][..],
        ),
        (
            "cross-several",
            readme_block("for (file, description) in"),
            &[
                ("ck-example", "Example Service"),
                ("ck-example-setup", "Example Setup"),
            ],
        ),
    ] {
        let names: Vec<&str> = programs.iter().map(|(name, _)| *name).collect();
        let package = Package::new(folder, build_script, &names);
        package.build(&["--target", TARGET]);
        for (name, description) in programs {
            let path = package
                .folder
                .join(format!("target/{TARGET}/debug/{name}.exe"));
            let program = std::fs::read(path).unwrap();
            let (section, address) = common::program_section(&program)
                .unwrap_or_else(|| panic!("{name} has no resources"));
            let found = common::walk(&program[section], address);
            common::assert_icon_and_version(&found);
            let version = common::version(&found);
            for (key, value) in [
                ("FileDescription", *description),
                ("OriginalFilename", &format!("{name}.exe")),
                ("FileVersion", "0.5.0"),
            ] {
                assert_eq!(common::text(version, key), value, "{key} of {name}");
            }
        }
    }
}

#[cfg(windows)]
mod on_windows {
    use super::*;
    use cortexkit_windows_program_info::{check_program, icon_count, version_text, Program};

    const EXPECTED: Program<'_> = Program {
        file: "ck-callosum",
        description: "Connected Devices",
        version: "0.5.0",
    };

    /// A package with the README's test, and where its finished program lies.
    fn package(folder: &str, build_script: &str) -> (Package, PathBuf) {
        let package = Package::new(folder, build_script, &["ck-callosum"]);
        package.write(
            "tests/windows_program_info.rs",
            readme_block("#![cfg(windows)]"),
        );
        // Joined part by part, because some functions of Windows take only backslashes.
        let program = ["target", "debug", "ck-callosum.exe"]
            .iter()
            .fold(package.folder.clone(), |path, part| path.join(part));
        (package, program)
    }

    #[test]
    fn windows_reads_what_the_build_script_wrote() {
        let (package, program) = package("complete", readme_build_script());
        package.build(&[]);
        for (key, expected) in [
            ("CompanyName", "CortexKit"),
            ("ProductName", "CortexKit"),
            ("FileDescription", "Connected Devices"),
            ("FileVersion", "0.5.0"),
            ("ProductVersion", "0.5.0"),
        ] {
            let text = version_text(&program, key).unwrap();
            assert_eq!(text.as_deref(), Some(expected), "{key}");
        }
        assert_eq!(version_text(&program, "Comments").unwrap(), None);
        assert_eq!(icon_count(&program), 1);

        let output = package.cargo(&["test"]);
        let said = everything(&output);
        assert!(output.status.success(), "{said}");
        assert!(
            said.contains("windows_shows_the_programs_name_version_and_icon ... ok"),
            "{said}"
        );
    }

    #[test]
    fn the_readmes_test_fails_for_a_program_without_the_information() {
        let (package, _) = package("bare", "fn main() {}\n");
        let output = package.cargo(&["test"]);
        let said = everything(&output);
        assert!(!output.status.success(), "{said}");
        assert!(
            said.contains("ck-callosum.exe: Windows reads no version information from it"),
            "{said}"
        );
    }

    #[test]
    fn the_check_says_what_is_wrong() {
        let (package, program) = package("wrong", readme_build_script());
        package.build(&[]);
        check_program(&program, &EXPECTED).unwrap();

        let says = |program: &Path, expected: &Program<'_>, wrong: &str| {
            assert_eq!(
                check_program(program, expected),
                Err(format!("{}: {wrong}", program.display()))
            );
        };
        says(
            &program,
            &Program {
                description: "Message Bus",
                ..EXPECTED
            },
            r#"the name is "Connected Devices" instead of "Message Bus""#,
        );
        says(
            &program,
            &Program {
                file: "ck-bus",
                ..EXPECTED
            },
            r#"the original file name is "ck-callosum.exe" instead of "ck-bus.exe""#,
        );
        says(
            &program,
            &Program {
                version: "0.5.1",
                ..EXPECTED
            },
            r#"the file version is "0.5.0" instead of "0.5.1"; the product version is "0.5.0" instead of "0.5.1""#,
        );

        // The same program, but its icon group has a type that means nothing to
        // Windows (15).
        let mut bytes = std::fs::read(&program).unwrap();
        let (section, _) = common::program_section(&bytes).unwrap();
        let group = (0..common::u16_at(&bytes, section.start + 14))
            .map(|index| section.start + 16 + index * 8)
            .find(|at| common::u32_at(&bytes, *at) == common::RT_GROUP_ICON)
            .unwrap();
        bytes[group] = 15;
        let without_icon = package.folder.join("without-icon.exe");
        std::fs::write(&without_icon, bytes).unwrap();
        says(&without_icon, &EXPECTED, "there is no icon");
    }
}
