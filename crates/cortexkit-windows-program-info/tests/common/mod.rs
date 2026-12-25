//! Reads the resources out of an object file or a finished program without Windows.
//! Each test file uses a part of this.
#![allow(dead_code)]

pub const ICON: &[u8] = include_bytes!("../../assets/cortexkit.ico");

pub const RT_ICON: usize = 3;
pub const RT_GROUP_ICON: usize = 14;
pub const RT_VERSION: usize = 16;
pub const RT_MANIFEST: usize = 24;

pub fn u16_at(bytes: &[u8], at: usize) -> usize {
    usize::from(u16::from_le_bytes(bytes[at..at + 2].try_into().unwrap()))
}

pub fn u32_at(bytes: &[u8], at: usize) -> usize {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()) as usize
}

/// Where the `.rsrc` section of a finished program lies in the file, and the
/// address it gets in memory. `None` if the program has no such section.
pub fn program_section(program: &[u8]) -> Option<(std::ops::Range<usize>, usize)> {
    let header = u32_at(program, 0x3C);
    assert_eq!(&program[header..header + 4], b"PE\0\0");
    let sections = header + 24 + u16_at(program, header + 20);
    (0..u16_at(program, header + 6))
        .map(|index| sections + index * 40)
        .find(|at| &program[*at..at + 8] == b".rsrc\0\0\0")
        .map(|at| {
            let (address, size) = (u32_at(program, at + 12), u32_at(program, at + 16));
            let start = u32_at(program, at + 20);
            (start..start + size, address)
        })
}

/// Follows the section's directory to every resource: (type, id, data). `address`
/// is the section's own address, which is 0 in an object file.
pub fn walk(section: &[u8], address: usize) -> Vec<(usize, usize, &[u8])> {
    let entries = |at: usize| {
        (0..u16_at(section, at + 14)).map(move |i| {
            let entry = at + 16 + i * 8;
            (u32_at(section, entry), u32_at(section, entry + 4))
        })
    };
    let below = |at: usize| {
        assert_ne!(at & 0x8000_0000, 0, "leads to a directory");
        at & 0x7FFF_FFFF
    };
    let mut found = Vec::new();
    for (kind, ids) in entries(0) {
        for (id, languages) in entries(below(ids)) {
            for (language, entry) in entries(below(languages)) {
                assert_eq!(language, 0x0409);
                let at = u32_at(section, entry) - address;
                let size = u32_at(section, entry + 4);
                found.push((kind, id, &section[at..at + size]));
            }
        }
    }
    found
}

/// The pictures come first, then the group that lists them, then the version and the
/// manifest, which asks for no rights of its own. The pictures are those of the icon
/// file, and the group gives each one's id and size.
pub fn assert_icon_and_version(found: &[(usize, usize, &[u8])]) {
    let pictures = u16_at(ICON, 4);
    assert!(pictures > 1);
    let kinds: Vec<usize> = found.iter().map(|(kind, ..)| *kind).collect();
    let mut expected = vec![RT_ICON; pictures];
    expected.extend([RT_GROUP_ICON, RT_VERSION, RT_MANIFEST]);
    assert_eq!(kinds, expected);
    let manifest = std::str::from_utf8(found.last().unwrap().2).unwrap();
    assert!(manifest.contains("level='asInvoker' uiAccess='false'"));
    let group = found[pictures].2;
    assert_eq!(u16_at(group, 4), pictures);
    for (index, (_, id, data)) in found[..pictures].iter().enumerate() {
        let in_file = u32_at(ICON, 6 + index * 16 + 12);
        assert!(*data == &ICON[in_file..in_file + data.len()], "{index}");
        let entry = 6 + index * 14;
        assert_eq!(u16_at(group, entry + 12), *id);
        assert_eq!(u32_at(group, entry + 8), data.len());
        assert_eq!(u32_at(ICON, 6 + index * 16 + 8), data.len());
    }
}

/// The version resource.
pub fn version<'a>(found: &[(usize, usize, &'a [u8])]) -> &'a [u8] {
    let (_, _, data) = found.iter().find(|(kind, ..)| *kind == RT_VERSION).unwrap();
    data
}

/// The text `key` in a version resource.
pub fn text(version: &[u8], key: &str) -> String {
    let units: Vec<u16> = version
        .as_chunks()
        .0
        .iter()
        .map(|pair| u16::from_le_bytes(*pair))
        .collect();
    let all = String::from_utf16_lossy(&units);
    let at = all
        .find(&format!("{key}\0"))
        .unwrap_or_else(|| panic!("no {key}"));
    let after = all[at + key.len()..].trim_start_matches('\0');
    after.split('\0').next().unwrap().to_owned()
}
