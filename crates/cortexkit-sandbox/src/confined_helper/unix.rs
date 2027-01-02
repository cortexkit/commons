use super::*;

#[path = "unix/readable.rs"]
mod readable_directories;
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread;

pub(super) const READY_WALL: ConfineWall = ConfineWall::UnixSelfConfinement;

// Command transmits the raw OS error from pre_exec without allocating in the
// child. Reserve bits above errno's range to retain the failing setup step.
const PIPES: i32 = 1 << 16;
const MEMORY: i32 = 2 << 16;
const CPU: i32 = 3 << 16;
const LIFETIME: i32 = 4 << 16;

pub(super) fn start(
    program: &Path,
    args: &[&OsStr],
    options: &ConfinedHelperOptions,
) -> Result<ConfinedHelper, ConfineStartError> {
    let readable = readable_directories::prepare(options)?;
    let pipe_error = |error| ConfineStartError::new(ConfineWall::Pipes, error);
    // Rust uses pipe2(O_CLOEXEC) on Linux. On macOS the pipe and the flag
    // are separate operations; seal_descriptors still protects our own exec.
    let (stdin_peer, stdin) = io::pipe().map_err(pipe_error)?;
    options.check_cancelled()?;
    let (stdout, stdout_peer) = io::pipe().map_err(pipe_error)?;
    options.check_cancelled()?;
    let (stderr, stderr_peer) = if options.capture_stderr {
        let (reader, writer) = io::pipe().map_err(pipe_error)?;
        (Some(reader), Stdio::from(writer))
    } else {
        (None, Stdio::null())
    };
    #[cfg(test)]
    super::start_tests::after_pipes();
    options.check_cancelled()?;

    let memory = options.memory_limit_bytes.get();
    #[cfg(target_os = "linux")]
    if memory > libc::RLIM_INFINITY - 1 {
        return Err(ConfineStartError::invalid(
            ConfineWall::MemoryLimit,
            "memory limit is out of range",
        ));
    }
    let cpu = options
        .cpu_time_limit
        .map(|duration| {
            let seconds = duration
                .as_secs()
                .saturating_add(u64::from(duration.subsec_nanos() != 0));
            if seconds > libc::RLIM_INFINITY - 1 {
                return Err(ConfineStartError::invalid(
                    ConfineWall::CpuTimeLimit,
                    "CPU limit is out of range",
                ));
            }
            Ok(seconds)
        })
        .transpose()?;

    #[cfg(target_os = "linux")]
    let parent = std::process::id();
    let mut command = Command::new(program);
    command
        .args(args)
        .env_clear()
        .current_dir("/")
        .stdin(stdin_peer)
        .stdout(stdout_peer)
        .stderr(stderr_peer);
    for (index, directory) in readable.iter().enumerate() {
        command.env(readable_directories::variable(index), directory);
    }
    // SAFETY: the hook uses only kernel calls, stack data, and raw OS errors.
    // Keep Command's exec-status descriptor live until exec, but do not pass it on.
    unsafe {
        command.pre_exec(move || {
            #[cfg(target_os = "linux")]
            lifetime(parent)?;
            seal_descriptors()?;
            #[cfg(target_os = "linux")]
            limit(libc::RLIMIT_AS, memory, memory, MEMORY)?;
            if let Some(seconds) = cpu {
                limit(libc::RLIMIT_CPU, seconds, seconds, CPU)?;
            }
            Ok(())
        });
    }
    options.check_cancelled()?;
    let process = command.spawn().map_err(spawn_error)?;
    let child = Child {
        state: Arc::new(Mutex::new(State {
            process,
            cpu,
            exit: None,
            stopped: None,
        })),
    };
    options.check_cancelled()?;
    #[cfg(target_os = "macos")]
    child.watch_resources(memory, options.cpu_time_limit)?;

    Ok(ConfinedHelper {
        stdin: Some(File::from(OwnedFd::from(stdin))),
        stdout: File::from(OwnedFd::from(stdout)),
        stderr: stderr.map(|reader| File::from(OwnedFd::from(reader))),
        child,
    })
}

fn spawn_error(error: io::Error) -> ConfineStartError {
    let errno = error.raw_os_error().unwrap_or_default();
    let wall = match errno & !0xffff {
        PIPES => ConfineWall::Pipes,
        MEMORY => ConfineWall::MemoryLimit,
        CPU => ConfineWall::CpuTimeLimit,
        LIFETIME => ConfineWall::Job,
        _ => return ConfineStartError::new(ConfineWall::Program, error),
    };
    ConfineStartError::new(wall, io::Error::from_raw_os_error(errno & 0xffff))
}

