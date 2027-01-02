use super::*;
use std::marker::PhantomData;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::ExitStatusExt;
use std::ptr::{null, null_mut};
use std::thread;
use windows_sys::Win32::Foundation::{
    ERROR_BROKEN_PIPE, HANDLE, INVALID_HANDLE_VALUE, WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::{SECURITY_CAPABILITIES, SID_AND_ATTRIBUTES};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_GENERIC_WRITE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows_sys::Win32::System::JobObjects::*;
use windows_sys::Win32::System::Pipes::PeekNamedPipe;
use windows_sys::Win32::System::SystemInformation::GetWindowsDirectoryW;
use windows_sys::Win32::System::SystemServices::SE_GROUP_ENABLED;
use windows_sys::Win32::System::Threading::*;

#[path = "windows/cache.rs"]
mod cache;
#[path = "windows/holder.rs"]
mod holder;
#[path = "windows/profile_lease.rs"]
mod profile_lease;
#[path = "windows/readable.rs"]
mod readable_directories;
#[path = "windows/token.rs"]
mod token;

pub(super) const READY_WALL: ConfineWall = ConfineWall::AppContainer;

// Values from winbase.h; windows-sys exports the attribute keys but not these masks.
const OPT_OUT_ALL_APPLICATION_PACKAGES: u32 = 1;
const CHILD_PROCESS_RESTRICTED: u32 = 1;
const STRICT_HANDLE_CHECKS: u64 = 1 << 24;
const WIN32K_SYSTEM_CALL_DISABLE: u64 = 1 << 28;
const EXTENSION_POINT_DISABLE: u64 = 1 << 32;
const PROHIBIT_DYNAMIC_CODE: u64 = 1 << 36;
const FONT_DISABLE: u64 = 1 << 48;
const IMAGE_LOAD_NO_REMOTE: u64 = 1 << 52;
const IMAGE_LOAD_NO_LOW_LABEL: u64 = 1 << 56;

pub(super) fn start(
    program: &Path,
    args: &[&OsStr],
    options: &ConfinedHelperOptions,
) -> Result<ConfinedHelper, ConfineStartError> {
    let (readable, folder_capabilities) = readable_directories::prepare(options)?;
    let expected_capabilities: Vec<_> = folder_capabilities
        .iter()
        .map(|capability| capability.text.as_str())
        .collect();
    let cache_dir = options.windows_cache_dir.as_deref().ok_or_else(|| {
        ConfineStartError::invalid(
            ConfineWall::ExecutableCache,
            "Windows requires a private cache directory",
        )
    })?;
    let image = cache::stage(program, cache_dir, options);
    options.check_cancelled()?;
    let image =
        image.map_err(|error| ConfineStartError::new(ConfineWall::ExecutableCache, error))?;
    let (lease, sid) = profile_lease::Lease::register(cache_dir, options)
        .map_err(|error| ConfineStartError::new(ConfineWall::AppContainer, error))?;
    options.check_cancelled()?;
    let mut line = command_line(image.path.as_os_str(), args)
        .map_err(|error| ConfineStartError::new(ConfineWall::Program, error))?;
    let executable = wide(image.path.as_os_str())
        .map_err(|error| ConfineStartError::new(ConfineWall::Program, error))?;
    let directory = wide(image.directory.as_os_str())
        .map_err(|error| ConfineStartError::new(ConfineWall::Environment, error))?;
    let environment = sid
        .local_data()
        .and_then(|path| environment(&path, &expected_capabilities))
        .map_err(|error| ConfineStartError::new(ConfineWall::Environment, error))?;

    options.check_cancelled()?;
    let (job, cpu_ticks) = new_job(options)?;
    let pipe_error = |error| ConfineStartError::new(ConfineWall::Pipes, error);
    options.check_cancelled()?;
    let mut holder = holder::Holder::start()?;
    options.check_cancelled()?;
    let (stdin_peer, stdin) = io::pipe().map_err(pipe_error)?;
    let (stdout, stdout_peer) = io::pipe().map_err(pipe_error)?;
    let input = holder.duplicate(&stdin_peer).map_err(pipe_error)?;
    let output = holder.duplicate(&stdout_peer).map_err(pipe_error)?;
    drop((stdin_peer, stdout_peer));
    let (stderr, errors) = if options.capture_stderr {
        let (reader, writer) = io::pipe().map_err(pipe_error)?;
        (Some(reader), holder.duplicate(&writer).map_err(pipe_error)?)
    } else {
        let null = null_output().map_err(pipe_error)?;
        (None, holder.duplicate(&null).map_err(pipe_error)?)
    };
    #[cfg(test)]
    super::start_tests::after_pipes();

    options.check_cancelled()?;
    let parent = holder.process();
    let handles = [input, output, errors];
    let mut capability_sids: Vec<_> = folder_capabilities
        .iter()
        .map(|capability| SID_AND_ATTRIBUTES {
            Sid: capability.sid(),
            Attributes: SE_GROUP_ENABLED as u32,
        })
        .collect();
    let capabilities = SECURITY_CAPABILITIES {
        AppContainerSid: sid.0,
        CapabilityCount: capability_sids.len() as u32,
        Capabilities: if capability_sids.is_empty() {
            null_mut()
        } else {
            capability_sids.as_mut_ptr()
        },
        ..Default::default()
    };
    let mitigations = STRICT_HANDLE_CHECKS
        | WIN32K_SYSTEM_CALL_DISABLE
        | EXTENSION_POINT_DISABLE
        | FONT_DISABLE
        | IMAGE_LOAD_NO_REMOTE
        | IMAGE_LOAD_NO_LOW_LABEL
        | if options.allow_dynamic_code {
            0
        } else {
            PROHIBIT_DYNAMIC_CODE
        };
    let jobs = [job.as_raw_handle()];
    let mut attributes =
        Attributes::new(7).map_err(|error| ConfineStartError::new(ConfineWall::Program, error))?;
    // Both the allowlist and the stdio slots name handles in the chosen parent.
    attributes.add(
        PROC_THREAD_ATTRIBUTE_PARENT_PROCESS,
        &parent,
        ConfineWall::Pipes,
    )?;
    attributes.add(
        PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
        &handles,
        ConfineWall::Pipes,
    )?;
    attributes.add(
        PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES,
        &capabilities,
        ConfineWall::AppContainer,
    )?;
    attributes.add(
        PROC_THREAD_ATTRIBUTE_ALL_APPLICATION_PACKAGES_POLICY,
        &OPT_OUT_ALL_APPLICATION_PACKAGES,
        ConfineWall::AppContainer,
    )?;
    attributes.add(
        PROC_THREAD_ATTRIBUTE_CHILD_PROCESS_POLICY,
        &CHILD_PROCESS_RESTRICTED,
        ConfineWall::ChildProcessPolicy,
    )?;
    attributes.add(
        PROC_THREAD_ATTRIBUTE_MITIGATION_POLICY,
        &mitigations,
        ConfineWall::Mitigations,
    )?;
    // Include the job in CreateProcess itself: killing the caller just after
    // creation cannot strand an unassigned suspended process.
    attributes.add(PROC_THREAD_ATTRIBUTE_JOB_LIST, &jobs, ConfineWall::Job)?;

    let mut startup = STARTUPINFOEXW::default();
    startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    startup.StartupInfo.hStdInput = handles[0];
    startup.StartupInfo.hStdOutput = handles[1];
    startup.StartupInfo.hStdError = handles[2];
    startup.lpAttributeList = attributes.as_ptr();
    let mut process = PROCESS_INFORMATION::default();
    options.check_cancelled()?;
    // SAFETY: all buffers and the attribute storage are live, and CreateProcessW
    // returns both handles to the suspended process only on success.
    check(unsafe {
        CreateProcessW(
            executable.as_ptr(),
            line.as_mut_ptr(),
            null(),
            null(),
            1,
            // Start without a console connection. CREATE_NO_WINDOW can still
            // involve console initialization that the AppContainer cannot use.
            DETACHED_PROCESS
                | CREATE_SUSPENDED
                | CREATE_UNICODE_ENVIRONMENT
                | EXTENDED_STARTUPINFO_PRESENT,
            environment.as_ptr().cast(),
            directory.as_ptr(),
            &startup.StartupInfo,
            &mut process,
        )
    })
    .map_err(|error| {
        ConfineStartError::new(
            ConfineWall::AppContainer,
            io::Error::other(format!("CreateProcessW: {error}")),
        )
    })?;
    drop(attributes);
    let (process, main_thread) = unsafe {
        (
            OwnedHandle::from_raw_handle(process.hProcess),
            OwnedHandle::from_raw_handle(process.hThread),
        )
    };
    let child = Child {
        job,
        process,
        time_limited: cpu_ticks.is_some(),
        killed: false,
        exit: None,
        _lease: lease,
        _image: image,
        _readable: readable,
    };
    if !job_contains(child.job.as_raw_handle(), child.process.as_raw_handle())? {
        // Do not rely on job cleanup in this case: assignment did not occur.
        unsafe { TerminateProcess(child.process.as_raw_handle(), 1) };
        return Err(ConfineStartError::new(
            ConfineWall::Job,
            io::Error::other("child is not in the job"),
        ));
    }
    if holder.contains(child.process.as_raw_handle())? {
        return Err(ConfineStartError::new(
            ConfineWall::Job,
            io::Error::other("helper unexpectedly inherited the handle holder's job"),
        ));
    }
    holder.finish()?;
    options.check_cancelled()?;
    token::verify(
        child.process.as_raw_handle(),
        Some(sid.0),
        &expected_capabilities,
    )
    .map_err(|error| ConfineStartError::new(ConfineWall::AppContainer, error))?;
    options.check_cancelled()?;
    // SAFETY: only this thread owns the handle of the still-suspended main thread.
    if unsafe { ResumeThread(main_thread.as_raw_handle()) } != 1 {
        return Err(ConfineStartError::new(
            ConfineWall::Program,
            io::Error::last_os_error(),
        ));
    }
    Ok(ConfinedHelper {
        stdin: Some(File::from(OwnedHandle::from(stdin))),
        stdout: File::from(OwnedHandle::from(stdout)),
        stderr: stderr.map(|reader| File::from(OwnedHandle::from(reader))),
        child,
    })
}

pub(super) fn ready() -> Result<bool, ConfineStartError> {
    let value = std::env::var(readable_directories::SID_ENV).ok();
    let expected: Vec<_> = value
        .as_deref()
        .map_or_else(Vec::new, |value| value.split(';').collect());
    // SAFETY: GetCurrentProcess returns a process pseudohandle for this process.
    token::verify(unsafe { GetCurrentProcess() }, None, &expected)
        .map_err(|error| ConfineStartError::new(READY_WALL, error))?;
    Ok(!expected.is_empty())
}

fn check(result: i32) -> io::Result<()> {
    if result == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

fn check_cancellation(options: &ConfinedHelperOptions) -> io::Result<()> {
    options.check_cancelled().map_err(|error| error.source)
}

fn null_output() -> io::Result<OwnedHandle> {
    // SAFETY: the constant Win32 device path is NUL-terminated.
    let handle = unsafe {
        CreateFileW(
            windows_sys::core::w!(r"\\.\NUL"),
            FILE_GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            null(),
            OPEN_EXISTING,
            0,
            null_mut(),
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

fn wide(value: &OsStr) -> io::Result<Vec<u16>> {
    let mut value: Vec<_> = value.encode_wide().collect();
    if value.contains(&0) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "interior NUL in Windows string",
        ));
    }
    value.push(0);
    Ok(value)
}

fn command_line(program: &OsStr, args: &[&OsStr]) -> io::Result<Vec<u16>> {
    // argv[0] uses the C runtime's executable-name rule, not its argument escaping.
    let name = wide(program)?;
    let quote = b'"' as u16;
    let slash = b'\\' as u16;
    if name.contains(&quote) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "quote in Windows executable path",
        ));
    }
    let mut line = vec![quote];
    line.extend_from_slice(&name[..name.len() - 1]);
    line.push(quote);
    for arg in args {
        line.extend([b' ' as u16, quote]);
        let mut slashes = 0;
        for unit in arg.encode_wide() {
            match unit {
                0 => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "interior NUL in Windows argument",
                    ))
                }
                x if x == slash => slashes += 1,
                x => {
                    // A quote after backslashes needs two for each literal
                    // backslash, then one to escape the quote itself.
                    line.extend(std::iter::repeat_n(
                        slash,
                        if x == quote { slashes * 2 + 1 } else { slashes },
                    ));
                    line.push(x);
                    slashes = 0;
                }
            }
        }
        line.extend(std::iter::repeat_n(slash, slashes * 2));
        line.push(quote);
    }
    line.push(0);
    Ok(line)
}

