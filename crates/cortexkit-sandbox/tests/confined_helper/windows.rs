use super::*;
use std::ffi::OsString;
use std::io::{BufRead, BufReader};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::{null, null_mut};
use windows_sys::core::{s, w};
use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, INVALID_HANDLE_VALUE, WAIT_OBJECT_0};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_GENERIC_READ, FILE_GENERIC_WRITE, OPEN_EXISTING, PIPE_ACCESS_DUPLEX,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows_sys::Win32::System::Pipes::{CreateNamedPipeW, PIPE_REJECT_REMOTE_CLIENTS};
use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, HKEY_CURRENT_USER, KEY_READ,
};
use windows_sys::Win32::System::Threading::{
    OpenProcess, TerminateProcess, WaitForSingleObject, PROCESS_DUP_HANDLE, PROCESS_TERMINATE,
    PROCESS_VM_READ,
};

#[path = "windows/inheritance.rs"]
mod private_pipes;
pub(super) use private_pipes::{foreign_probe, no_pipes_in_concurrent_commands, pipe_witness};

pub(super) fn boundaries() {
    let directory = tempfile::tempdir().unwrap();
    let fixture_name = directory.path().file_name().unwrap().to_string_lossy();
    let pipe = format!(r"\\.\pipe\cortexkit-helper-{fixture_name}");
    let name: Vec<_> = pipe.encode_utf16().chain([0]).collect();
    // SAFETY: name is terminated. A null security descriptor grants ordinary
    // same-user access, not an AppContainer capability.
    let host_pipe = unsafe {
        CreateNamedPipeW(
            name.as_ptr(),
            PIPE_ACCESS_DUPLEX,
            PIPE_REJECT_REMOTE_CLIENTS,
            1,
            4096,
            4096,
            0,
            null(),
        )
    };
    assert_ne!(
        host_pipe,
        INVALID_HANDLE_VALUE,
        "{}",
        io::Error::last_os_error()
    );
    let _host_pipe = unsafe { OwnedHandle::from_raw_handle(host_pipe) };
    let pid = std::process::id().to_string();
    // Confirm the two OS objects exist and are accessible to the caller, so a
    // stale name or a noninteractive runner cannot silently satisfy these checks.
    assert!(sees_process(std::process::id()));
    let process =
        unsafe { OpenProcess(PROCESS_VM_READ | PROCESS_DUP_HANDLE, 0, std::process::id()) };
    assert!(!process.is_null());
    let _process = unsafe { OwnedHandle::from_raw_handle(process) };
    let mut helper = start_confined_helper(
        &std::env::current_exe().unwrap(),
        &[
            OsStr::new("--helper"),
            OsStr::new("windows-boundaries"),
            OsStr::new(&pid),
            OsStr::new(&pipe),
        ],
        &options(directory.path()),
    )
    .unwrap();
    assert_success(&mut helper);
}

pub(super) fn probe(args: &[OsString]) {
    let pid: u32 = args[0].to_str().unwrap().parse().unwrap();
    let pipe: Vec<_> = args[1]
        .to_str()
        .unwrap()
        .encode_utf16()
        .chain([0])
        .collect();
    let mut key = null_mut();
    // SAFETY: the tested name and out pointer are valid. A returned key must be closed.
    let result = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, w!("Software"), 0, KEY_READ, &mut key) };
    if result == 0 {
        unsafe { RegCloseKey(key) };
        panic!("LPAC could open the host user registry hive");
    }
    let other = unsafe { OpenProcess(PROCESS_VM_READ | PROCESS_DUP_HANDLE, 0, pid) };
    assert!(
        other.is_null(),
        "LPAC obtained a powerful caller process handle"
    );
    assert_eq!(
        io::Error::last_os_error().raw_os_error(),
        Some(ERROR_ACCESS_DENIED as i32)
    );
    let global_pipe = unsafe {
        CreateFileW(
            pipe.as_ptr(),
            FILE_GENERIC_READ | FILE_GENERIC_WRITE,
            0,
            null(),
            OPEN_EXISTING,
            0,
            null_mut(),
        )
    };
    assert_eq!(
        global_pipe, INVALID_HANDLE_VALUE,
        "LPAC opened a host named pipe"
    );
    probe_ui();
    assert!(
        !sees_process(pid),
        "LPAC could enumerate the caller through Toolhelp"
    );
}

pub(super) fn probe_network(targets: [std::net::SocketAddr; 2]) {
    use windows_sys::Win32::Networking::WinSock::{
        WSACleanup, WSAStartup, WSADATA, WSAEACCES, WSASYSCALLFAILURE,
    };
    let mut data = WSADATA::default();
    // Rust's Winsock initialization asserts success, whereas zero-capability
    // LPAC may be unable even to initialize the network provider catalogue.
    let result = unsafe { WSAStartup(0x0202, &mut data) };
    match result {
        WSASYSCALLFAILURE | WSAEACCES => {}
        0 => {
            probe_tcp(targets);
            unsafe { WSACleanup() };
        }
        _ => panic!("unexpected Winsock initialization result: {result}"),
    }
}

