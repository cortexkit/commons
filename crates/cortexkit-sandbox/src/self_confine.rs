use std::{fmt, io};

#[cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]
#[path = "self_confine/linux.rs"]
mod backend;
#[cfg(target_os = "macos")]
#[path = "self_confine/macos.rs"]
mod backend;

#[cfg(any(
    target_os = "macos",
    all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    )
))]
pub(crate) use backend::confine as confine_with_reads;

/// Proof that the confinement call succeeded. Dropping it does not lift confinement.
#[derive(Debug)]
#[non_exhaustive]
pub struct SelfConfined;

/// Why the process did not enter the requested confinement.
#[derive(Debug)]
#[non_exhaustive]
pub enum SelfConfineError {
    NotAvailable,
    MoreThanOneThread,
    /// macOS cannot prevent descriptor transfers over an already open Unix socket.
    InheritedSocket,
    /// A step in setting up confinement failed.
    SetupFailed(&'static str, String),
}

impl fmt::Display for SelfConfineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAvailable => f.write_str("Self-confinement is not available on this system."),
            Self::MoreThanOneThread => {
                f.write_str("Self-confinement on Linux requires exactly one thread.")
            }
            Self::InheritedSocket => {
                f.write_str("Self-confinement on macOS requires closing every open socket first.")
            }
            Self::SetupFailed(operation, detail) => write!(f, "Could not {operation}: {detail}."),
        }
    }
}

impl std::error::Error for SelfConfineError {}

/// The kind of resource an open Unix file descriptor represents.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum OpenFileKind {
    File,
    Pipe,
    Socket,
    Directory,
    Other,
}

/// The number, kind, and access mode of an existing descriptor.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub struct OpenFile {
    pub number: i32,
    pub kind: OpenFileKind,
    /// Whether the descriptor was opened for writing, not whether a write will succeed.
    pub writable: bool,
}

/// Give up access to paths, new network connections, and control of other processes, permanently.
///
/// Call this in a dedicated helper before reading any untrusted input. Audit
/// inherited descriptors and close those the helper should not be able to use.
/// This does not revoke capabilities already reachable through open descriptors
/// or existing mappings. On Linux the caller must be the only thread; newly
/// created threads inherit confinement. On macOS it applies to the whole process.
/// Keep the descriptor table stable during the call; macOS refuses to enter
/// confinement with any socket open, since an inherited socket might receive
/// new descriptors. Linux refuses new network sockets; macOS may allocate them,
/// but cannot use them to connect, bind, send, or receive network traffic.
/// On macOS, process existence and termination remain observable, and existing
/// parental rights to wait for a previously started child are not revoked.
///
/// On error, exit without processing input: some restrictions may already be
/// installed. On Windows this returns [`SelfConfineError::NotAvailable`]; limit
/// the process at launch instead.
pub fn confine_self_to_open_files() -> Result<SelfConfined, SelfConfineError> {
    #[cfg(any(
        target_os = "macos",
        all(
            target_os = "linux",
            any(target_arch = "x86_64", target_arch = "aarch64")
        )
    ))]
    {
        backend::confine(&[])?;
        Ok(SelfConfined)
    }
    #[cfg(not(any(
        target_os = "macos",
        all(
            target_os = "linux",
            any(target_arch = "x86_64", target_arch = "aarch64")
        )
    )))]
    Err(SelfConfineError::NotAvailable)
}

/// Inventory open descriptors by number before entering confinement.
///
/// For a stable inventory, don't open or close descriptors concurrently. The
/// inventory does not include descriptors used by the enumeration itself.
/// This is available on Linux and macOS, but not on Windows.
pub fn open_files() -> io::Result<Vec<OpenFile>> {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        #[cfg(target_os = "linux")]
        let directory = "/proc/self/fd";
        #[cfg(target_os = "macos")]
        let directory = "/dev/fd";

        // Drop the reader before looking up access modes, so its own entry
        // fails the first lookup with EBADF and does not appear in the result.
        let mut numbers = Vec::new();
        for entry in std::fs::read_dir(directory)? {
            if let Ok(number) = entry?.file_name().to_string_lossy().parse::<i32>() {
                numbers.push(number);
            }
        }
        numbers.sort_unstable();
        numbers
            .into_iter()
            .filter_map(|number| describe(number).transpose())
            .collect()
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "File descriptor inventory is not available on this system",
    ))
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn describe(number: i32) -> io::Result<Option<OpenFile>> {
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    // SAFETY: F_GETFL takes no third argument, and fstat initializes stat on success.
    let flags = unsafe { libc::fcntl(number, libc::F_GETFL) };
    if flags < 0 || unsafe { libc::fstat(number, stat.as_mut_ptr()) } != 0 {
        let error = io::Error::last_os_error();
        return if error.raw_os_error() == Some(libc::EBADF) {
            Ok(None)
        } else {
            Err(error)
        };
    }
    let kind = match unsafe { stat.assume_init() }.st_mode & libc::S_IFMT {
        libc::S_IFREG => OpenFileKind::File,
        libc::S_IFIFO => OpenFileKind::Pipe,
        libc::S_IFSOCK => OpenFileKind::Socket,
        libc::S_IFDIR => OpenFileKind::Directory,
        _ => OpenFileKind::Other,
    };
    Ok(Some(OpenFile {
        number,
        kind,
        writable: matches!(flags & libc::O_ACCMODE, libc::O_WRONLY | libc::O_RDWR),
    }))
}
