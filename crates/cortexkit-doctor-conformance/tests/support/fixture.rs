#[cfg(not(any(unix, windows)))]
fn main() {}

#[cfg(any(unix, windows))]
fn main() -> std::process::ExitCode {
    fixture::main()
}

#[cfg(windows)]
mod junction;

#[cfg(any(unix, windows))]
mod fixture {
    use std::fs::{self, File, OpenOptions};
    use std::io::Write;
    use std::path::{Path, PathBuf};
    use std::process::ExitCode;
    use std::sync::Arc;

    use cortexkit_doctor::module::{self, FixOutcome, FixRefusal, Hooks, Outcome, PreflightError};
    use cortexkit_doctor::{
        Finding, FindingId, Fix, LogSource, Manifest, Mode, ModuleId, SetupStepId, Severity,
    };

    pub(super) fn main() -> ExitCode {
        let mut args = std::env::args_os();
        let executable = PathBuf::from(args.next().unwrap());
        let mode = executable.file_stem().unwrap().to_str().unwrap();
        assert_eq!(args.next().unwrap(), "doctor");
        if mode == "no-doctor" {
            return ExitCode::from(2);
        }
        let mut args: Vec<_> = args.collect();
        let data = PathBuf::from(std::env::var_os("XDG_DATA_HOME").unwrap());
        let config = PathBuf::from(std::env::var_os("XDG_CONFIG_HOME").unwrap());
        let module_id = ModuleId::new("fixture-module").unwrap();
        let source = if matches!(mode, "run-log" | "run-log-wrong-glob") {
            LogSource::run(&module_id)
        } else {
            LogSource::new("logs/*.log").unwrap()
        };
        let manifest = Manifest::new(
            module_id,
            "https://github.com/example/diagnostics",
            vec![source],
            vec![],
        )
        .unwrap();
        let canonical = String::from_utf8(manifest.to_canonical_bytes().unwrap()).unwrap();
        let full_check = args == ["check", "--full", "--json"];

        let command = if args.last().is_some_and(|arg| arg == "--help") {
            if mode == "no-help-with-args" && args == ["check", "--json", "--help"] {
                return ExitCode::from(2);
            }
            let level = if args.len() == 1 {
                "doctor"
            } else {
                args[0].to_str().unwrap()
            };
            if mode.strip_prefix("no-help-") == Some(level) {
                return ExitCode::from(2);
            }
            if mode == "empty-help" {
                return ExitCode::SUCCESS;
            }
            "--help"
        } else {
            args[0].to_str().unwrap()
        };
        match (command, mode) {
            ("check", "invalid-check") if !full_check => {
                println!("child-output-canary");
                return ExitCode::SUCCESS;
            }
            ("check", "invalid-full-check") if full_check => {
                println!("child-output-canary");
                return ExitCode::SUCCESS;
            }
            ("check", "unasked-detail" | "unasked-commands" | "unasked-setup-step")
                if !full_check =>
            {
                ignore_what_the_caller_reads()
            }
            ("check", "unasked-in-full-check") if full_check => ignore_what_the_caller_reads(),
            ("check", "unasked-causes") if !full_check => {
                return write_unasked_causes(r#"[{"code":"queue_full","group":"limit"}]"#);
            }
            ("check", "unasked-null-causes") if full_check => {
                return write_unasked_causes("null");
            }
            ("check", "unasked-object-causes") if !full_check => {
                return write_unasked_causes("{}");
            }
            ("check", "unasked-invalid-causes") if !full_check => {
                return write_unasked_causes("[{}]");
            }
            ("check", "write-data") if !full_check => {
                fs::write(data.join("nested/item"), "new").unwrap()
            }
            ("check", "write-config") if !full_check => {
                fs::write(config.join("settings"), "new").unwrap()
            }
            ("check", "write-state") if !full_check => {
                let state = PathBuf::from(std::env::var_os("XDG_STATE_HOME").unwrap());
                assert_eq!(state, data.with_file_name("state"));
                fs::write(state.join("journal"), "new").unwrap()
            }
            ("check", "write-config-in-full-check") if full_check => {
                fs::write(config.join("settings"), "new").unwrap()
            }
            ("check", "retarget-symlink") if !full_check => {
                retarget_link(&data);
            }
            ("check", "remove-empty-dir") if !full_check => {
                fs::remove_dir(data.join("empty")).unwrap()
            }
            ("manifest", "invalid-manifest") => {
                print!(
                    "{}",
                    canonical.replacen("\"dir\":\"data\"", "\"dir\":\"state\"", 1)
                );
                return ExitCode::SUCCESS;
            }
            ("manifest", "run-log-wrong-glob") => {
                print!(
                    "{}",
                    canonical.replacen("fixture-module.stderr.log", "*.stderr.log", 1)
                );
                return ExitCode::SUCCESS;
            }
            ("manifest", "invalid-repository") => {
                print!("{}", canonical.replacen("github.com", "example.com", 1));
                return ExitCode::SUCCESS;
            }
            ("manifest", "stale-manifest") => {
                let stale = format!("sha256:{}", "0".repeat(64));
                print!(
                    "{}",
                    canonical.replacen(manifest.templates_digest(), &stale, 1)
                );
                return ExitCode::SUCCESS;
            }
            ("fix", _) => {
                if let Ok(mut spy) = OpenOptions::new()
                    .append(true)
                    .open(executable.with_file_name("observe-fixes"))
                {
                    writeln!(spy, "{}\t{}", data.display(), config.display()).unwrap();
                }
                if std::env::var("CORTEXKIT_DOCTOR_CONFORMANCE").as_deref() != Ok("1")
                    || std::env::var("CORTEXKIT_DOCTOR_TEST_PRESENCE").as_deref()
                        != Ok("no_presence")
                {
                    return ExitCode::from(2);
                }
                let fixable = finding("history.backlog", false, "Prune history");
                let current_digest = fixable.fix().plan().unwrap().digest();
                let scenario = if args[1] == "history.deep" {
                    "full"
                } else if args[1] == "history.compact" {
                    "running"
                } else if args[3] != current_digest {
                    "stale"
                } else {
                    "no-presence-prompt"
                };
                match (mode, scenario) {
                    ("unasked-fix-sentence", "stale") => {
                        println!(
                            r#"{{"schema":"ck.doctor-fix/v1","result":"refused","code":"plan_changed","sentence":"Nothing was changed."}}"#
                        );
                        return ExitCode::SUCCESS;
                    }
                    ("unasked-fix-progress" | "fix-progress-on-stdout", "stale") => {
                        let step = r#"{"schema":"ck.doctor-fix-progress/v1","sentence":"Checking the plan."}"#;
                        if mode == "unasked-fix-progress" {
                            eprintln!("{step}");
                        } else {
                            println!("{step}");
                        }
                    }
                    ("ignores-stale", "stale") => args[3] = current_digest.into(),
                    ("applies-without-presence-prompt", "no-presence-prompt") => {
                        println!(r#"{{"schema":"ck.doctor-fix/v1","result":"fixed"}}"#);
                        return ExitCode::SUCCESS;
                    }
                    ("fails-with-no-presence-prompt-code", "no-presence-prompt") => {
                        println!(
                            r#"{{"schema":"ck.doctor-fix/v1","result":"failed","code":"no_presence_prompt"}}"#
                        );
                        return ExitCode::SUCCESS;
                    }
                    ("mutates-before-crash", "no-presence-prompt") => {
                        fs::write(config.join("settings"), "new").unwrap();
                        return ExitCode::from(3);
                    }
                    _ if mode.strip_prefix("mutates-before-") == Some(scenario) => {
                        fs::write(config.join("settings"), "new").unwrap();
                    }
                    _ => {}
                }
                let preflight = |finding: &Finding| {
                    if finding.fix().needs_stop() && module_running(&data) {
                        return Err(PreflightError::ModuleRunning);
                    }
                    Ok(())
                };
                let defer_preflight = mode == "confirmation-before-preflight";
                return module::run_with(
                    &args,
                    |check_mode| {
                        let check_mode = if mode == "rechecks-in-quick-mode" {
                            Mode::Quick
                        } else {
                            check_mode
                        };
                        Ok(findings(&data, mode, check_mode))
                    },
                    |finding| {
                        if defer_preflight {
                            Ok(())
                        } else {
                            preflight(finding)
                        }
                    },
                    |finding| {
                        if defer_preflight && preflight(&finding).is_err() {
                            return FixOutcome::refused(FixRefusal::ModuleRunning);
                        }
                        panic!("the fixture must never apply a fix");
                    },
                    &canonical,
                    Hooks {
                        presence: Arc::new(|_, _| Outcome::NoPresence),
                        ..Hooks::default()
                    },
                );
            }
            _ => {}
        }
        module::run(
            &args,
            |check_mode| Ok(findings(&data, mode, check_mode)),
            |_| Ok(()),
            |_| panic!("the fixture must never apply a fix"),
            &canonical,
        )
    }

    fn module_running(data: &Path) -> bool {
        let pid_marker = fs::read_to_string(data.join("nested/doctor.pid"));
        pid_marker
            .ok()
            .and_then(|text| text.strip_suffix('\n')?.parse::<u32>().ok())
            .is_some_and(|pid| pid > 0)
            || File::open(data.join("nested/doctor.lock")).is_ok_and(lock_is_held)
    }

    #[cfg(unix)]
    fn lock_is_held(file: File) -> bool {
        use rustix::{fs::FlockOperation, io::Errno};
        rustix::fs::flock(file, FlockOperation::NonBlockingLockExclusive) == Err(Errno::WOULDBLOCK)
    }

    #[cfg(windows)]
    fn lock_is_held(file: File) -> bool {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Foundation::ERROR_LOCK_VIOLATION;
        use windows_sys::Win32::Storage::FileSystem::{
            LockFileEx, LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY,
        };
        use windows_sys::Win32::System::IO::OVERLAPPED;

        // Probe with a whole-file lock, which must cover the stand-in byte.
        let mut range = OVERLAPPED::default();
        // SAFETY: file is synchronous and range is writable until the call returns.
        let ok = unsafe {
            LockFileEx(
                file.as_raw_handle(),
                LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY,
                0,
                u32::MAX,
                u32::MAX,
                &mut range,
            )
        };
        ok == 0
            && std::io::Error::last_os_error().raw_os_error() == Some(ERROR_LOCK_VIOLATION as i32)
    }

    #[cfg(unix)]
    fn retarget_link(data: &Path) {
        let link = data.join("link");
        fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink("nested//item", link).unwrap();
    }

    #[cfg(windows)]
    fn retarget_link(data: &Path) {
        let link = data.join("link");
        fs::remove_dir(&link).unwrap();
        // Neither destination exists: a snapshot must compare the junction's
        // own target, not the files it can reach through the junction.
        super::junction::junction(&data.join("other-target"), &link).unwrap();
    }

    fn findings(data: &Path, mode: &str, check_mode: Mode) -> Vec<Finding> {
        let mut findings = vec![
            finding("history.backlog", false, "Prune history"),
            informational("history.info"),
        ];
        let running =
            matches!(mode, "store-in-use" | "different-plan-while-running") && module_running(data);
        if mode == "store-in-use" && running {
            findings.push(informational("store.in_use"));
        } else {
            let step = if mode == "different-plan-while-running" && running {
                "Rewrite history"
            } else {
                "Compact history"
            };
            findings.push(finding("history.compact", true, step));
        }
        if check_mode == Mode::Full {
            findings.push(finding("history.deep", false, "Rebuild history index"));
        }
        // Take out one finding, add what the mode is about, and put it back.
        let first = findings.remove(0);
        findings.insert(0, with_extras(first, mode));
        findings
    }

    fn with_extras(mut finding: Finding, mode: &str) -> Finding {
        let every = matches!(mode, "finding-extras" | "unasked-in-full-check");
        if every || mode == "unasked-detail" {
            finding = finding.with_detail("Long history.\nPrune it.").unwrap();
        }
        if every || mode == "unasked-commands" {
            finding = finding.with_commands(vec!["df -h".into()]).unwrap();
        }
        if every || mode == "unasked-setup-step" {
            let step = SetupStepId::new("example.disk_tool").unwrap();
            finding = finding.with_setup_step(step).unwrap();
        }
        finding
    }

    /// Behave like a module that writes its own documents and doesn't look at
    /// what the caller reads. This process has no other thread yet.
    fn ignore_what_the_caller_reads() {
        std::env::set_var("CORTEXKIT_DOCTOR_READS", "finding-extras/v1");
    }

    /// Simulate a module that writes even a malformed `causes` member itself.
    fn write_unasked_causes(causes: &str) -> ExitCode {
        println!(
            concat!(
                r#"{{"schema":"ck.doctor-check/v1","findings":[{{"id":"history.backlog","severity":"info","#,
                r#""summary":"History is full.","evidence":[],"fix":{{"class":"none","needs_stop":false}},"causes":{}}}]}}"#,
            ),
            causes
        );
        ExitCode::SUCCESS
    }

    fn informational(id: &str) -> Finding {
        Finding::new(
            FindingId::new(id).unwrap(),
            Severity::Info,
            "No repair available.",
            vec![],
            Fix::none(false),
        )
        .unwrap()
    }

    fn finding(id: &str, needs_stop: bool, step: &str) -> Finding {
        let id = FindingId::new(id).unwrap();
        let fix = Fix::safe(&id, needs_stop, vec![step.into()], 1_000).unwrap();
        Finding::new(
            id,
            Severity::Warning,
            "History needs attention.",
            vec![],
            fix,
        )
        .unwrap()
    }
}
