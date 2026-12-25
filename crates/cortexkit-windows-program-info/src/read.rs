//! Reads a program's version information and icon back through Windows, for
//! tests: what these functions answer is what Windows shows a person.
#![allow(unsafe_code)]

use std::ffi::c_void;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr;

use crate::Program;

#[link(name = "version")]
extern "system" {
    fn GetFileVersionInfoSizeW(file: *const u16, handle: *mut u32) -> u32;
    fn GetFileVersionInfoW(file: *const u16, handle: u32, length: u32, data: *mut c_void) -> i32;
    fn VerQueryValueW(
        block: *const c_void,
        name: *const u16,
        value: *mut *mut c_void,
        length: *mut u32,
    ) -> i32;
}

#[link(name = "shell32")]
extern "system" {
    fn ExtractIconExW(
        file: *const u16,
        index: i32,
        large: *mut *mut c_void,
        small: *mut *mut c_void,
        icons: u32,
    ) -> u32;
}

#[link(name = "kernel32")]
extern "system" {
    fn LoadLibraryExW(file: *const u16, reserved: *mut c_void, flags: u32) -> *mut c_void;
    fn FindResourceW(module: *mut c_void, name: *const u16, kind: *const u16) -> *mut c_void;
    fn FreeLibrary(module: *mut c_void) -> i32;
}

const LOAD_LIBRARY_AS_IMAGE_RESOURCE: u32 = 0x20;

fn wide(text: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain([0]).collect()
}

/// The text `key` (such as `FileDescription`) in `program`'s version
/// information, or `None` when it has no such text. A program without any
/// version information is an error.
pub fn version_text(program: &Path, key: &str) -> io::Result<Option<String>> {
    let file = wide(program);
    // SAFETY: `file` ends in a zero, and the unused handle may be null.
    let size = unsafe { GetFileVersionInfoSizeW(file.as_ptr(), ptr::null_mut()) };
    if size == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut data = vec![0_u8; size as usize];
    // SAFETY: `data` is writable for the `size` bytes given.
    if unsafe { GetFileVersionInfoW(file.as_ptr(), 0, size, data.as_mut_ptr().cast()) } == 0 {
        return Err(io::Error::last_os_error());
    }
    // US English in UTF-16, the only table that is written.
    let name = wide(format!(r"\StringFileInfo\040904B0\{key}"));
    let mut value = ptr::null_mut();
    let mut length = 0;
    // SAFETY: `data` holds what GetFileVersionInfoW wrote, `name` ends in a
    // zero, and both results are writable.
    let found =
        unsafe { VerQueryValueW(data.as_ptr().cast(), name.as_ptr(), &mut value, &mut length) };
    if found == 0 || length == 0 {
        return Ok(None);
    }
    // SAFETY: for a text, `value` points at `length` UTF-16 units in `data`,
    // which is still alive.
    let text = unsafe { std::slice::from_raw_parts(value.cast::<u16>(), length as usize) };
    let end = text.iter().position(|unit| *unit == 0);
    Ok(Some(String::from_utf16_lossy(
        &text[..end.unwrap_or(text.len())],
    )))
}

/// How many icons Windows finds in `program`.
pub fn icon_count(program: &Path) -> u32 {
    let file = wide(program);
    // SAFETY: `file` ends in a zero. Index -1 without a place for icons only
    // counts them.
    unsafe { ExtractIconExW(file.as_ptr(), -1, ptr::null_mut(), ptr::null_mut(), 0) }
}

/// Whether Windows finds a manifest inside `program`. It then ignores a manifest
/// file beside it.
pub fn has_manifest(program: &Path) -> io::Result<bool> {
    let file = wide(program);
    // SAFETY: `file` ends in a zero. With this flag nothing of the program runs.
    let module = unsafe {
        LoadLibraryExW(
            file.as_ptr(),
            ptr::null_mut(),
            LOAD_LIBRARY_AS_IMAGE_RESOURCE,
        )
    };
    if module.is_null() {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `module` is loaded. Numbers below 65536 stand for a resource's id (1,
    // a program's manifest) and kind (24).
    let found = unsafe {
        FindResourceW(
            module,
            ptr::without_provenance(1),
            ptr::without_provenance(24),
        )
    };
    // SAFETY: `module` came from LoadLibraryExW and isn't used any more.
    unsafe { FreeLibrary(module) };
    Ok(!found.is_null())
}

/// For tests: whether Windows shows `expected` for the finished program at `path`,
/// and any icon, and finds a manifest inside it.
///
/// # Errors
///
/// A sentence that says everything that is wrong: no version information, another
/// name, file name or version, no icon, or no manifest.
pub fn check_program(path: &Path, expected: &Program<'_>) -> Result<(), String> {
    let file = format!("{}.exe", expected.file);
    let mut wrong = Vec::new();
    for (what, key, expected) in [
        ("name", "FileDescription", expected.description),
        ("original file name", "OriginalFilename", &file),
        ("file version", "FileVersion", expected.version),
        ("product version", "ProductVersion", expected.version),
    ] {
        match version_text(path, key) {
            Ok(Some(text)) if text == expected => {}
            Ok(Some(text)) => wrong.push(format!("the {what} is {text:?} instead of {expected:?}")),
            Ok(None) => wrong.push(format!("the {what} is missing, expected {expected:?}")),
            Err(error) => {
                return Err(format!(
                    "{}: Windows reads no version information from it: {error}",
                    path.display()
                ))
            }
        }
    }
    if icon_count(path) == 0 {
        wrong.push("there is no icon".to_owned());
    }
    match has_manifest(path) {
        Ok(true) => {}
        Ok(false) => wrong.push("there is no manifest".to_owned()),
        Err(error) => wrong.push(format!("Windows can't look for its manifest: {error}")),
    }
    if wrong.is_empty() {
        return Ok(());
    }
    Err(format!("{}: {}", path.display(), wrong.join("; ")))
}
