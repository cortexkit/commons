use crate::FailureReason;
use std::ffi::{CString, OsStr, OsString};
use std::fs::File;
use std::io::Read;
use std::os::unix::{ffi::OsStrExt, fs::OpenOptionsExt, process::CommandExt};
use std::path::{Path, PathBuf};
use std::process::Command;

pub(in crate::launch) fn prepare_target(
    args: &[OsString],
) -> Result<(Command, Vec<PathBuf>), FailureReason> {
    let failed = FailureReason::TargetExecFailed;
    let name = &args[0];
    let target = if name.as_bytes().contains(&b'/') {
        resolve_executable(Path::new(name))
    } else {
        let path = std::env::var_os("PATH").unwrap_or_else(|| "/usr/bin:/bin".into());
        std::env::split_paths(&path).find_map(|dir| resolve_executable(&dir.join(name)))
    }
    .ok_or(failed)?;

    // Darwin examines up to IMG_SHSIZE (512) bytes for the shebang. Read only
    // that prefix before Seatbelt applies; the launcher never opens the script
    // for the target to inherit.
    let mut prefix = Vec::new();
    File::options()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(&target)
        .and_then(|file| file.take(512).read_to_end(&mut prefix))
        .map_err(|_| failed)?;
    let mut reads = vec![target.clone()];
    if let Some(line) = prefix.strip_prefix(b"#!") {
        let rest = line
            .split(|&byte| matches!(byte, b'#' | b'\n'))
            .next()
            .unwrap_or_default();
        let path = rest
            .split(|&byte| matches!(byte, b' ' | b'\t'))
            .find(|word| !word.is_empty())
            .ok_or(failed)?;
        let interpreter = resolve_executable(Path::new(OsStr::from_bytes(path))).ok_or(failed)?;
        reads.push(interpreter);
    }

    // Use the same path for permission and exec instead of performing another
    // PATH search after some entries have become inaccessible.
    let mut command = Command::new(target);
    command.arg0(name).args(&args[1..]);
    Ok((command, reads))
}

fn resolve_executable(path: &Path) -> Option<PathBuf> {
    let target = path.canonicalize().ok()?;
    let name = CString::new(target.as_os_str().as_bytes()).ok()?;
    (target.is_file() && unsafe { libc::access(name.as_ptr(), libc::X_OK) } == 0).then_some(target)
}
