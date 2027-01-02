use super::*;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Barrier;
use windows_sys::Win32::Foundation::{
    CompareObjectHandles, DuplicateHandle, SetHandleInformation, DUPLICATE_SAME_ACCESS,
    ERROR_BROKEN_PIPE, HANDLE, HANDLE_FLAG_INHERIT,
};
use windows_sys::Win32::Storage::FileSystem::{GetFileType, FILE_TYPE_PIPE};
use windows_sys::Win32::System::Pipes::PeekNamedPipe;
use windows_sys::Win32::System::Threading::GetCurrentProcess;

pub(crate) fn pipe_witness() {
    println!(
        "{} {} {} {}",
        std::process::id(),
        io::stdin().as_raw_handle() as usize,
        io::stdout().as_raw_handle() as usize,
        io::stderr().as_raw_handle() as usize,
    );
    io::stdout().flush().unwrap();
    assert_eq!(io::stdin().read(&mut [0]).unwrap(), 0);
}

pub(crate) fn foreign_probe() {
    let mut line = String::new();
    if io::stdin().read_line(&mut line).unwrap() == 0 {
        return;
    }
    let mut mask = 0;
    for (index, value) in line.split_whitespace().enumerate() {
        let value: usize = value.parse().unwrap();
        // SAFETY: GetFileType also accepts probes of unknown slots; an absent
        // slot reports FILE_TYPE_UNKNOWN instead of a pipe.
        if unsafe { GetFileType(value as HANDLE) } == FILE_TYPE_PIPE {
            mask |= 1 << index;
        }
    }
    println!("{mask}");
    io::stdout().flush().unwrap();
    assert_eq!(io::stdin().read(&mut [0]).unwrap(), 0);
}

pub(crate) fn no_pipes_in_concurrent_commands() {
    let directory = tempfile::tempdir().unwrap();
    let options = options(directory.path());
    let executable = std::env::current_exe().unwrap();
    check_probe_inherits_a_fixture(&executable);
    let mut warm = start("read", &options);
    drop(warm.stdin.take());
    assert_success(&mut warm);
    drop(warm);

    for _ in 0..12 {
        let together = Barrier::new(5);
        let started = AtomicBool::new(false);
        let (mut helper, commands) = std::thread::scope(|scope| {
            let workers: Vec<_> = (0..4)
                .map(|_| {
                    scope.spawn(|| {
                        together.wait();
                        let mut commands = Vec::new();
                        // Keep spawning through image and profile setup, not
                        // just at the beginning of the launch. Keep the probes
                        // alive so a transient inheritance is still visible.
                        for _ in 0..32 {
                            commands.push(foreign_command(&executable));
                            if started.load(Ordering::Acquire) {
                                break;
                            }
                        }
                        commands
                    })
                })
                .collect();
            together.wait();
            let args = [OsStr::new("--helper"), OsStr::new("pipe-witness")];
            let helper = start_confined_helper(&executable, &args, &options);
            started.store(true, Ordering::Release);
            let commands = workers
                .into_iter()
                .flat_map(|worker| worker.join().unwrap())
                .collect::<Vec<_>>();
            (helper.unwrap(), commands)
        });
        check_pipes(&mut helper, commands);
    }
}

fn foreign_command(executable: &Path) -> Child {
    Command::new(executable)
        .arg("--foreign-probe")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap()
}

fn check_probe_inherits_a_fixture(executable: &Path) {
    let (reader, _writer) = io::pipe().unwrap();
    let raw = reader.as_raw_handle();
    // SAFETY: this test is the only owner of the dedicated fixture pipe.
    assert_ne!(
        unsafe { SetHandleInformation(raw, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) },
        0
    );
    let mut command = foreign_command(executable);
    assert_eq!(probe(&mut command, [raw as usize; 3]), 7);
    let process = open_for_probe(command.id());
    let inherited = copy_handle(process.as_raw_handle(), raw as usize).unwrap();
    assert_ne!(
        unsafe { CompareObjectHandles(raw, inherited.as_raw_handle()) },
        0
    );
    drop(command.stdin.take());
    assert!(command.wait().unwrap().success());
}