fn hook_error(stage: i32) -> io::Error {
    io::Error::from_raw_os_error(
        stage
            | io::Error::last_os_error()
                .raw_os_error()
                .unwrap_or(libc::EIO),
    )
}

#[cfg(all(target_os = "linux", target_env = "gnu"))]
type Resource = libc::__rlimit_resource_t;
#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
type Resource = libc::c_int;

fn limit(kind: Resource, soft: libc::rlim_t, hard: libc::rlim_t, stage: i32) -> io::Result<()> {
    let mut inherited = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: inherited is a valid out parameter; the new limits never raise an inherited limit.
    if unsafe { libc::getrlimit(kind, &mut inherited) } != 0 {
        return Err(hook_error(stage));
    }
    let limits = libc::rlimit {
        rlim_cur: soft.min(inherited.rlim_cur),
        rlim_max: hard.min(inherited.rlim_max),
    };
    if unsafe { libc::setrlimit(kind, &limits) } != 0 {
        return Err(hook_error(stage));
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn lifetime(parent: u32) -> io::Result<()> {
    // SAFETY: both prctl requests take scalar arguments. Check parentage after
    // arming the signal in case the caller vanished before the child got here.
    if unsafe { libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL, 0, 0, 0) } != 0 {
        return Err(hook_error(LIFETIME));
    }
    if unsafe { libc::getppid() } as u32 != parent {
        return Err(io::Error::from_raw_os_error(LIFETIME | libc::ESRCH));
    }
    if unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) } != 0 {
        return Err(hook_error(LIFETIME));
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn seal_descriptors() -> io::Result<()> {
    // SAFETY: close_range with CLOEXEC marks every non-stdio entry in this child.
    if unsafe {
        libc::syscall(
            libc::SYS_close_range,
            3u32,
            u32::MAX,
            libc::CLOSE_RANGE_CLOEXEC,
        )
    } != 0
    {
        return Err(hook_error(PIPES));
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn seal_descriptors() -> io::Result<()> {
    // PROC_PIDLISTFDS is a syscall wrapper. Enumerate in the forked child so an
    // fd opened by a concurrent parent thread cannot escape the inventory. A
    // full buffer may be truncated: refuse rather than guessing which fds exist.
    let mut descriptors = [libc::proc_fdinfo {
        proc_fd: 0,
        proc_fdtype: 0,
    }; 1024];
    let size = size_of_val(&descriptors);
    // SAFETY: the syscall writes an integral number of entries within this buffer.
    let count = unsafe {
        libc::proc_pidinfo(
            libc::getpid(),
            libc::PROC_PIDLISTFDS,
            0,
            descriptors.as_mut_ptr().cast(),
            size as i32,
        )
    };
    if count <= 0 {
        return Err(hook_error(PIPES));
    }
    let count = count as usize;
    if count >= size || !count.is_multiple_of(size_of::<libc::proc_fdinfo>()) {
        return Err(io::Error::from_raw_os_error(PIPES | libc::EOVERFLOW));
    }
    for descriptor in &descriptors[..count / size_of::<libc::proc_fdinfo>()] {
        // SAFETY: fcntl changes only the child's descriptor flags.
        if descriptor.proc_fd > 2
            && unsafe { libc::fcntl(descriptor.proc_fd, libc::F_SETFD, libc::FD_CLOEXEC) } < 0
        {
            return Err(hook_error(PIPES));
        }
    }
    Ok(())
}

pub(super) fn ready() -> Result<bool, ConfineStartError> {
    let error = |source| ConfineStartError::new(READY_WALL, source);
    let inventory = crate::open_files().map_err(error)?;
    if inventory.iter().any(|file| file.number > 2) {
        return Err(error(io::Error::other(
            "the helper has non-stdio descriptors open",
        )));
    }
    readable_directories::confine()
}

pub(super) fn readable(pipe: &File, deadline: Instant) -> io::Result<()> {
    let mut descriptor = libc::pollfd {
        fd: pipe.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let millis = remaining
            .as_millis()
            .saturating_add(u128::from(!remaining.is_zero()));
        let millis = i32::try_from(millis).unwrap_or(i32::MAX);
        // SAFETY: descriptor identifies a live fd and the array has one entry.
        match unsafe { libc::poll(&mut descriptor, 1, millis) } {
            value if value > 0 => return Ok(()),
            0 if Instant::now() >= deadline => return Err(io::ErrorKind::TimedOut.into()),
            0 => continue,
            _ => {
                let error = io::Error::last_os_error();
                if error.kind() != io::ErrorKind::Interrupted {
                    return Err(error);
                }
            }
        }
    }
}

#[derive(Debug)]
pub(super) struct Child {
    state: Arc<Mutex<State>>,
}

impl Child {
    pub(super) fn wait(&mut self, deadline: Instant) -> io::Result<Option<ConfinedHelperExit>> {
        loop {
            if let Some(exit) = self.state.lock().unwrap().reap(false)? {
                return Ok(Some(exit));
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Ok(None);
            }
            thread::sleep(remaining.min(Duration::from_millis(5)));
        }
    }

    pub(super) fn kill(&mut self) -> io::Result<()> {
        self.state
            .lock()
            .unwrap()
            .kill(ConfinedHelperEndReason::Killed)
    }

    #[cfg(target_os = "macos")]
    fn watch_resources(&self, memory: u64, cpu: Option<Duration>) -> Result<(), ConfineStartError> {
        let monitoring = |error| ConfineStartError::new(ConfineWall::MemoryLimit, error);
        {
            let mut state = self.state.lock().unwrap();
            match state.resource_usage() {
                Ok(usage) if usage.ri_phys_footprint > memory => {
                    return Err(monitoring(io::Error::other(
                        "initial footprint exceeds the memory limit",
                    )));
                }
                Ok(_) => {}
                Err(error) => {
                    if let Ok(Some(exit)) = state.reap(false) {
                        return Err(ConfineStartError::new(
                            ConfineWall::Readiness,
                            io::Error::other(format!(
                                "helper exited before confirming confinement: {}",
                                exit.status
                            )),
                        ));
                    }
                    return Err(monitoring(error));
                }
            }
        }
        let state = Arc::downgrade(&self.state);
        thread::Builder::new()
            .name("helper-resources".into())
            .spawn(move || {
                let mut checked_cpu = Instant::now();
                loop {
                    thread::sleep(Duration::from_millis(50));
                    let Some(state) = state.upgrade() else { break };
                    let mut state = state.lock().unwrap();
                    if !matches!(state.reap(false), Ok(None)) {
                        break;
                    }
                    let usage = match state.resource_usage() {
                        Ok(usage) => usage,
                        Err(_) => {
                            // Never continue a live helper without its monitor.
                            let _ = state.kill(ConfinedHelperEndReason::Killed);
                            break;
                        }
                    };
                    if usage.ri_phys_footprint > memory {
                        let _ = state.kill(ConfinedHelperEndReason::MemoryLimit);
                        break;
                    }
                    if checked_cpu.elapsed() >= Duration::from_millis(250) {
                        checked_cpu = Instant::now();
                        // Without a clock to convert with, the kernel's own
                        // limit still ends the helper, rounded up to a second.
                        let used = cpu_time(&usage);
                        if cpu.zip(used).is_some_and(|(budget, used)| used >= budget) {
                            let _ = state.kill(ConfinedHelperEndReason::TimeLimit);
                            break;
                        }
                    }
                }
            })
            .map_err(monitoring)?;
        Ok(())
    }
}

impl Drop for Child {
    fn drop(&mut self) {
        let mut state = self.state.lock().unwrap();
        if state.kill(ConfinedHelperEndReason::Killed).is_ok() {
            let _ = state.reap(true);
        }
    }
}

#[derive(Debug)]
struct State {
    process: std::process::Child,
    cpu: Option<u64>,
    exit: Option<ConfinedHelperExit>,
    stopped: Option<ConfinedHelperEndReason>,
}

impl State {
    fn reap(&mut self, block: bool) -> io::Result<Option<ConfinedHelperExit>> {
        if self.exit.is_some() {
            return Ok(self.exit);
        }
        let options = if block { 0 } else { libc::WNOHANG };
        let mut status = 0;
        // SAFETY: wait4 fills usage when it returns the positive child PID. The
        // state lock prevents the monitor and caller from reaping independently.
        let usage = loop {
            let mut usage = std::mem::MaybeUninit::<libc::rusage>::uninit();
            match unsafe {
                libc::wait4(
                    self.process.id() as i32,
                    &mut status,
                    options,
                    usage.as_mut_ptr(),
                )
            } {
                0 => return Ok(None),
                pid if pid > 0 => break unsafe { usage.assume_init() },
                _ => {
                    let error = io::Error::last_os_error();
                    if error.kind() != io::ErrorKind::Interrupted {
                        return Err(error);
                    }
                }
            }
        };
        let status = std::process::ExitStatus::from_raw(status);
        let micros =
            |time: libc::timeval| i128::from(time.tv_sec) * 1_000_000 + i128::from(time.tv_usec);
        let used = micros(usage.ru_utime) + micros(usage.ru_stime);
        // Linux stops a program by the timer ticks it was charged with, and
        // reports the time that it really ran, which can be a little less.
        const TICKS: i128 = 250_000;
        let over_cpu = self
            .cpu
            .is_some_and(|seconds| used + TICKS >= i128::from(seconds) * 1_000_000);
        let reason = match (status.signal(), self.stopped) {
            (Some(libc::SIGKILL), Some(reason)) => reason,
            (Some(libc::SIGXCPU | libc::SIGKILL), _) if over_cpu => {
                ConfinedHelperEndReason::TimeLimit
            }
            _ => ConfinedHelperEndReason::Ended,
        };
        self.exit = Some(ConfinedHelperExit { reason, status });
        Ok(self.exit)
    }

    fn kill(&mut self, reason: ConfinedHelperEndReason) -> io::Result<()> {
        if self.reap(false)?.is_none() && self.stopped.is_none() {
            self.process.kill()?;
            self.stopped = Some(reason);
        }
        Ok(())
    }

    #[cfg(target_os = "macos")]
    fn resource_usage(&self) -> io::Result<libc::rusage_info_v0> {
        let mut usage = std::mem::MaybeUninit::<libc::rusage_info_v0>::uninit();
        // SAFETY: the buffer and selected flavor refer to the same struct, and
        // the process remains owned and unreaped under the state lock.
        if unsafe {
            libc::proc_pid_rusage(
                self.process.id() as i32,
                libc::RUSAGE_INFO_V0,
                usage.as_mut_ptr().cast(),
            )
        } != 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(unsafe { usage.assume_init() })
    }
}

/// The kernel counts these times in Mach clock ticks, not in nanoseconds. On an
/// Apple chip one tick is about 41.7 ns; only on Intel are the two the same.
#[cfg(target_os = "macos")]
fn cpu_time(usage: &libc::rusage_info_v0) -> Option<Duration> {
    #[repr(C)]
    struct Timebase {
        numerator: u32,
        denominator: u32,
    }
    extern "C" {
        fn mach_timebase_info(info: *mut Timebase) -> libc::c_int;
    }
    let mut base = Timebase {
        numerator: 0,
        denominator: 0,
    };
    // SAFETY: the call fills the structure, which has the layout that it expects.
    if unsafe { mach_timebase_info(&mut base) } != 0 || base.denominator == 0 {
        return None;
    }
    let ticks = u128::from(usage.ri_user_time) + u128::from(usage.ri_system_time);
    let nanos = ticks * u128::from(base.numerator) / u128::from(base.denominator);
    Some(Duration::from_nanos(
        u64::try_from(nanos).unwrap_or(u64::MAX),
    ))
}

#[cfg(target_os = "macos")]
#[test]
fn cpu_time_is_in_real_time_units() {
    let own = || {
        let mut usage = std::mem::MaybeUninit::<libc::rusage>::uninit();
        // SAFETY: the call fills the structure for this process.
        assert_eq!(
            unsafe { libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) },
            0
        );
        let usage = unsafe { usage.assume_init() };
        let time = |at: libc::timeval| {
            Duration::from_secs(at.tv_sec as u64) + Duration::from_micros(at.tv_usec as u64)
        };
        time(usage.ru_utime) + time(usage.ru_stime)
    };
    while own() < Duration::from_millis(300) {
        std::hint::black_box(0);
    }
    let before = own();
    let mut usage = std::mem::MaybeUninit::<libc::rusage_info_v0>::uninit();
    // SAFETY: the buffer and the flavor name the same structure.
    assert_eq!(
        unsafe {
            libc::proc_pid_rusage(
                libc::getpid(),
                libc::RUSAGE_INFO_V0,
                usage.as_mut_ptr().cast(),
            )
        },
        0
    );
    let measured = cpu_time(&unsafe { usage.assume_init() }).unwrap();
    // The two readings come from different counters, so allow some slack. A
    // wrong unit would be off by a factor of forty.
    assert!(measured >= before / 2, "{measured:?} after {before:?}");
    assert!(measured <= own() * 2, "{measured:?} after {before:?}");
}
