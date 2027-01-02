use std::ffi::OsStr;
use std::fmt;
use std::fs::File;
use std::io::{self, Read, Write};
use std::num::NonZeroU64;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[cfg(all(windows, any(target_arch = "x86_64", target_arch = "aarch64")))]
#[path = "confined_helper/windows.rs"]
mod platform;
#[cfg(any(
    target_os = "macos",
    all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    )
))]
#[path = "confined_helper/unix.rs"]
mod platform;
#[cfg(not(any(
    all(windows, any(target_arch = "x86_64", target_arch = "aarch64")),
    target_os = "macos",
    all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    )
)))]
#[path = "confined_helper/unsupported.rs"]
mod platform;

#[cfg(all(
    test,
    any(
        all(windows, any(target_arch = "x86_64", target_arch = "aarch64")),
        target_os = "macos",
        all(
            target_os = "linux",
            any(target_arch = "x86_64", target_arch = "aarch64")
        )
    )
))]
#[path = "confined_helper/start_tests.rs"]
mod start_tests;

/// Resource limits and launch settings for a trusted helper program.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct ConfinedHelperOptions {
    /// Hard cap on committed memory on Windows or virtual address space on Linux.
    /// On macOS, the caller samples physical footprint and kills on breach.
    pub memory_limit_bytes: NonZeroU64,
    /// Optional CPU time cap, rounded up to the platform's unit.
    pub cpu_time_limit: Option<Duration>,
    /// On Windows, allow a JIT to create executable pages. Ignored on Unix.
    pub allow_dynamic_code: bool,
    /// Give the parent a separate stderr pipe instead of discarding it.
    pub capture_stderr: bool,
    /// Required on Windows: an absolute path to a dedicated executable cache.
    pub windows_cache_dir: Option<PathBuf>,
    /// Up to eight trusted, absolute directories to make readable and mappable.
    /// Empty leaves the default filesystem policy unchanged. Windows keeps a
    /// read/execute ACL entry on each folder; do not use this for secrets.
    ///
    /// On Linux with glibc older than 2.39, load libraries before calling
    /// [`ready_confined_helper`]. The sandbox does not allow the path-based
    /// stat calls used by glibc 2.33–2.38 for descriptor metadata. Rust's
    /// `File::metadata` can fail, but `std::fs::read` or `File::open` followed
    /// by `Read::read_to_end` can still read the file contents.
    pub readable: Vec<PathBuf>,
    /// How long to wait for the helper's readiness message after starting it.
    pub ready_timeout: Duration,
    /// Optional signal for cancelling startup. Set it to `true` and leave it set
    /// until startup returns. This does not stop a helper already returned.
    pub cancel: Option<Arc<AtomicBool>>,
}

impl ConfinedHelperOptions {
    pub fn new(memory_limit_bytes: NonZeroU64) -> Self {
        Self {
            memory_limit_bytes,
            cpu_time_limit: None,
            allow_dynamic_code: false,
            capture_stderr: false,
            windows_cache_dir: None,
            readable: Vec::new(),
            ready_timeout: Duration::from_secs(10),
            cancel: None,
        }
    }

    fn check_cancelled(&self) -> Result<(), ConfineStartError> {
        if self
            .cancel
            .as_ref()
            .is_some_and(|flag| flag.load(Ordering::Acquire))
        {
            return Err(ConfineStartError::new(
                ConfineWall::Cancelled,
                io::Error::new(io::ErrorKind::Interrupted, "helper startup was cancelled"),
            ));
        }
        Ok(())
    }
}

/// The launch step that could not be established or verified, or cancellation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ConfineWall {
    Platform,
    Program,
    ExecutableCache,
    /// Invalid readable directory, or its read-only grant could not be established.
    ReadableDirectories,
    Pipes,
    Environment,
    MemoryLimit,
    CpuTimeLimit,
    Job,
    AppContainer,
    ChildProcessPolicy,
    Mitigations,
    UnixSelfConfinement,
    Readiness,
    /// The caller stopped startup, rather than a launch wall refusing it.
    Cancelled,
}

