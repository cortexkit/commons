use std::ffi::OsStr;
use std::fmt;
use std::fs::File;
use std::io::{self, Read, Write};
use std::num::NonZeroU64;
use std::path::{Path, PathBuf};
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
    /// How long to wait for the helper's readiness message after starting it.
    pub ready_timeout: Duration,
}

impl ConfinedHelperOptions {
    pub fn new(memory_limit_bytes: NonZeroU64) -> Self {
        Self {
            memory_limit_bytes,
            cpu_time_limit: None,
            allow_dynamic_code: false,
            capture_stderr: false,
            windows_cache_dir: None,
            ready_timeout: Duration::from_secs(10),
        }
    }
}

/// The launch step that could not be established or verified.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ConfineWall {
    Platform,
    Program,
    ExecutableCache,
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

/// Start a trusted, shipped executable and wait until it has sealed itself.
///
/// `program` must be absolute. The executable, its startup code and `args` must
/// be trusted: the Unix executable starts before it calls [`ready_confined_helper`].
/// No streams are returned before readiness; never pass untrusted input in `args`.
/// On Windows the executable must be standalone and run with a static C runtime.
pub fn start_confined_helper(
    program: &Path,
    args: &[&OsStr],
    options: &ConfinedHelperOptions,
) -> Result<ConfinedHelper, ConfineStartError> {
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

    let mut helper = platform::start(program, args, options)?;
    let deadline = Instant::now()
        .checked_add(options.ready_timeout)
        .ok_or_else(|| {
            ConfineStartError::invalid(ConfineWall::Readiness, "readiness timeout is too large")
        })?;
    platform::readable(&helper.stdout, deadline)
        .and_then(|()| {
            let mut marker = [0];
            helper.stdout.read_exact(&mut marker)?;
            Ok(marker[0])
        })
        .map_err(|error| {
            let error = if error.kind() == io::ErrorKind::UnexpectedEof {
                let observe_exit = deadline.min(Instant::now() + Duration::from_millis(50));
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
        })
        .and_then(|marker| match marker {
            READY => Ok(helper),
            REFUSED => Err(ConfineStartError::new(
                platform::READY_WALL,
                io::Error::other("the helper refused confinement"),
            )),
            _ => Err(ConfineStartError::new(
                ConfineWall::Readiness,
                io::Error::new(io::ErrorKind::InvalidData, "invalid helper readiness byte"),
            )),
        })
}

/// Enter confinement on Unix or verify the AppContainer token on Windows, then
/// send the readiness byte. Call exactly once, before reading stdin or writing
/// stdout, and on Linux before creating threads. On any error, exit immediately.
pub fn ready_confined_helper() -> Result<(), ConfineStartError> {
    let result = platform::ready();
    let mut stdout = io::stdout().lock();
    let marker = if result.is_ok() { READY } else { REFUSED };
    let sent = stdout.write_all(&[marker]).and_then(|()| stdout.flush());
    result?;
    sent.map_err(|error| ConfineStartError::new(ConfineWall::Readiness, error))
}
