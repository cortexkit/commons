use super::{open_files, OpenFileKind, SelfConfineError};
use crate::launch::seatbelt;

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

pub(super) fn confine() -> Result<(), SelfConfineError> {
    let files = open_files().map_err(|detail| {
        SelfConfineError::SetupFailed("inventory open descriptors", detail.to_string())
    })?;
    // On a connected Unix socket, recvmsg can install a descriptor from a
    // peer without performing a new file open for Seatbelt to check.
    if files.iter().any(|file| file.kind == OpenFileKind::Socket) {
        return Err(SelfConfineError::InheritedSocket);
    }
    seatbelt::apply_native(PROFILE.into())
        .map_err(|detail| SelfConfineError::SetupFailed("apply the Seatbelt profile", detail))
}