#[derive(Debug)]
#[non_exhaustive]
pub struct ConfineStartError {
    pub wall: ConfineWall,
    pub source: io::Error,
}

impl ConfineStartError {
    fn new(wall: ConfineWall, source: io::Error) -> Self {
        Self { wall, source }
    }

    fn invalid(wall: ConfineWall, message: &'static str) -> Self {
        Self::new(wall, io::Error::new(io::ErrorKind::InvalidInput, message))
    }
}

impl fmt::Display for ConfineStartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "could not start confined helper ({:?}): {}",
            self.wall, self.source
        )
    }
}

impl std::error::Error for ConfineStartError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.source)
    }
}

/// Observed reason for termination, not a diagnosis of a failed allocation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ConfinedHelperEndReason {
    Ended,
    MemoryLimit,
    TimeLimit,
    Killed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub struct ConfinedHelperExit {
    pub reason: ConfinedHelperEndReason,
    pub status: std::process::ExitStatus,
}

/// Owns the confined process and its three possible streams. Drop kills and reaps it.
///
/// Take and close `stdin` to send EOF. Drive the input and output concurrently for
/// large transfers, and drain stderr too if captured. `wait` does not drain pipes.
/// Treat the helper's exit as the end of the session.
#[derive(Debug)]
pub struct ConfinedHelper {
    pub stdin: Option<File>,
    pub stdout: File,
    pub stderr: Option<File>,
    child: platform::Child,
}

impl ConfinedHelper {
    /// Return `None` if the deadline passes before the helper exits; do not kill it.
    pub fn wait(&mut self, deadline: Instant) -> io::Result<Option<ConfinedHelperExit>> {
        self.child.wait(deadline)
    }

    /// Request termination. Use `wait` to collect the exit status.
    pub fn kill(&mut self) -> io::Result<()> {
        self.child.kill()
    }
}

const READY: u8 = 0xc3;
const REFUSED: u8 = 0x3c;
const READY_WITH_READS: u8 = 0xc5;
const REFUSED_READS: u8 = 0x5c;
const MAX_READABLE_DIRECTORIES: usize = 8;

fn readable_error(path: &Path, cause: io::Error) -> ConfineStartError {
    ConfineStartError::new(
        ConfineWall::ReadableDirectories,
        io::Error::new(cause.kind(), format!("{}: {cause}", path.display())),
    )
}