fn environment(local_data: &[u16], capabilities: &[&str]) -> io::Result<Vec<u16>> {
    let mut directory = vec![0; 32768];
    // SAFETY: the buffer is writable and its length is in UTF-16 code units.
    let len =
        unsafe { GetWindowsDirectoryW(directory.as_mut_ptr(), directory.len() as u32) } as usize;
    if len == 0 || len >= directory.len() {
        return Err(io::Error::other("could not obtain the Windows system root"));
    }
    // CreateProcess appends Packages/<profile>/AC itself. Starting with the
    // profile path would apply this redirection twice and produce a missing
    // directory in the child. Derive the base from the OS path, not caller env.
    let profile = PathBuf::from(std::ffi::OsString::from_wide(local_data));
    let base = profile
        .parent()
        .and_then(Path::parent)
        .filter(|packages| {
            profile
                .file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case("AC"))
                && packages
                    .file_name()
                    .is_some_and(|name| name.eq_ignore_ascii_case("Packages"))
        })
        .and_then(Path::parent)
        .ok_or_else(|| io::Error::other("unexpected AppContainer profile path layout"))?;
    let mut environment = Vec::new();
    if !capabilities.is_empty() {
        environment.extend(
            format!(
                "{}={}",
                readable_directories::SID_ENV,
                capabilities.join(";")
            )
            .encode_utf16(),
        );
        environment.push(0);
    }
    environment.extend("LOCALAPPDATA=".encode_utf16());
    environment.extend(base.as_os_str().encode_wide());
    environment.push(0);
    environment.extend("SystemRoot=".encode_utf16());
    environment.extend_from_slice(&directory[..len]);
    environment.push(0);
    for key in ["TEMP=", "TMP="] {
        environment.extend(key.encode_utf16());
        environment.extend_from_slice(local_data);
        environment.push(0);
    }
    environment.push(0);
    Ok(environment)
}

