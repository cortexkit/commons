//! Starts the launcher as its callers do, and gives it servers to reach.

use cortexkit_sandbox::{ReadPolicy, SandboxOptionalRules, SandboxProfile};
use std::io::{self, PipeReader, Read, Seek, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::net::UnixListener;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

/// Folders for one test. `listed` is in the list, and the others aren't.
pub struct Folders {
    _directory: tempfile::TempDir,
    pub root: PathBuf,
}

impl Folders {
    pub fn new() -> Self {
        // An address has room for 107 bytes, so the path must be short.
        let directory = tempfile::tempdir_in("/tmp").unwrap();
        let root = directory.path().canonicalize().unwrap();
        for folder in ["listed", "listed2", "other"] {
            std::fs::create_dir(root.join(folder)).unwrap();
        }
        Self {
            _directory: directory,
            root,
        }
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }

    pub fn text(&self, name: &str) -> String {
        self.path(name).to_str().unwrap().into()
    }
}

/// A server that counts who connects, and closes every connection.
pub struct Server {
    accepted: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Server {
    pub fn at(path: &Path) -> Self {
        Self::on(UnixListener::bind(path).unwrap())
    }

    pub fn on(listener: UnixListener) -> Self {
        listener.set_nonblocking(true).unwrap();
        let (accepted, stop) = (
            Arc::new(AtomicUsize::new(0)),
            Arc::new(AtomicBool::new(false)),
        );
        let (count, stopped) = (accepted.clone(), stop.clone());
        let thread = std::thread::spawn(move || loop {
            // Asked before the last look, so that no connection is missed.
            let last = stopped.load(Ordering::SeqCst);
            while listener.accept().is_ok() {
                count.fetch_add(1, Ordering::SeqCst);
            }
            if last {
                return;
            }
            std::thread::sleep(Duration::from_millis(1));
        });
        Self {
            accepted,
            stop,
            thread: Some(thread),
        }
    }

    /// How many have connected until now. The server stops.
    pub fn count(mut self) -> usize {
        self.finish();
        self.accepted.load(Ordering::SeqCst)
    }

    fn finish(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            thread.join().unwrap();
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.finish();
    }
}

pub struct Launch {
    pub profile: SandboxProfile,
    pub rules: SandboxOptionalRules,
    pub kept: Option<OwnedFd>,
    pub channel: Option<OwnedFd>,
    /// Other standard streams than the usual ones, by number.
    pub standard: Vec<(i32, OwnedFd)>,
    /// Another failure channel than the pipe that the test reads.
    pub failure: Option<OwnedFd>,
    target: Vec<String>,
    environment: Vec<(String, String)>,
}

/// Every file is readable and writable, so only the rule under test refuses.
pub fn profile(root: &Path) -> SandboxProfile {
    let none = Vec::new;
    let mut profile = SandboxProfile::build(
        none(),
        none(),
        none(),
        none(),
        none(),
        none(),
        none(),
        root.to_owned(),
    )
    .unwrap();
    profile.reads = ReadPolicy::DenyList;
    profile
}

impl Launch {
    /// Launch a program with the folder `listed` in the list.
    pub fn program(folders: &Folders, target: &[&str]) -> Self {
        let mut rules = SandboxOptionalRules::default();
        rules.local_sockets = Some(vec![folders.path("listed")]);
        Self {
            profile: profile(&folders.root),
            rules,
            kept: None,
            channel: None,
            standard: Vec::new(),
            failure: None,
            target: target.iter().map(ToString::to_string).collect(),
            environment: vec![("CK_ROOT".into(), folders.text(""))],
        }
    }

    /// Launch a step of this program's own.
    pub fn step(folders: &Folders, step: &str) -> Self {
        let own = std::env::current_exe().unwrap();
        let own = own.to_str().unwrap();
        Self::program(
            folders,
            &[own, "--exact", "command", "--ignored", "--nocapture"],
        )
        .with("CK_COMMAND", step)
    }

    pub fn with(mut self, name: &str, value: &str) -> Self {
        self.environment.push((name.into(), value.into()));
        self
    }

    pub fn start(self) -> Running {
        self.start_after(|_| {})
    }

    pub fn start_after(self, prepare: impl FnOnce(&mut Command)) -> Running {
        let mut input = tempfile::tempfile().unwrap();
        serde_json::to_writer(&mut input, &self.rules.with_profile(&self.profile)).unwrap();
        input.flush().unwrap();
        input.rewind().unwrap();
        let (failure, tell) = io::pipe().unwrap();
        let tell = self.failure.unwrap_or_else(|| tell.into());
        let mut command = Command::new(env!("CARGO_BIN_EXE_ck-sandbox-launch"));
        command
            .args(["--profile-fd", &input.as_raw_fd().to_string()])
            .args(["--failure-fd", &tell.as_raw_fd().to_string()]);
        if let Some(kept) = &self.kept {
            command.args(["--keep-fd", &kept.as_raw_fd().to_string()]);
        }
        command.arg("--").args(&self.target).envs(self.environment);
        let inherited: [OwnedFd; 2] = [input.into(), tell];
        let (kept, channel) = (self.kept, self.channel);
        // SAFETY: the closure owns the descriptors through the start, and uses
        // only `fcntl`, which is allowed between fork and exec.
        unsafe {
            command.pre_exec(move || {
                for descriptor in inherited.iter().chain(&kept).chain(&channel) {
                    if libc::fcntl(descriptor.as_raw_fd(), libc::F_SETFD, 0) < 0 {
                        return Err(io::Error::last_os_error());
                    }
                }
                Ok(())
            });
        }
        // Not what this program was given: the launcher refuses some of it.
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (number, descriptor) in self.standard {
            match number {
                0 => command.stdin(descriptor),
                1 => command.stdout(descriptor),
                _ => command.stderr(descriptor),
            };
        }
        prepare(&mut command);
        let child = command.spawn().unwrap();
        // The command owns this process's copies of the descriptors.
        drop(command);
        Running { child, failure }
    }
}

pub struct Running {
    pub child: Child,
    pub failure: PipeReader,
}

pub struct Ended {
    pub status: ExitStatus,
    pub reason: String,
    pub output: String,
    pub report: String,
}

impl Running {
    pub fn end(mut self) -> Ended {
        let output = self.child.wait_with_output().unwrap();
        let mut reason = String::new();
        self.failure.read_to_string(&mut reason).unwrap();
        Ended {
            status: output.status,
            reason,
            output: String::from_utf8_lossy(&output.stdout).into(),
            report: String::from_utf8_lossy(&output.stderr).into(),
        }
    }

    pub fn succeed(self) -> Ended {
        let ended = self.end();
        assert_eq!(ended.reason, "", "{}", ended.report);
        assert!(
            ended.status.success(),
            "{}: {}{}",
            ended.status,
            ended.output,
            ended.report
        );
        assert!(
            ended
                .report
                .contains("sandbox-launch: local_sockets=served\n"),
            "{}",
            ended.report
        );
        ended
    }

    /// The launch must fail with this reason, before the command starts.
    pub fn refuse(self, reason: &str) -> String {
        let ended = self.end();
        assert_eq!(ended.reason, format!("{reason}\n"), "{}", ended.report);
        assert_eq!(ended.status.code(), Some(78), "{}", ended.report);
        assert_eq!(ended.output, "");
        ended.report
    }
}

/// Whether this machine lets the launcher start its service. A build server may
/// forbid its jobs a system call that the service needs. GitHub's machines don't,
/// so the tests must not pass there without having run.
pub fn service_works() -> bool {
    static WORKS: OnceLock<Result<(), String>> = OnceLock::new();
    let works = WORKS.get_or_init(|| {
        let folders = Folders::new();
        let ended = Launch::program(&folders, &["/bin/true"]).start().end();
        if ended.status.success() && ended.report.contains("local_sockets=served") {
            Ok(())
        } else {
            Err(format!("{} {}", ended.reason, ended.report))
        }
    });
    if let Err(why) = works {
        assert!(std::env::var_os("GITHUB_ACTIONS").is_none(), "{why}");
        eprintln!("skipped: this machine can't start the service: {why}");
    }
    works.is_ok()
}

/// Whether the kernel tells under which names sockets were bound. Without that the
/// rule goes by where a socket lies. GitHub's machines have it, so the tests must
/// not pass there without having run.
pub fn names_are_known() -> bool {
    static KNOWN: OnceLock<Result<(), String>> = OnceLock::new();
    let known = KNOWN.get_or_init(|| ask_for_names().map_err(|error| error.to_string()));
    if let Err(why) = known {
        assert!(std::env::var_os("GITHUB_ACTIONS").is_none(), "{why}");
        eprintln!("skipped: this kernel doesn't tell sockets' names (unix_diag): {why}");
    }
    known.is_ok()
}

/// The kernel's `nlmsghdr` with `unix_diag_req`, and with an error number.
#[repr(C)]
struct Question {
    header: libc::nlmsghdr,
    family: [u8; 4],
    states: u32,
    inode: u32,
    show: u32,
    cookie: [u32; 2],
}
#[repr(C)]
struct Answer {
    header: libc::nlmsghdr,
    error: i32,
}

/// Ask for the names of all sockets that listen, and look only at how the answer
/// starts.
fn ask_for_names() -> io::Result<()> {
    const SOCK_DIAG_BY_FAMILY: u16 = 20;
    const LISTENING: u32 = 1 << 10;
    let header = libc::nlmsghdr {
        nlmsg_len: size_of::<Question>() as u32,
        nlmsg_type: SOCK_DIAG_BY_FAMILY,
        nlmsg_flags: (libc::NLM_F_REQUEST | libc::NLM_F_DUMP) as u16,
        nlmsg_seq: 0,
        nlmsg_pid: 0,
    };
    let question = Question {
        header,
        family: [libc::AF_UNIX as u8, 0, 0, 0],
        states: LISTENING,
        inode: 0,
        show: 1,
        cookie: [0; 2],
    };
    let mut answer = Answer { header, error: 0 };
    let done = |answer: isize| match answer {
        ..0 => Err(io::Error::last_os_error()),
        _ => Ok(()),
    };
    // SAFETY: the calls are told the sizes of `question` and `answer`, which outlive
    // them. The new descriptor is checked before it is taken over.
    unsafe {
        let kind = libc::SOCK_RAW | libc::SOCK_CLOEXEC;
        let socket = libc::socket(libc::AF_NETLINK, kind, libc::NETLINK_SOCK_DIAG);
        done(socket as isize)?;
        let socket = OwnedFd::from_raw_fd(socket);
        let (from, size) = (&raw const question, size_of::<Question>());
        done(libc::send(socket.as_raw_fd(), from.cast(), size, 0))?;
        let (to, size) = (&raw mut answer, size_of::<Answer>());
        done(libc::recv(socket.as_raw_fd(), to.cast(), size, 0))?;
    }
    if i32::from(answer.header.nlmsg_type) == libc::NLMSG_ERROR {
        return Err(io::Error::from_raw_os_error(-answer.error));
    }
    Ok(())
}

/// Wait for something that must happen soon.
pub fn soon(what: &str, mut happened: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !happened() {
        assert!(Instant::now() < deadline, "{what} didn't happen");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Whether the process exists, also as one that nobody has cleared away. `/proc`
/// can hide the service, which lets nobody look at it.
pub fn exists(process: libc::pid_t) -> bool {
    // SAFETY: signal 0 is never delivered.
    unsafe { libc::kill(process, 0) == 0 }
}

/// Whether the process still runs. One that has ended may wait for whoever has to
/// clear it away.
pub fn runs(process: libc::pid_t) -> bool {
    std::fs::read_to_string(format!("/proc/{process}/stat"))
        .is_ok_and(|text| !text.rsplit(')').next().unwrap().starts_with(" Z"))
}

/// The contents of a file that a step writes in one piece under another name.
pub fn told(path: &Path) -> String {
    soon(&format!("{}", path.display()), || path.exists());
    std::fs::read_to_string(path).unwrap()
}
