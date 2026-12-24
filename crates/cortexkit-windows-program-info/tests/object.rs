//! What the object file for the linker holds.

mod common;

use common::{assert_icon_and_version, text, u16_at, u32_at, walk};
use cortexkit_windows_program_info::{object, Machine, Program};

const PROGRAM: Program<'_> = Program {
    file: "ck-example",
    description: "CortexKit example",
    version: "1.22.333",
};

/// The object's only section.
fn section(object: &[u8]) -> &[u8] {
    assert_eq!(&object[20..28], b".rsrc\0\0\0");
    let (size, at) = (u32_at(object, 36), u32_at(object, 40));
    &object[at..at + size]
}

#[test]
fn the_object_holds_the_pictures_their_group_and_the_version() {
    for (machine, number, relocation) in [(Machine::X64, 0x8664, 3), (Machine::Arm64, 0xAA64, 2)] {
        let object = object(&PROGRAM, machine);
        assert_eq!(u16_at(&object, 0), number);
        let found = walk(section(&object), 0);
        assert_icon_and_version(&found);

        // One relocation for each resource's address, all of the kind that
        // gives an address from the program's start.
        let relocations = u32_at(&object, 44);
        assert_eq!(u16_at(&object, 52), found.len());
        for index in 0..found.len() {
            assert_eq!(u16_at(&object, relocations + index * 10 + 8), relocation);
        }
    }
}

#[test]
fn the_version_information_names_the_program() {
    let object = object(&PROGRAM, Machine::X64);
    let (_, _, version) = *walk(section(&object), 0).last().unwrap();
    assert_eq!(u16_at(version, 0), version.len());
    for (key, value) in [
        ("CompanyName", "CortexKit"),
        ("FileDescription", "CortexKit example"),
        ("FileVersion", "1.22.333"),
        ("InternalName", "ck-example"),
        ("OriginalFilename", "ck-example.exe"),
        ("ProductName", "CortexKit"),
        ("ProductVersion", "1.22.333"),
    ] {
        assert_eq!(text(version, key), value, "{key}");
    }
    // The version as numbers, after the signature and the structure's version.
    let signature = version
        .windows(4)
        .position(|bytes| bytes == 0xFEEF_04BD_u32.to_le_bytes())
        .unwrap();
    assert_eq!(u32_at(version, signature + 8), 1 << 16 | 22);
    assert_eq!(u32_at(version, signature + 12), 333 << 16);
}

#[test]
fn rust_and_go_names_of_a_processor_mean_the_same() {
    for (rust, go, machine) in [
        ("x86_64", "amd64", Machine::X64),
        ("aarch64", "arm64", Machine::Arm64),
    ] {
        assert_eq!(Machine::from_arch(rust), Some(machine));
        assert_eq!(Machine::from_arch(go), Some(machine));
    }
    assert_eq!(Machine::from_arch("x86"), None);
}