pub(super) fn mitigations() {
    let directory = tempfile::tempdir().unwrap();
    let executable = std::env::current_exe().unwrap();
    for (allow, mode) in [(false, "no-jit"), (true, "jit")] {
        let mut options = options(directory.path());
        options.allow_dynamic_code = allow;
        let mut helper = start_confined_helper(
            &executable,
            &[
                OsStr::new("--helper"),
                OsStr::new("windows-mitigations"),
                OsStr::new(mode),
            ],
            &options,
        )
        .unwrap();
        assert_success(&mut helper);
    }
}

pub(super) fn probe_mitigations(jit: bool) {
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, GetProcessMitigationPolicy, ProcessChildProcessPolicy,
        ProcessDynamicCodePolicy, ProcessExtensionPointDisablePolicy, ProcessFontDisablePolicy,
        ProcessImageLoadPolicy, ProcessStrictHandleCheckPolicy, ProcessSystemCallDisablePolicy,
    };

    for (name, policy, mask, expected) in [
        ("no child processes", ProcessChildProcessPolicy, 1, 1),
        (
            "prohibit dynamic code",
            ProcessDynamicCodePolicy,
            1,
            u32::from(!jit),
        ),
        (
            "no extension points",
            ProcessExtensionPointDisablePolicy,
            1,
            1,
        ),
        ("no non-system fonts", ProcessFontDisablePolicy, 1, 1),
        (
            "no remote or low-integrity images",
            ProcessImageLoadPolicy,
            3,
            3,
        ),
        ("strict handle checks", ProcessStrictHandleCheckPolicy, 1, 1),
        ("no Win32k calls", ProcessSystemCallDisablePolicy, 1, 1),
    ] {
        let mut flags = 0u32;
        // SAFETY: each selected Win32 mitigation information class returns one DWORD.
        assert_ne!(
            unsafe {
                GetProcessMitigationPolicy(
                    GetCurrentProcess(),
                    policy,
                    (&mut flags as *mut u32).cast(),
                    size_of_val(&flags),
                )
            },
            0,
            "{name}: {}",
            io::Error::last_os_error()
        );
        assert_eq!(flags & mask, expected, "{name}");
    }
}

pub(super) fn inheritance() {
    use windows_sys::Win32::Foundation::{DuplicateHandle, DUPLICATE_SAME_ACCESS};
    use windows_sys::Win32::Storage::FileSystem::{GetFileType, FILE_TYPE_DISK};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("inheritance-probe");
    let sentinel = b"private fixture handle";
    std::fs::write(&path, sentinel).unwrap();
    let file = std::fs::File::open(path).unwrap();
    let current = unsafe { GetCurrentProcess() };
    let mut ambient = null_mut();
    // SAFETY: duplicate the live fixture file as an explicitly inheritable handle.
    assert_ne!(
        unsafe {
            DuplicateHandle(
                current,
                file.as_raw_handle(),
                current,
                &mut ambient,
                0,
                1,
                DUPLICATE_SAME_ACCESS,
            )
        },
        0
    );
    let _ambient = unsafe { OwnedHandle::from_raw_handle(ambient) };
    let mut helper = start("handle-observe", &options(directory.path()));
    let mut pid = String::new();
    BufReader::new(&helper.stdout).read_line(&mut pid).unwrap();
    let child = unsafe { OpenProcess(PROCESS_DUP_HANDLE, 0, pid.trim().parse().unwrap()) };
    assert!(!child.is_null(), "{}", io::Error::last_os_error());
    let _child = unsafe { OwnedHandle::from_raw_handle(child) };
    let mut returned = null_mut();
    // Check from the caller: deliberately testing an invalid handle from within
    // the helper could terminate it under the strict-handle mitigation.
    if unsafe {
        DuplicateHandle(
            child,
            ambient,
            current,
            &mut returned,
            0,
            0,
            DUPLICATE_SAME_ACCESS,
        )
    } != 0
    {
        let owned = unsafe { OwnedHandle::from_raw_handle(returned) };
        // A different file could occupy the numeric slot; don't call it a leak
        // unless it carries the fixture contents. Never read a possible pipe.
        if unsafe { GetFileType(owned.as_raw_handle()) } == FILE_TYPE_DISK {
            let mut probe = [0; 22];
            let mut file = std::fs::File::from(owned);
            if file.read_exact(&mut probe).is_ok() {
                assert_ne!(
                    &probe, sentinel,
                    "an unlisted file handle reached the helper"
                );
            }
        }
    }
    drop(helper.stdin.take());
    assert_success(&mut helper);
}

