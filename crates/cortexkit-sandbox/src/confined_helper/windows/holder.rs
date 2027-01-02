use super::{
    check, job_contains, job_object, set_job_limits, Attributes, ConfineStartError, ConfineWall,
};
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{
    DuplicateHandle, DUPLICATE_SAME_ACCESS, HANDLE, WAIT_OBJECT_0,
};
use windows_sys::Win32::System::JobObjects::{
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK,
};
use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows_sys::Win32::System::Threading::*;

/// A suspended process whose handle table is private to this launch.
pub(super) struct Holder {
    process: OwnedHandle,
    job: Option<OwnedHandle>,
}

impl Holder {
    pub(super) fn start() -> Result<Self, ConfineStartError> {
        let pipes = |error| ConfineStartError::new(ConfineWall::Pipes, error);
        let mut executable = vec![0; 32768];
        // SAFETY: the buffer can hold the advertised number of UTF-16 units.
        let len = unsafe { GetSystemDirectoryW(executable.as_mut_ptr(), executable.len() as u32) };
        if len == 0 || len as usize >= executable.len() {
            return Err(pipes(io::Error::other(
                "could not find the Windows system directory",
            )));
        }
        executable.truncate(len as usize);
        executable.extend(r"\cmd.exe".encode_utf16().chain([0]));

        let job = job_object()?;
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        // The helper must leave this job even though Windows records the
        // holder as its parent. Only the holder dies when this handle closes.
        limits.BasicLimitInformation.LimitFlags =
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK;
        set_job_limits(&job, &limits, ConfineWall::Job)?;
        let jobs = [job.as_raw_handle()];
        let mut attributes = Attributes::new(1).map_err(pipes)?;
        attributes.add(PROC_THREAD_ATTRIBUTE_JOB_LIST, &jobs, ConfineWall::Job)?;

        let mut startup = STARTUPINFOEXW::default();
        startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        startup.lpAttributeList = attributes.as_ptr();
        let mut info = PROCESS_INFORMATION::default();
        let empty_environment = [0u16; 2];
        // SAFETY: all inputs are live. Windows attaches the kill-on-close job
        // at creation, so caller death cannot leave an unassigned process.
        check(unsafe {
            CreateProcessW(
                executable.as_ptr(),
                null_mut(),
                null(),
                null(),
                0,
                DETACHED_PROCESS
                    | CREATE_SUSPENDED
                    | CREATE_UNICODE_ENVIRONMENT
                    | EXTENDED_STARTUPINFO_PRESENT,
                empty_environment.as_ptr().cast(),
                null(),
                &startup.StartupInfo,
                &mut info,
            )
        })
        .map_err(|error| {
            pipes(io::Error::other(format!(
                "create suspended handle holder: {error}"
            )))
        })?;
        // SAFETY: both returned handles are owned. Discard the thread handle;
        // this process exists only to provide a table and is never resumed.
        let process = unsafe { OwnedHandle::from_raw_handle(info.hProcess) };
        drop(unsafe { OwnedHandle::from_raw_handle(info.hThread) });
        Ok(Self {
            process,
            job: Some(job),
        })
    }

    pub(super) fn process(&self) -> HANDLE {
        self.process.as_raw_handle()
    }

    pub(super) fn duplicate(&self, source: &impl AsRawHandle) -> io::Result<HANDLE> {
        let mut value = null_mut();
        // SAFETY: the handles are live. The returned number is valid only in
        // the holder's table, and Windows closes it when the holder dies.
        check(unsafe {
            DuplicateHandle(
                GetCurrentProcess(),
                source.as_raw_handle(),
                self.process(),
                &mut value,
                0,
                1,
                DUPLICATE_SAME_ACCESS,
            )
        })?;
        Ok(value)
    }

    pub(super) fn contains(&self, process: HANDLE) -> Result<bool, ConfineStartError> {
        job_contains(self.job.as_ref().unwrap().as_raw_handle(), process)
    }

    pub(super) fn finish(&mut self) -> Result<(), ConfineStartError> {
        if let Some(job) = self.job.take() {
            drop(job);
            // SAFETY: the process handle remains open until termination is observed.
            if unsafe { WaitForSingleObject(self.process(), INFINITE) } != WAIT_OBJECT_0 {
                return Err(ConfineStartError::new(
                    ConfineWall::Job,
                    io::Error::last_os_error(),
                ));
            }
        }
        Ok(())
    }
}

impl Drop for Holder {
    fn drop(&mut self) {
        let _ = self.finish();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::process::{Command, Stdio};

    #[test]
    fn confined_helper_holder_dies_with_caller() {
        const WITNESS: &str = "CORTEXKIT_TEST_SUSPENDED_HOLDER";
        if std::env::var_os(WITNESS).is_some() {
            let holder = Holder::start().unwrap();
            // SAFETY: this is the live suspended process owned by the holder.
            let pid = unsafe { GetProcessId(holder.process()) };
            println!("\nholder pid: {pid}");
            io::stdout().flush().unwrap();
            loop {
                std::thread::park();
            }
        }

        let (_, module) = module_path!().split_once("::").unwrap();
        let mut caller = Command::new(std::env::current_exe().unwrap())
            .args([
                "--nocapture",
                "--exact",
                &format!("{module}::confined_helper_holder_dies_with_caller"),
            ])
            .env(WITNESS, "1")
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let pid = BufReader::new(caller.stdout.take().unwrap())
            .lines()
            .find_map(|line| line.ok()?.strip_prefix("holder pid: ")?.parse::<u32>().ok())
            .expect("caller did not report its suspended holder");
        // SAFETY: opening a process by PID either returns a synchronizable
        // owned handle or null. Hold it across caller termination.
        let raw = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
        assert!(!raw.is_null(), "{}", io::Error::last_os_error());
        let holder = unsafe { OwnedHandle::from_raw_handle(raw) };
        assert_eq!(
            unsafe { WaitForSingleObject(holder.as_raw_handle(), 0) },
            windows_sys::Win32::Foundation::WAIT_TIMEOUT
        );
        caller.kill().unwrap();
        caller.wait().unwrap();
        assert_eq!(
            unsafe { WaitForSingleObject(holder.as_raw_handle(), 2000) },
            WAIT_OBJECT_0,
            "suspended holder survived the death of its caller"
        );
    }
}
