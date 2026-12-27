/// Whether `path` means the same place on every system: relative, with `/`
/// between the parts, as the contract asks for in `restore.json`. The error says
/// what is wrong in English.
///
/// The library checks the paths in the documents with it. It doesn't check the
/// names below an entry that is a folder: a module that brings back data made on
/// another system can do that itself.
// It uses string rules rather than `Path::components`, so a Windows drive or
// stream name is refused on Unix too.
pub fn check_relative_path(path: &str) -> Result<(), &'static str> {
    if path.is_empty() {
        return Err("the path is empty");
    }
    if path.starts_with('/') {
        return Err("the path is absolute");
    }
    if path.contains('\\') {
        return Err("the path contains a backslash");
    }
    if path.chars().any(char::is_control) {
        return Err("the path contains a control character");
    }
    for part in path.split('/') {
        if part.is_empty() {
            return Err("the path has an empty part");
        }
        if part == "." || part == ".." {
            return Err("the path has a `.` or `..` part");
        }
        if part.ends_with(['.', ' ']) {
            return Err("a path part ends in a dot or a space");
        }
        // Covers a drive such as `C:` (including drive-relative `C:x`) and an
        // alternate data stream such as `file:stream` on every platform.
        if part.contains(':') {
            return Err("a path part names a drive or a stream");
        }
        let stem = part
            .split_once('.')
            .map_or(part, |(stem, _)| stem)
            .to_ascii_uppercase();
        if matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
            || matches!(
                stem.as_bytes(),
                [b'C', b'O', b'M', b'1'..=b'9'] | [b'L', b'P', b'T', b'1'..=b'9']
            )
        {
            return Err("a path part names a Windows device");
        }
    }
    Ok(())
}