fn sees_process(pid: u32) -> bool {
    // SAFETY: this is a process-only snapshot; success returns a handle to close.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return false;
    }
    let _snapshot_owner = unsafe { OwnedHandle::from_raw_handle(snapshot) };
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    // SAFETY: the live snapshot and struct match the Toolhelp calling convention.
    unsafe {
        if Process32FirstW(snapshot, &mut entry) != 0 {
            loop {
                if entry.th32ProcessID == pid {
                    return true;
                }
                if Process32NextW(snapshot, &mut entry) == 0 {
                    break;
                }
            }
        }
    }
    false
}

pub(super) fn assert_no_holder() {
    let _ = check_holder_snapshot(None);
}

fn check_holder_snapshot(helper: Option<u32>) -> Option<u32> {
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    assert_ne!(
        snapshot,
        INVALID_HANDLE_VALUE,
        "{}",
        io::Error::last_os_error()
    );
    let _snapshot = unsafe { OwnedHandle::from_raw_handle(snapshot) };
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    assert_ne!(unsafe { Process32FirstW(snapshot, &mut entry) }, 0);
    let mut parent = None;
    loop {
        if helper == Some(entry.th32ProcessID) {
            parent = Some(entry.th32ParentProcessID);
        }
        if entry.th32ParentProcessID == std::process::id() {
            let len = entry.szExeFile.iter().position(|&unit| unit == 0).unwrap();
            let name = String::from_utf16_lossy(&entry.szExeFile[..len]);
            assert!(
                !name.eq_ignore_ascii_case("cmd.exe"),
                "handle holder {} is still alive",
                entry.th32ProcessID
            );
        }
        if unsafe { Process32NextW(snapshot, &mut entry) } == 0 {
            break;
        }
    }
    parent
}

pub(super) fn holder_cleanup() {
    let directory = tempfile::tempdir().unwrap();
    let options = options(directory.path());
    let mut helper = start("handle-observe", &options);
    let mut pid = String::new();
    BufReader::new(&helper.stdout).read_line(&mut pid).unwrap();
    let parent = check_holder_snapshot(Some(pid.trim().parse().unwrap())).unwrap();
    assert_ne!(
        parent,
        std::process::id(),
        "Windows did not record the holder as parent"
    );
    drop(helper.stdin.take());
    assert_success(&mut helper);

    let invalid = directory.path().join("invalid.exe");
    std::fs::write(&invalid, "not an executable").unwrap();
    let error = start_confined_helper(&invalid, &[], &options).unwrap_err();
    assert_eq!(error.wall, ConfineWall::AppContainer, "{error}");
    assert_no_holder();

    let executable = std::env::current_exe().unwrap();
    for mode in ["no-ready", "incorrect-marker", "no-ready-hang"] {
        let mut options = options.clone();
        if mode == "no-ready-hang" {
            options.ready_timeout = Duration::from_millis(100);
        }
        let args = [OsStr::new("--helper"), OsStr::new(mode)];
        let error = start_confined_helper(&executable, &args, &options).unwrap_err();
        assert_eq!(error.wall, ConfineWall::Readiness, "{error}");
        assert_no_holder();
    }
}

fn probe_ui() {
    // Do not import user32 at startup: Win32k lockdown may forbid loading it.
    // If loading succeeds, test that user32 still cannot reach the clipboard.
    unsafe {
        let ui = LoadLibraryW(w!("user32.dll"));
        if !ui.is_null() {
            let clipboard = GetProcAddress(ui, s!("OpenClipboard")).unwrap();
            let clipboard = std::mem::transmute::<
                unsafe extern "system" fn() -> isize,
                unsafe extern "system" fn(*mut std::ffi::c_void) -> i32,
            >(clipboard);
            assert_eq!(clipboard(null_mut()), 0, "LPAC opened the clipboard");
            let desktop = GetProcAddress(ui, s!("GetDesktopWindow")).unwrap();
            let desktop = std::mem::transmute::<
                unsafe extern "system" fn() -> isize,
                unsafe extern "system" fn() -> *mut std::ffi::c_void,
            >(desktop);
            assert!(desktop().is_null(), "LPAC got a desktop window handle");
        }
    }
}

pub(super) fn profile_launcher(root: &Path) {
    let mut helper = start("profile-witness", &options(root));
    let mut reader = BufReader::new(&helper.stdout);
    for _ in 0..2 {
        let mut line = String::new();
        if reader.read_line(&mut line).unwrap() == 0 {
            drop(reader);
            assert_success(&mut helper);
            panic!("profile witness exited without reporting its data path");
        }
        print!("{line}");
    }
    io::stdout().flush().unwrap();
    loop {
        std::thread::park();
    }
}