struct Attributes<'a> {
    storage: Vec<usize>,
    values: PhantomData<&'a ()>,
}

impl<'a> Attributes<'a> {
    fn new(count: u32) -> io::Result<Self> {
        let mut bytes = 0;
        // SAFETY: a null list asks the API for its required size.
        unsafe { InitializeProcThreadAttributeList(null_mut(), count, 0, &mut bytes) };
        if bytes == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut storage = vec![0usize; bytes.div_ceil(size_of::<usize>())];
        // SAFETY: storage is aligned and at least as large as the API reported.
        check(unsafe {
            InitializeProcThreadAttributeList(storage.as_mut_ptr().cast(), count, 0, &mut bytes)
        })?;
        Ok(Self {
            storage,
            values: PhantomData,
        })
    }

    fn as_ptr(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.storage.as_mut_ptr().cast()
    }

    fn add<T>(
        &mut self,
        attribute: u32,
        value: &'a T,
        wall: ConfineWall,
    ) -> Result<(), ConfineStartError> {
        // SAFETY: the initialized list owns storage and all values outlive it.
        check(unsafe {
            UpdateProcThreadAttribute(
                self.as_ptr(),
                0,
                attribute as usize,
                std::ptr::from_ref(value).cast(),
                size_of::<T>(),
                null_mut(),
                null_mut(),
            )
        })
        .map_err(|error| ConfineStartError::new(wall, error))
    }
}