fn check_pipes(helper: &mut ConfinedHelper, mut commands: Vec<Child>) {
    let mut line = String::new();
    BufReader::new(&helper.stdout).read_line(&mut line).unwrap();
    let values: Vec<usize> = line
        .split_whitespace()
        .map(|value| value.parse().unwrap())
        .collect();
    let [pid, input, output, error] = values[..] else {
        panic!("bad pipe witness: {line}")
    };
    let handles = [input, output, error];
    let child = open_for_probe(pid.try_into().unwrap());
    let expected = handles.map(|value| copy_handle(child.as_raw_handle(), value).unwrap());
    for command in &mut commands {
        assert!(command.try_wait().unwrap().is_none());
        let mask = probe(command, handles);
        let foreign = open_for_probe(command.id());
        for (index, (&slot, expected)) in handles.iter().zip(&expected).enumerate() {
            // An inherited handle has the same value as in the source table.
            // A foreign process may have an unrelated object at that value.
            if mask & (1 << index) != 0 {
                let actual = copy_handle(foreign.as_raw_handle(), slot).unwrap();
                assert_eq!(
                    unsafe {
                        CompareObjectHandles(expected.as_raw_handle(), actual.as_raw_handle())
                    },
                    0,
                    "unrelated Command inherited helper pipe at stdio index {index}"
                );
            }
        }
    }
    drop(expected);

    drop(helper.stdin.take());
    let exit = helper
        .wait(Instant::now() + Duration::from_secs(2))
        .unwrap()
        .expect("helper did not see EOF while unrelated commands were alive");
    assert!(exit.status.success(), "{exit:?}");
    for pipe in [&helper.stdout, helper.stderr.as_ref().unwrap()] {
        let result = unsafe {
            PeekNamedPipe(
                pipe.as_raw_handle(),
                null_mut(),
                0,
                null_mut(),
                null_mut(),
                null_mut(),
            )
        };
        assert_eq!(
            result, 0,
            "an unrelated Command held a helper output pipe open"
        );
        assert_eq!(
            io::Error::last_os_error().raw_os_error(),
            Some(ERROR_BROKEN_PIPE as i32)
        );
    }
    for mut command in commands {
        assert!(command.try_wait().unwrap().is_none());
        drop(command.stdin.take());
        assert!(command.wait().unwrap().success());
    }
}

fn probe(command: &mut Child, [input, output, error]: [usize; 3]) -> u8 {
    writeln!(command.stdin.as_mut().unwrap(), "{input} {output} {error}").unwrap();
    let mut line = String::new();
    BufReader::new(command.stdout.as_mut().unwrap())
        .read_line(&mut line)
        .unwrap();
    line.trim()
        .parse()
        .expect("foreign pipe probe did not report a mask")
}

fn open_for_probe(pid: u32) -> OwnedHandle {
    let handle = unsafe { OpenProcess(PROCESS_DUP_HANDLE, 0, pid) };
    assert!(!handle.is_null(), "{}", io::Error::last_os_error());
    unsafe { OwnedHandle::from_raw_handle(handle) }
}

fn copy_handle(process: HANDLE, value: usize) -> Option<OwnedHandle> {
    let mut copy = null_mut();
    // SAFETY: DuplicateHandle validates the numeric probe in the other process;
    // a successful copy belongs to this process and is never inheritable.
    (unsafe {
        DuplicateHandle(
            process,
            value as HANDLE,
            GetCurrentProcess(),
            &mut copy,
            0,
            0,
            DUPLICATE_SAME_ACCESS,
        )
    } != 0)
        .then(|| unsafe { OwnedHandle::from_raw_handle(copy) })
}