pub(super) fn profile_witness() {
    let local_data = std::env::var_os("LOCALAPPDATA").unwrap();
    let witness = Path::new(&local_data).join("helper-witness.txt");
    std::fs::write(&witness, b"private helper data")
        .unwrap_or_else(|error| panic!("could not write profile witness at {witness:?}: {error}"));
    println!("{}", std::process::id());
    println!("{}", witness.to_str().unwrap());
    io::stdout().flush().unwrap();
    // Keep living after the streams close: only the job is expected to end it.
    loop {
        std::thread::park();
    }
}

pub(super) fn profile_recovery() {
    let directory = tempfile::tempdir().unwrap();
    let mut launcher = Launcher(
        std::process::Command::new(std::env::current_exe().unwrap())
            .arg("--profile-launcher")
            .arg(directory.path())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut lines = BufReader::new(launcher.0.stdout.take().unwrap()).lines();
    let pid: u32 = lines
        .next()
        .expect("launcher did not provide a child PID")
        .unwrap()
        .parse()
        .unwrap();
    let witness = std::path::PathBuf::from(
        lines
            .next()
            .expect("launcher did not provide a profile witness path")
            .unwrap(),
    );
    assert!(
        witness.is_file(),
        "the helper did not write in its own profile"
    );
    let root = directory.path().join("cache");
    let marker = std::fs::read_dir(&root)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.extension().is_some_and(|ext| ext == "lease"))
        .expect("no live profile lease");
    // SYNCHRONIZE obtains a waitable handle before the launcher dies. That
    // avoids a false positive if the process exits and its PID is reused.
    let child = unsafe { OpenProcess(0x0010_0000 | PROCESS_TERMINATE, 0, pid) };
    assert!(!child.is_null(), "{}", io::Error::last_os_error());
    let _child_handle = unsafe { OwnedHandle::from_raw_handle(child) };
    launcher.0.kill().unwrap();
    launcher.0.wait().unwrap();
    let ended = unsafe { WaitForSingleObject(child, 30_000) } == WAIT_OBJECT_0;
    if !ended {
        // Clean up the observed helper even if kill-on-close was not enforced.
        unsafe { TerminateProcess(child, 1) };
    }
    assert!(ended, "the job survived its caller");
    assert!(
        marker.exists(),
        "killing the caller did not exercise stale recovery"
    );
    let mut replacement = start("read", &options(directory.path()));
    drop(replacement.stdin.take());
    assert_success(&mut replacement);
    drop(replacement);
    assert!(!marker.exists(), "stale profile lease was not cleaned up");
    assert!(
        !witness.exists(),
        "the dead helper's profile contents remain"
    );
    assert!(
        !std::fs::read_dir(root).unwrap().any(|entry| entry
            .unwrap()
            .path()
            .extension()
            .is_some_and(|ext| ext == "lease")),
        "normal drop left a profile lease behind"
    );
}

struct Launcher(std::process::Child);

impl Drop for Launcher {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[cfg(feature = "test-support")]
pub(super) fn standalone() {
    let directory = tempfile::tempdir().unwrap();
    let exe = Path::new(env!("CARGO_BIN_EXE_confined-helper-test-fixture"));
    let mut options = options(directory.path());
    options.capture_stderr = false;
    let mut helper = start_confined_helper(exe, &[], &options).unwrap();
    assert!(helper.stderr.is_none());
    let mut input = helper.stdin.take().unwrap();
    input.write_all(b"echo").unwrap();
    drop(input);
    let mut output = Vec::new();
    helper.stdout.read_to_end(&mut output).unwrap();
    assert_eq!(output, b"echo");
    assert!(helper.wait(deadline()).unwrap().unwrap().status.success());
}

pub(super) fn cache() {
    let directory = tempfile::tempdir().unwrap();
    let options = options(directory.path());
    let mut helper = start("read", &options);
    let entry = std::fs::read_dir(options.windows_cache_dir.as_ref().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.is_dir())
        .expect("no digest directory");
    let image = entry.join("helper.exe");
    assert!(
        std::fs::write(&image, b"corrupt image").is_err(),
        "live image was not pinned"
    );
    drop(helper.stdin.take());
    assert_success(&mut helper);
    drop(helper);
    std::fs::write(&image, b"corrupt image").unwrap();
    let error =
        start_confined_helper(&std::env::current_exe().unwrap(), &[], &options).unwrap_err();
    assert_eq!(error.wall, ConfineWall::ExecutableCache, "{error}");
    assert_eq!(error.source.kind(), io::ErrorKind::InvalidData, "{error}");
}