impl Drop for Attributes<'_> {
    fn drop(&mut self) {
        // SAFETY: only new() constructs an initialized list.
        unsafe { DeleteProcThreadAttributeList(self.as_ptr()) };
    }
}

fn new_job(
    options: &ConfinedHelperOptions,
) -> Result<(OwnedHandle, Option<i64>), ConfineStartError> {
    let memory = usize::try_from(options.memory_limit_bytes.get()).map_err(|_| {
        ConfineStartError::invalid(ConfineWall::MemoryLimit, "memory limit is out of range")
    })?;
    let cpu = options
        .cpu_time_limit
        .map(|duration| {
            i64::try_from(duration.as_nanos().div_ceil(100)).map_err(|_| {
                ConfineStartError::invalid(ConfineWall::CpuTimeLimit, "CPU limit is out of range")
            })
        })
        .transpose()?;
    let job = job_object()?;
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.ActiveProcessLimit = 1;
    limits.BasicLimitInformation.LimitFlags =
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_ACTIVE_PROCESS;
    set_job_limits(&job, &limits, ConfineWall::Job)?;
    limits.JobMemoryLimit = memory;
    limits.BasicLimitInformation.LimitFlags |= JOB_OBJECT_LIMIT_JOB_MEMORY;
    set_job_limits(&job, &limits, ConfineWall::MemoryLimit)?;
    if let Some(ticks) = cpu {
        limits.BasicLimitInformation.PerJobUserTimeLimit = ticks;
        limits.BasicLimitInformation.LimitFlags |= JOB_OBJECT_LIMIT_JOB_TIME;
        set_job_limits(&job, &limits, ConfineWall::CpuTimeLimit)?;
    }
    Ok((job, cpu))
}

fn job_object() -> Result<OwnedHandle, ConfineStartError> {
    // SAFETY: null parameters create an unnamed, non-inheritable job.
    let job = unsafe { CreateJobObjectW(null(), null()) };
    if job.is_null() {
        return Err(ConfineStartError::new(
            ConfineWall::Job,
            io::Error::last_os_error(),
        ));
    }
    Ok(unsafe { OwnedHandle::from_raw_handle(job) })
}

