use std::ffi::{CString, OsStr, OsString};
use std::fs::File;
use std::io::{self, Read};
use std::os::unix::{ffi::OsStrExt, fs::OpenOptionsExt, process::CommandExt};
use std::path::{Path, PathBuf};
use std::process::Command;

pub(in crate::launch) fn prepare_target(args: &[OsString]) -> io::Result<(Command, Vec<PathBuf>)> {
    let name = &args[0];
    let target = if name.as_bytes().contains(&b'/') {
        resolve_executable(Path::new(name))
    } else {
        let path = std::env::var_os("PATH").unwrap_or_else(|| "/usr/bin:/bin".into());
        std::env::split_paths(&path)
            .find_map(|dir| resolve_executable(&dir.join(name)).ok())
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no executable found on PATH"))
    }?;

    // Darwin examines up to IMG_SHSIZE (512) bytes for the shebang. Read only
    // that prefix before Seatbelt applies; the launcher never opens the script
    // for the target to inherit.
    let mut prefix = Vec::new();
    File::options()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(&target)
        .and_then(|file| file.take(512).read_to_end(&mut prefix))?;
    let mut reads = vec![target.clone()];
    if let Some(line) = prefix.strip_prefix(b"#!") {
        let rest = line
            .split(|&byte| matches!(byte, b'#' | b'\n'))
            .next()
            .unwrap_or_default();
        let path = rest
            .split(|&byte| matches!(byte, b' ' | b'\t'))
            .find(|word| !word.is_empty())
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "missing shebang interpreter")
            })?;
        let interpreter = resolve_executable(Path::new(OsStr::from_bytes(path)))?;
        reads.push(interpreter);
    }

    // Use the same path for permission and exec instead of performing another
    // PATH search after some entries have become inaccessible.
    let mut command = Command::new(target);
    command.arg0(name).args(&args[1..]);
    Ok((command, reads))
}

fn resolve_executable(path: &Path) -> io::Result<PathBuf> {
    let target = path.canonicalize()?;
    let name = CString::new(target.as_os_str().as_bytes())?;
    if !target.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "target is not a regular file",
        ));
    }
    // SAFETY: name is a live NUL-terminated CString for the duration of access.
    if unsafe { libc::access(name.as_ptr(), libc::X_OK) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(target)
}
