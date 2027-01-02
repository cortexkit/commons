use super::{open_files, OpenFileKind, SelfConfineError};
use crate::launch::seatbelt;
use std::fmt::Write as _;
use std::path::PathBuf;

// Socket allocation is not the network boundary: deny using a socket to
// reach another endpoint, and close the separate process-inspection policy.
const PROFILE: &str = "\
(version 1)
(deny default)
(deny network*)
(deny process-info*)
(deny system-fcntl)
(deny file-ioctl)
(allow signal (target self))
";

pub(crate) fn confine(readable: &[PathBuf]) -> Result<(), SelfConfineError> {
    let files = open_files().map_err(|detail| {
        SelfConfineError::SetupFailed("inventory open descriptors", detail.to_string())
    })?;
    // On a connected Unix socket, recvmsg can install a descriptor from a
    // peer without performing a new file open for Seatbelt to check.
    if files.iter().any(|file| file.kind == OpenFileKind::Socket) {
        return Err(SelfConfineError::InheritedSocket);
    }
    let mut profile = PROFILE.to_owned();
    for directory in readable {
        let path = seatbelt::escape_path(directory)
            .map_err(|detail| SelfConfineError::SetupFailed("render readable directory", detail))?;
        // Mapping a library is a separate action from executing a new process.
        writeln!(
            profile,
            "(allow file-read* file-map-executable (subpath \"{path}\"))"
        )
        .unwrap();
    }
    if !readable.is_empty() {
        // The loader hands a library's signature to the kernel and asks whether this
        // process may load it, both through fcntl. macOS 15 refuses the library otherwise.
        profile.push_str("(allow system-fcntl (fcntl-command F_ADDFILESIGS_RETURN F_CHECK_LV))\n");
    }
    seatbelt::apply_native(profile)
        .map_err(|detail| SelfConfineError::SetupFailed("apply the Seatbelt profile", detail))
}