fn job_contains(job: HANDLE, process: HANDLE) -> Result<bool, ConfineStartError> {
    let mut member = 0;
    // SAFETY: the process and job handles are live and member is writable.
    check(unsafe { IsProcessInJob(process, job, &mut member) })
        .map_err(|error| ConfineStartError::new(ConfineWall::Job, error))?;
    Ok(member != 0)
}

fn set_job_limits(
    job: &OwnedHandle,
    limits: &JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    wall: ConfineWall,
) -> Result<(), ConfineStartError> {
    // SAFETY: the information class matches the type and size of the live buffer.
    check(unsafe {
        SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            std::ptr::from_ref(limits).cast(),
            size_of_val(limits) as u32,
        )
    })
    .map_err(|error| ConfineStartError::new(wall, error))
}

pub(super) fn readable(pipe: &File, deadline: Instant) -> io::Result<()> {
    loop {
        let mut available = 0;
        // SAFETY: available is writable, and no other reader has the pipe yet.
        let result = check(unsafe {
            PeekNamedPipe(
                pipe.as_raw_handle(),
                null_mut(),
                0,
                null_mut(),
                &mut available,
                null_mut(),
            )
        });
        match result {
            Ok(()) if available > 0 => return Ok(()),
            Ok(()) => {}
            Err(error) if error.raw_os_error() == Some(ERROR_BROKEN_PIPE as i32) => {
                return Err(io::ErrorKind::UnexpectedEof.into())
            }
            Err(error) => return Err(error),
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        thread::sleep(remaining.min(Duration::from_millis(5)));
    }
}

const KILLED_EXIT_CODE: u32 = 0xc000_013a;

#[derive(Debug)]
pub(super) struct Child {
    job: OwnedHandle,
    process: OwnedHandle,
    time_limited: bool,
    killed: bool,
    exit: Option<ConfinedHelperExit>,
    _lease: profile_lease::Lease,
    _image: cache::Image,
    _readable: Vec<readable_directories::Directory>,
}

impl Child {
    pub(super) fn wait(&mut self, deadline: Instant) -> io::Result<Option<ConfinedHelperExit>> {
        if self.exit.is_some() {
            return Ok(self.exit);
        }
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let millis = remaining
                .as_nanos()
                .div_ceil(1_000_000)
                .min(u128::from(INFINITE - 1)) as u32;
            // SAFETY: process is an owned, synchronizable handle.
            match unsafe { WaitForSingleObject(self.process.as_raw_handle(), millis) } {
                WAIT_OBJECT_0 => break,
                WAIT_TIMEOUT if Instant::now() >= deadline => return Ok(None),
                WAIT_TIMEOUT => continue,
                WAIT_FAILED => return Err(io::Error::last_os_error()),
                _ => return Err(io::Error::other("unexpected process wait result")),
            }
        }
        let mut code = 0;
        // SAFETY: the process has terminated and code is writable.
        check(unsafe { GetExitCodeProcess(self.process.as_raw_handle(), &mut code) })?;
        // The job is signaled specifically on end-of-job time termination. An
        // ordinary exit code, even ERROR_NOT_ENOUGH_QUOTA, is not that evidence.
        let time_limit_hit = self.time_limited
            && unsafe { WaitForSingleObject(self.job.as_raw_handle(), 0) } == WAIT_OBJECT_0;
        let reason = if self.killed && code == KILLED_EXIT_CODE {
            ConfinedHelperEndReason::Killed
        } else if time_limit_hit {
            ConfinedHelperEndReason::TimeLimit
        } else {
            ConfinedHelperEndReason::Ended
        };
        self.exit = Some(ConfinedHelperExit {
            reason,
            status: std::process::ExitStatus::from_raw(code),
        });
        Ok(self.exit)
    }

    pub(super) fn kill(&mut self) -> io::Result<()> {
        if self.wait(Instant::now())?.is_none() {
            // SAFETY: the job is owned by the launcher and contains only this process.
            check(unsafe { TerminateJobObject(self.job.as_raw_handle(), KILLED_EXIT_CODE) })?;
            self.killed = true;
        }
        Ok(())
    }
}

impl Drop for Child {
    fn drop(&mut self) {
        if self.kill().is_ok() && self.exit.is_none() {
            // SAFETY: termination was accepted. Wait before releasing the executable pin.
            unsafe { WaitForSingleObject(self.process.as_raw_handle(), INFINITE) };
        }
        // Closing the last job handle also kills its members if termination failed.
    }
}