/// Start a trusted, shipped executable and wait until it has sealed itself.
///
/// `program` must be absolute. The executable, its startup code and `args` must
/// be trusted: the Unix executable starts before it calls [`ready_confined_helper`].
/// No streams are returned before readiness; never pass untrusted input in `args`.
/// On Windows the executable must be standalone and run with a static C runtime.
///
/// Concurrent unrelated launches cannot inherit the helper's handles on Windows.
/// Linux creates the helper's descriptors atomically with close-on-exec. On
/// macOS the helper receives only its standard streams, but an unrelated launch
/// can inherit a pipe between its creation and setting close-on-exec.
///
/// Cancelling with [`ConfinedHelperOptions::cancel`] returns
/// [`ConfineWall::Cancelled`] after cleanup. Readiness waits check the signal
/// about every 40 ms; an OS call already in progress cannot be interrupted.
pub fn start_confined_helper(
    program: &Path,
    args: &[&OsStr],
    options: &ConfinedHelperOptions,
) -> Result<ConfinedHelper, ConfineStartError> {
    options.check_cancelled()?;
    if options.readable.len() > MAX_READABLE_DIRECTORIES {
        return Err(ConfineStartError::invalid(
            ConfineWall::ReadableDirectories,
            "at most eight readable directories may be named",
        ));
    }
    for path in &options.readable {
        options.check_cancelled()?;
        if !path.is_absolute() {
            return Err(readable_error(
                path,
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "directory path must be absolute",
                ),
            ));
        }
    }
    if !program.is_absolute() {
        return Err(ConfineStartError::invalid(
            ConfineWall::Program,
            "program must be absolute",
        ));
    }
    if options.cpu_time_limit.is_some_and(|time| time.is_zero()) {
        return Err(ConfineStartError::invalid(
            ConfineWall::CpuTimeLimit,
            "CPU limit must be positive",
        ));
    }
    if Instant::now().checked_add(options.ready_timeout).is_none() {
        return Err(ConfineStartError::invalid(
            ConfineWall::Readiness,
            "readiness timeout is too large",
        ));
    }

    let started = platform::start(program, args, options);
    options.check_cancelled()?;
    let mut helper = started?;
    let deadline = Instant::now()
        .checked_add(options.ready_timeout)
        .ok_or_else(|| {
            ConfineStartError::invalid(ConfineWall::Readiness, "readiness timeout is too large")
        })?;
    let marker = wait_readable(&helper.stdout, deadline, options)
        .and_then(|()| {
            let mut marker = [0];
            helper.stdout.read_exact(&mut marker)?;
            Ok(marker[0])
        })
        .map_err(|error| {
            let error = if error.kind() == io::ErrorKind::UnexpectedEof {
                let observe_exit = deadline.min(Instant::now() + Duration::from_millis(40));
                match helper.wait(observe_exit) {
                    Ok(Some(exit)) => io::Error::new(
                        error.kind(),
                        format!(
                            "helper exited before confirming confinement: {}",
                            exit.status
                        ),
                    ),
                    _ => error,
                }
            } else {
                error
            };
            ConfineStartError::new(ConfineWall::Readiness, error)
        });
    options.check_cancelled()?;
    let expected = if options.readable.is_empty() {
        READY
    } else {
        READY_WITH_READS
    };
    match marker? {
        marker if marker == expected => Ok(helper),
        REFUSED_READS | READY if !options.readable.is_empty() => Err(ConfineStartError::new(
            ConfineWall::ReadableDirectories,
            io::Error::other("the helper did not confirm the readable directories"),
        )),
        REFUSED => Err(ConfineStartError::new(
            platform::READY_WALL,
            io::Error::other("the helper refused confinement"),
        )),
        _ => Err(ConfineStartError::new(
            ConfineWall::Readiness,
            io::Error::new(io::ErrorKind::InvalidData, "invalid helper readiness byte"),
        )),
    }
}

fn wait_readable(
    pipe: &File,
    deadline: Instant,
    options: &ConfinedHelperOptions,
) -> io::Result<()> {
    loop {
        options.check_cancelled().map_err(|error| error.source)?;
        let next = if options.cancel.is_some() {
            deadline.min(Instant::now() + Duration::from_millis(40))
        } else {
            deadline
        };
        match platform::readable(pipe, next) {
            Err(error) if next < deadline && error.kind() == io::ErrorKind::TimedOut => continue,
            result => return result,
        }
    }
}

/// Enter confinement on Unix or verify the AppContainer token on Windows, then
/// send the readiness byte. Call exactly once, before reading stdin or writing
/// stdout, and on Linux before creating threads. On any error, exit immediately.
pub fn ready_confined_helper() -> Result<(), ConfineStartError> {
    let result = platform::ready();
    let mut stdout = io::stdout().lock();
    let marker = match &result {
        Ok(false) => READY,
        Ok(true) => READY_WITH_READS,
        Err(error) if error.wall == ConfineWall::ReadableDirectories => REFUSED_READS,
        Err(_) => REFUSED,
    };
    let sent = stdout.write_all(&[marker]).and_then(|()| stdout.flush());
    result?;
    sent.map_err(|error| ConfineStartError::new(ConfineWall::Readiness, error))
}
