use super::*;
use std::ffi::OsString;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

#[cfg(windows)]
#[path = "readable/windows.rs"]
mod acl;

struct Fixture {
    _temp: tempfile::TempDir,
    base: PathBuf,
    readable: PathBuf,
    options: ConfinedHelperOptions,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        // macOS's TMPDIR may be spelled with the /var symlink. The API
        // requires the real path, not that otherwise equivalent spelling.
        let base = temp.path().canonicalize().unwrap();
        let readable = base.join("models");
        fs::create_dir(&readable).unwrap();
        fs::create_dir(readable.join("subdir")).unwrap();
        fs::write(readable.join("subdir/data"), b"recognize this").unwrap();
        let mut options = options(&base);
        options.readable.push(readable.clone());
        Self {
            _temp: temp,
            base,
            readable,
            options,
        }
    }

    fn run(&self, mode: &str, paths: &[&OsStr]) {
        let mut args = vec![
            OsStr::new("--helper"),
            OsStr::new("readable"),
            OsStr::new(mode),
            self.readable.as_os_str(),
        ];
        args.extend_from_slice(paths);
        let mut helper = launch(&args, &self.options).unwrap();
        assert_success(&mut helper);
    }
}

fn launch(
    args: &[&OsStr],
    options: &ConfinedHelperOptions,
) -> Result<ConfinedHelper, cortexkit_sandbox::ConfineStartError> {
    start_confined_helper(&std::env::current_exe().unwrap(), args, options)
}

pub(super) fn loads_library() {
    let fixture = Fixture::new();
    let source = fixture.base.join("fixture.rs");
    fs::write(
        &source,
        "#[no_mangle] pub extern \"C\" fn helper_library_value() -> u32 { 42 }",
    )
    .unwrap();
    let library = fixture
        .readable
        .join(format!("helper_fixture{}", std::env::consts::DLL_SUFFIX));
    let mut compiler = Command::new("rustc");
    compiler.args([
        "--crate-name",
        "helper_fixture",
        "--crate-type=cdylib",
        "--edition=2021",
        "-C",
        "panic=abort",
    ]);
    #[cfg(windows)]
    compiler.args(["-C", "target-feature=+crt-static"]);
    let output = compiler
        .arg(source)
        .arg("-o")
        .arg(&library)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        library_value(&library),
        42,
        "fixture library must work without confinement"
    );
    fixture.run("load", &[library.as_os_str()]);
}

pub(super) fn refuses_mutation() {
    let fixture = Fixture::new();
    fixture.run("mutate", &[]);
    assert_eq!(
        fs::read(fixture.readable.join("subdir/data")).unwrap(),
        b"recognize this"
    );
    assert!(!fixture.readable.join("new").exists());
    assert!(!fixture.readable.join("renamed").exists());
}

pub(super) fn refuses_other_paths() {
    let fixture = Fixture::new();
    let sibling = fixture.base.join("sibling");
    fs::write(&sibling, b"outside").unwrap();
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).unwrap();
    let home = tempfile::NamedTempFile::new_in(home).unwrap();
    assert!(fs::File::open(home.path()).is_ok());
    fixture.run("outside", &[sibling.as_os_str(), home.path().as_os_str()]);
}

pub(super) fn refuses_program_start() {
    let fixture = Fixture::new();
    let executable = fixture
        .readable
        .join(format!("program{}", std::env::consts::EXE_SUFFIX));
    fs::copy(std::env::current_exe().unwrap(), &executable).unwrap();
    let args = ["--helper", "no-ready"];
    assert!(Command::new(&executable)
        .args(args)
        .status()
        .unwrap()
        .success());
    fixture.run("spawn", &[executable.as_os_str()]);
}

pub(super) fn still_denies_network() {
    let fixture = Fixture::new();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    assert!(std::net::TcpStream::connect(address).is_ok());
    fixture.run("network", &[OsStr::new(&address.to_string())]);
}

