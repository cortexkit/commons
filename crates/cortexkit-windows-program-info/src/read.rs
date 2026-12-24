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

/// For tests: whether Windows shows `expected` for the finished program at `path`,
/// and any icon.
///
/// # Errors
///
/// A sentence that says everything that is wrong: no version information, another
/// name, file name or version, or no icon.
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
    if wrong.is_empty() {
        return Ok(());
    }
    Err(format!("{}: {}", path.display(), wrong.join("; ")))
}