pub(super) fn probe(args: &[OsString]) {
    let directory = Path::new(&args[1]);
    let data = directory.join("subdir/data");
    match args[0].to_str().unwrap() {
        "load" => {
            let names: Vec<_> = fs::read_dir(directory)
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .collect();
            assert!(names.iter().any(|name| name == "subdir"));
            assert_eq!(fs::read(data).unwrap(), b"recognize this");
            assert_eq!(library_value(Path::new(&args[2])), 42);
        }
        "mutate" => {
            assert_eq!(fs::read(&data).unwrap(), b"recognize this");
            assert!(
                fs::OpenOptions::new()
                    .write(true)
                    .truncate(true)
                    .open(&data)
                    .is_err(),
                "opened for writing"
            );
            assert!(
                fs::File::create_new(directory.join("new")).is_err(),
                "created a file"
            );
            assert!(
                fs::rename(&data, directory.join("renamed")).is_err(),
                "renamed a file"
            );
            assert!(fs::remove_file(&data).is_err(), "deleted a file");
        }
        "outside" => {
            assert!(
                fs::read_dir(directory.parent().unwrap()).is_err(),
                "listed an ancestor"
            );
            for path in &args[2..] {
                assert!(fs::File::open(path).is_err(), "opened {path:?}");
            }
        }
        "spawn" => {
            assert!(fs::File::open(&args[2]).is_ok());
            if let Ok(mut child) = Command::new(&args[2])
                .args(["--helper", "no-ready"])
                .spawn()
            {
                let _ = child.wait();
                panic!("started a program from the readable directory");
            }
        }
        "network" => {
            let loopback = args[2].to_str().unwrap().parse().unwrap();
            let external = "1.1.1.1:443".parse().unwrap();
            #[cfg(windows)]
            windows::probe_network([loopback, external]);
            #[cfg(not(windows))]
            super::probe_tcp([loopback, external]);
        }
        "cannot-read" => {
            assert!(
                fs::File::open(data).is_err(),
                "opened a directory from a different start"
            );
        }
        _ => panic!("unknown readable-directory probe"),
    }
}

pub(super) fn refuses_invalid_paths() {
    let mut fixture = Fixture::new();
    let link = fixture.base.join("alias");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&fixture.readable, &link).unwrap();
    #[cfg(windows)]
    {
        // The DOS spelling is accepted by mklink, including on runners that
        // don't allow unprivileged creation of symbolic links.
        let dos = |path: &Path| {
            path.to_str()
                .unwrap()
                .trim_start_matches(r"\\?\")
                .to_owned()
        };
        let result = Command::new("cmd.exe")
            .args(["/d", "/c", "mklink", "/j"])
            .arg(dos(&link))
            .arg(dos(&fixture.readable))
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
    }
    let shared = fixture.base.join("shared");
    fs::create_dir(&shared).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&shared, fs::Permissions::from_mode(0o777)).unwrap();
    }
    #[cfg(windows)]
    acl::allow_everyone_to_write(&shared);

    for (path, reason) in [
        (PathBuf::from("relative"), "absolute"),
        (fixture.base.join("missing"), "existing"),
        (link.join("subdir"), "point or file type"),
        (shared, "writ"),
    ] {
        fixture.options.readable = vec![path.clone()];
        let error = launch(
            &[OsStr::new("--helper"), OsStr::new("no-ready")],
            &fixture.options,
        )
        .unwrap_err();
        assert_eq!(error.wall, ConfineWall::ReadableDirectories, "{error}");
        let detail = error.to_string();
        assert!(detail.contains(&path.display().to_string()), "{detail}");
        let reason = match reason {
            "point or file type" if cfg!(unix) => "symlink",
            _ => reason,
        };
        assert!(detail.contains(reason), "expected {reason:?} in {detail:?}");
    }
    fixture.options.readable = vec![fixture.readable.clone(); 9];
    let args = [OsStr::new("--helper"), OsStr::new("legacy-ready")];
    let error = launch(&args, &fixture.options).unwrap_err();
    assert_eq!(error.wall, ConfineWall::ReadableDirectories, "{error}");
    assert!(error.to_string().contains("at most eight"));

    fixture.options.readable.truncate(1);
    let error = launch(&args, &fixture.options).unwrap_err();
    assert_eq!(error.wall, ConfineWall::ReadableDirectories, "{error}");
    assert!(error.to_string().contains("did not confirm"));
}

#[cfg(unix)]
fn library_value(library: &Path) -> u32 {
    use std::ffi::{CStr, CString};
    use std::os::unix::ffi::OsStrExt;
    let path = CString::new(library.as_os_str().as_bytes()).unwrap();
    // SAFETY: the name is live and terminated. The test only loads its own fixture.
    unsafe {
        let module = libc::dlopen(path.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL);
        if module.is_null() {
            let reason = libc::dlerror();
            assert!(!reason.is_null(), "dlopen failed without a diagnostic");
            panic!(
                "dlopen({library:?}): {}",
                CStr::from_ptr(reason).to_string_lossy()
            );
        }
        let symbol = libc::dlsym(module, c"helper_library_value".as_ptr());
        assert!(!symbol.is_null());
        let function: extern "C" fn() -> u32 = std::mem::transmute(symbol);
        let value = function();
        assert_eq!(libc::dlclose(module), 0);
        value
    }
}

#[cfg(windows)]
fn library_value(library: &Path) -> u32 {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::FreeLibrary;
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    let path: Vec<_> = library.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: the name is live and terminated. The test only loads its own fixture.
    unsafe {
        let module = LoadLibraryW(path.as_ptr());
        assert!(
            !module.is_null(),
            "LoadLibraryW({library:?}): {}",
            io::Error::last_os_error()
        );
        let symbol = GetProcAddress(module, c"helper_library_value".as_ptr().cast()).unwrap();
        let function: extern "C" fn() -> u32 = std::mem::transmute(symbol);
        let value = function();
        assert_ne!(FreeLibrary(module), 0);
        value
    }
}

#[cfg(windows)]
pub(super) fn windows_acl_scope() {
    let mut fixture = Fixture::new();
    let protected = fixture.readable.join("protected");
    fs::write(&protected, b"protected").unwrap();
    acl::protect(&protected);
    let before = acl::snapshot(&fixture.readable);
    let protected_before = acl::snapshot(&protected);
    fixture.run("mutate", &[]);
    fixture.run("outside", &[protected.as_os_str()]);
    let after = acl::snapshot(&fixture.readable);
    assert_eq!(after.len(), before.len() + 1);
    assert!(
        after.iter().enumerate().any(|(index, _)| {
            after
                .iter()
                .take(index)
                .chain(after.iter().skip(index + 1))
                .eq(before.iter())
        }),
        "the new ACE must not alter or reorder existing entries"
    );
    assert_eq!(acl::snapshot(&protected), protected_before);
    assert_eq!(
        acl::snapshot(&fixture.readable),
        after,
        "the second start must not append another ACE"
    );

    let other = fixture.base.join("other-models");
    fs::create_dir(&other).unwrap();
    fixture.options.readable = vec![other];
    fixture.run("cannot-read", &[]);
    fixture.options.readable.clear();
    fixture.run("cannot-read", &[]);

    let moved = fixture.base.join("moved-models");
    fs::rename(&fixture.readable, &moved).unwrap();
    assert_eq!(
        acl::snapshot(&moved),
        after,
        "the old directory still has its capability ACE"
    );
    fs::create_dir(&fixture.readable).unwrap();
    fixture.options.readable.push(fixture.readable.clone());
    let old_data = moved.join("subdir/data");
    assert!(old_data.is_file());
    fixture.run("outside", &[old_data.as_os_str()]);
}
