//! Hiding the sockets of the session services, which start programs on request
//! outside the target's sandbox.
//!
//! A mount over a socket is not enough. The path may not exist yet, and the
//! kernel drops a mount when its path is deleted on the host, which happens
//! each time a service restarts. Replace the folder around the sockets instead,
//! and bind its other entries back. The same applies to the runtime directory
//! itself, which is created at login and removed at logout, so `/run/user` is
//! replaced too.

use super::mounts::{existing_target, Mount, Snapshot};
use crate::profile::session::{is_generated_socket_name, resolve, SessionDirs, SESSION_ENTRIES};
use crate::SandboxProfile;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::path::{Path, PathBuf};

impl Snapshot {
    /// Run after the rest of the policy is planned, so that masks, read-only
    /// controls and exceptions inside a runtime directory are kept.
    pub(super) fn hide_session_services(
        &mut self,
        profile: &SandboxProfile,
        read_only_files: &[PathBuf],
        session: &SessionDirs,
    ) -> Result<(), String> {
        let hidden = session.hidden();
        let is_hidden = |path: &Path| hidden.iter().any(|entry| path.starts_with(entry));
        if let Some(file) = read_only_files.iter().find(|file| is_hidden(file)) {
            return Err(format!(
                "read-only bind conflicts with deny_app_launch: {}",
                file.display()
            ));
        }
        // An exception for a private folder must not bring a hidden entry back.
        self.drop_exceptions(is_hidden);
        let content_hidden = |mount: Option<Mount>| {
            mount.is_some_and(|mount| mount.masks() || mount == Mount::PrivateDir)
        };
        let covered = |snapshot: &Self, path: &Path| {
            if snapshot.hard_masked(path) {
                Some(Mount::EmptyDir)
            } else {
                snapshot.covering(path)
            }
        };
        // Read how the policy covers each folder before replacing any of them.
        let runtime: Vec<_> = session
            .runtime
            .iter()
            .map(|dir| (dir, covered(self, dir)))
            .collect();
        let users = existing_target(&session.users)
            .ok()
            .filter(|(path, metadata)| metadata.is_dir() && path != Path::new("/"))
            .map(|(path, _)| path);
        if let Some(users) = &users {
            if !content_hidden(covered(self, users)) {
                self.mounts.insert(users.clone(), Mount::PrivateDir);
                self.session_dirs.push(users.clone());
            }
        }
        for (dir, covering) in runtime {
            if !content_hidden(covering) && users.as_ref() != Some(dir) {
                let below_users = users.as_ref().is_some_and(|users| dir.starts_with(users));
                self.replace_runtime_dir(profile, dir, covering, below_users)?;
            }
            for entry in SESSION_ENTRIES
                .iter()
                .copied()
                .chain(["systemd/private", "systemd/notify"])
            {
                let path = dir.join(entry);
                let target = resolve(&path);
                if target == path || is_hidden(&target) {
                    continue;
                }
                // The socket can also be reached by the name the link points
                // to. A mask hides it, but not a later socket in its place.
                if target.exists() && !self.hard_masked(&target) {
                    self.add(&target, true, "app_launch_linked_socket")?;
                }
                self.unenforced
                    .push(format!("app_launch_linked_socket:{}", target.display()));
            }
        }
        self.hide_session_bus(session);
        Ok(())
    }

    /// Hide the session bus where the launcher's environment places it. Nothing
    /// here fails the launch: what can't be hidden is reported.
    fn hide_session_bus(&mut self, session: &SessionDirs) {
        for socket in &session.bus.sockets {
            if session.hides_entry(socket) {
                continue;
            }
            self.mask_socket(socket);
            if !socket.parent().is_some_and(|dir| self.hides_entries(dir)) {
                self.report_session_bus(socket);
            }
        }
        for dir in &session.bus.directories {
            if session.hides_entry(dir) {
                continue;
            }
            // The folder can be a shared one such as /tmp, so hide only the
            // sockets a bus has made in it.
            for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                if is_generated_socket_name(&entry.path()) {
                    self.mask_socket(&entry.path());
                }
            }
            if !self.hides_entries(dir) {
                self.report_session_bus(dir);
            }
        }
        if session.bus.unknown {
            // Without details: an address can contain more than a path.
            self.unenforced.push("app_launch_session_bus".into());
        }
    }

    fn report_session_bus(&mut self, path: &Path) {
        self.unenforced
            .push(format!("app_launch_session_bus:{}", path.display()));
    }

    /// Hide the socket at a path without links. Leave anything else alone: the
    /// path comes from the environment, and masking a folder would hide more
    /// than a socket.
    fn mask_socket(&mut self, path: &Path) {
        if !existing_target(path)
            .is_ok_and(|(target, metadata)| target == path && metadata.file_type().is_socket())
        {
            return;
        }
        self.drop_exceptions(|exception| exception == path);
        if !self.hard_masked(path) {
            self.mounts.insert(path.to_owned(), Mount::EmptyFile);
        }
    }

    /// Whether the target sees none of the host's entries directly in `dir`,
    /// now or later.
    fn hides_entries(&self, dir: &Path) -> bool {
        self.hard_masked(dir)
            || matches!(
                self.covering(dir),
                Some(Mount::PrivateDir | Mount::RuntimeDir)
            )
    }

    /// Remove planned mounts, other than masks, that would show a hidden path.
    fn drop_exceptions(&mut self, is_hidden: impl Fn(&Path) -> bool) {
        let dropped = &mut self.session_dirs;
        self.mounts.retain(|path, mount| {
            let keep = mount.masks() || !is_hidden(path);
            if !keep {
                dropped.push(path.clone());
            }
            keep
        });
    }

    fn replace_runtime_dir(
        &mut self,
        profile: &SandboxProfile,
        dir: &Path,
        covering: Option<Mount>,
        below_users: bool,
    ) -> Result<(), String> {
        let not_covered = format!("app_launch_runtime_dir:{}", dir.display());
        let metadata = match std::fs::metadata(dir) {
            Ok(metadata) => metadata,
            // Not bound back, so it stays absent for the target even if the
            // user logs in later.
            Err(_) if below_users => return Ok(()),
            Err(_) => {
                self.unenforced.push(not_covered);
                return Ok(());
            }
        };
        let restored = if covering.is_none_or(Mount::host_writable) {
            Mount::RuntimeEntry
        } else {
            Mount::ReadException
        };
        // A runtime directory belongs to its user alone. Don't replace a shared
        // folder such as /tmp, or one whose new files the caller expects to
        // find afterwards: mask what exists and report the rest.
        // SAFETY: geteuid has no preconditions and cannot fail.
        let replaceable = metadata.is_dir()
            && metadata.uid() == unsafe { libc::geteuid() }
            && metadata.mode() & 0o077 == 0
            && !profile.write_allow_roots().contains(&dir);
        if !replaceable {
            if below_users {
                self.mounts.insert(dir.to_owned(), restored);
            }
            for name in SESSION_ENTRIES {
                let entry = dir.join(name);
                if entry.exists() && !self.hard_masked(&entry) {
                    self.add(&entry, true, "app_launch_runtime_dir")?;
                }
            }
            self.unenforced.push(not_covered);
            return Ok(());
        }

        self.mounts.insert(dir.to_owned(), Mount::RuntimeDir);
        self.session_dirs.push(dir.to_owned());
        let failure = |error| format!("cannot list runtime directory {}: {error}", dir.display());
        for entry in std::fs::read_dir(dir).map_err(failure)? {
            let entry = entry.map_err(failure)?;
            if SESSION_ENTRIES
                .iter()
                .any(|name| entry.file_name() == *name)
            {
                continue;
            }
            let path = entry.path();
            // Skip an entry that is gone, or that can't be inspected and so
            // can't be bound, such as a FUSE mount whose server has exited.
            let Ok(metadata) = path.symlink_metadata() else {
                continue;
            };
            if metadata.file_type().is_symlink() {
                // Keep it a link: a bind would follow it, possibly to a socket
                // that must stay hidden.
                if let Ok(target) = std::fs::read_link(&path) {
                    self.links.push((path, target));
                }
                continue;
            }
            let mount = self.mounts.entry(path).or_insert(restored);
            match mount {
                Mount::Guard => *mount = restored,
                // Only an exception bind shows host content in a private folder.
                Mount::ReadOnly | Mount::DeferredReadOnly => *mount = Mount::ReadException,
                _ => {}
            }
        }
        self.links.sort_unstable();
        Ok(())
    }

    /// Whether replacing the session folders removed `path` from the target's
    /// view.
    pub(super) fn hidden_with_session(&self, path: &Path) -> bool {
        self.session_dirs.iter().any(|dir| path.starts_with(dir))
            && !self.mounts.contains_key(path)
            && matches!(
                self.covering(path),
                Some(Mount::PrivateDir | Mount::RuntimeDir)
            )
    }
}

/// Complete the report of `deny_app_launch`. `app_launch` says that the rule is
/// not fully enforced; the entries starting with `app_launch_` say what is
/// missing.
pub(super) fn report(unenforced: &mut Vec<String>, abstract_sockets_denied: bool) {
    if !abstract_sockets_denied {
        unenforced.push("app_launch_abstract_sockets".into());
    }
    if let Some(first) = unenforced
        .iter()
        .position(|entry| entry.starts_with("app_launch_"))
    {
        unenforced.insert(first, "app_launch".into());
    }
}

#[cfg(test)]
mod tests {
    use super::super::{plan::mount_arguments, prepare_inner};
    use super::*;
    use crate::{LinuxMountPolicy, ReadPolicy, SandboxOptionalRules};
    use std::fs::{self, DirBuilder};
    use std::os::unix::fs::{symlink, DirBuilderExt, PermissionsExt};
    use std::os::unix::net::UnixListener;

    const EXE: &str = "/bin/true";

    struct Fixture {
        _temp: tempfile::TempDir,
        root: PathBuf,
        users: PathBuf,
        runtime: PathBuf,
        profile: SandboxProfile,
    }

    /// A host with a user folder and that user's empty runtime directory. No
    /// test depends on the number, which only has to match `SessionDirs`.
    fn fixture() -> Fixture {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let users = root.join("users");
        let runtime = users.join("7");
        private_dir(&runtime);
        fs::create_dir(root.join("work")).unwrap();
        let mut profile = SandboxProfile::build(
            vec![],
            vec![],
            vec![],
            vec![],
            vec![],
            vec![],
            vec![],
            root.join("work"),
        )
        .unwrap();
        profile.reads = ReadPolicy::DenyList;
        profile.linux_mounts = Some(LinuxMountPolicy::default());
        Fixture {
            _temp: temp,
            root,
            users,
            runtime,
            profile,
        }
    }

    fn private_dir(path: &Path) {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(path)
            .unwrap();
    }

    fn socket(path: PathBuf) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        // The socket file stays after the listener closes.
        drop(UnixListener::bind(path).unwrap());
    }

    impl Fixture {
        fn plan(&self, environment: Option<PathBuf>) -> Snapshot {
            self.plan_with_bus(environment, None)
        }

        fn plan_with_bus(&self, environment: Option<PathBuf>, bus: Option<&str>) -> Snapshot {
            let session = SessionDirs::new(
                self.users.clone(),
                7,
                environment.map(PathBuf::into_os_string),
                bus.map(Into::into),
            );
            Snapshot::take_with_rules(&self.profile, Path::new(EXE), &[], Some(&session)).unwrap()
        }

        /// One mount operation per line, without the guards of the folders
        /// above the fixture.
        fn render(&self, snapshot: &Snapshot) -> String {
            let args = mount_arguments(snapshot, || Ok(42), |_| {}).unwrap();
            let args = String::from_utf8(args.bytes).unwrap();
            let args: Vec<_> = args.trim_end_matches('\0').split('\0').collect();
            let root = self.root.to_str().unwrap();
            let first = args.iter().position(|arg| *arg == root).unwrap() - 1;
            let mut lines = String::new();
            for arg in &args[first..] {
                let flag = arg.starts_with("--");
                let after_perms = lines.lines().last().is_some_and(|line| {
                    line.starts_with("--perms") && line.split(' ').count() == 2
                });
                if flag && !after_perms {
                    lines.push('\n');
                } else {
                    lines.push(' ');
                }
                lines.push_str(&arg.replace(root, "/fixture"));
            }
            lines.trim_start().to_owned() + "\n"
        }
    }

    #[test]
    fn app_launch_plan_replaces_the_runtime_dir_and_keeps_its_other_entries() {
        let mut host = fixture();
        for name in ["bus", "systemd/private", "systemd/notify", "wayland-0"] {
            socket(host.runtime.join(name));
        }
        for name in ["dbus-1/services", "agent/masked", "pinned", "hidden"] {
            fs::create_dir_all(host.runtime.join(name)).unwrap();
        }
        symlink("bus", host.runtime.join("bus-alias")).unwrap();
        host.profile.linux_mounts = Some(LinuxMountPolicy {
            read_masks: vec![
                host.runtime.join("agent/masked"),
                host.runtime.join("hidden"),
            ],
            read_only: vec![host.runtime.join("pinned")],
            ..Default::default()
        });
        let snapshot = host.plan(None);
        assert_eq!(
            host.render(&snapshot),
            include_str!("../golden/bubblewrap-app-launch.golden")
        );
        assert!(snapshot.unenforced.is_empty(), "{snapshot:?}");
    }

    #[test]
    fn app_launch_hides_sockets_that_are_absent_at_launch() {
        // The runtime directory exists, but no service has made a socket yet.
        let host = fixture();
        socket(host.runtime.join("wayland-0"));
        let snapshot = host.plan(None);
        assert_eq!(snapshot.mounts.get(&host.runtime), Some(&Mount::RuntimeDir));
        assert_eq!(
            snapshot.mounts.get(&host.runtime.join("wayland-0")),
            Some(&Mount::RuntimeEntry)
        );
        assert!(snapshot.unenforced.is_empty(), "{snapshot:?}");

        // The user isn't logged in, so there is no runtime directory either.
        fs::remove_dir_all(&host.runtime).unwrap();
        let snapshot = host.plan(None);
        assert_eq!(snapshot.mounts.get(&host.users), Some(&Mount::PrivateDir));
        assert!(!snapshot.mounts.contains_key(&host.runtime));
        assert!(snapshot.unenforced.is_empty(), "{snapshot:?}");

        // Without the folder above it, nothing can hold the place.
        fs::remove_dir_all(&host.users).unwrap();
        assert_eq!(
            host.plan(None).unenforced,
            [format!("app_launch_runtime_dir:{}", host.runtime.display())]
        );
    }

    #[test]
    fn app_launch_follows_linked_runtime_dirs_and_sockets() {
        let host = fixture();
        let real = host.root.join("real-runtime");
        private_dir(&real);
        fs::remove_dir(&host.runtime).unwrap();
        symlink(&real, &host.runtime).unwrap();
        symlink(&host.users, host.root.join("users-alias")).unwrap();
        // Both names lead to the same folder, which is replaced once.
        let snapshot = host.plan(Some(host.root.join("users-alias/7")));
        assert_eq!(snapshot.session_dirs, [host.users.clone(), real.clone()]);
        assert_eq!(snapshot.mounts.get(&real), Some(&Mount::RuntimeDir));
        assert!(snapshot.unenforced.is_empty(), "{snapshot:?}");

        // A socket behind a link has a second name outside the folder.
        let elsewhere = host.root.join("elsewhere/bus");
        socket(elsewhere.clone());
        symlink(&elsewhere, real.join("bus")).unwrap();
        let snapshot = host.plan(None);
        assert_eq!(snapshot.mounts.get(&elsewhere), Some(&Mount::EmptyFile));
        assert_eq!(
            snapshot.unenforced,
            [format!("app_launch_linked_socket:{}", elsewhere.display())]
        );
    }

    #[test]
    fn app_launch_covers_a_second_runtime_dir_from_the_environment() {
        let mut host = fixture();
        let second = host.root.join("second");
        private_dir(&second);
        socket(second.join("bus"));
        let snapshot = host.plan(Some(second.clone()));
        for dir in [&host.runtime, &second] {
            assert_eq!(snapshot.mounts.get(dir), Some(&Mount::RuntimeDir));
        }
        assert!(!snapshot.mounts.contains_key(&second.join("bus")));
        assert!(snapshot.unenforced.is_empty(), "{snapshot:?}");
        assert_eq!(host.plan(Some("relative".into())).unenforced, [""; 0]);

        // Replacing a shared or writable folder would lose files the caller
        // expects there, so only the existing socket is hidden.
        let gap = [format!("app_launch_runtime_dir:{}", second.display())];
        let assert_masked = |snapshot: Snapshot| {
            assert_ne!(snapshot.mounts.get(&second), Some(&Mount::RuntimeDir));
            assert_eq!(
                snapshot.mounts.get(&second.join("bus")),
                Some(&Mount::EmptyFile)
            );
            assert_eq!(snapshot.unenforced, gap);
        };
        host.profile.writable_roots = vec![second.clone()];
        assert_masked(host.plan(Some(second.clone())));
        host.profile.writable_roots.clear();
        fs::set_permissions(&second, fs::Permissions::from_mode(0o755)).unwrap();
        assert_masked(host.plan(Some(second.clone())));
        fs::remove_dir_all(&second).unwrap();
        assert_eq!(host.plan(Some(second.clone())).unenforced, gap);
    }

    #[test]
    fn app_launch_keeps_private_store_exceptions_from_restoring_a_socket() {
        let mut host = fixture();
        socket(host.runtime.join("bus"));
        socket(host.runtime.join("agent.sock"));
        host.profile.data_policy.deny = vec![host.users.clone()];
        host.profile.data_policy.read_allow = vec![host.runtime.clone(), host.runtime.join("bus")];
        let snapshot = host.plan(None);
        assert_eq!(snapshot.mounts.get(&host.runtime), Some(&Mount::RuntimeDir));
        assert_eq!(
            snapshot.mounts.get(&host.runtime.join("agent.sock")),
            Some(&Mount::ReadException)
        );
        assert!(!snapshot.mounts.contains_key(&host.runtime.join("bus")));

        host.profile.data_policy = Default::default();
        let file = host.runtime.join("systemd/unit");
        fs::create_dir(file.parent().unwrap()).unwrap();
        fs::write(&file, b"fixture").unwrap();
        let session = SessionDirs::new(host.users.clone(), 7, None, None);
        let error =
            Snapshot::take_with_rules(&host.profile, Path::new(EXE), &[file], Some(&session))
                .unwrap_err();
        assert!(error.contains("conflicts with deny_app_launch"), "{error}");
    }

    #[test]
    fn app_launch_masks_a_session_bus_elsewhere_and_reports_its_place() {
        let host = fixture();
        let bus = host.root.join("place/session bus");
        let generated = host.root.join("generated");
        for path in [
            &bus,
            &generated.join("dbus-x1"),
            &generated.join("neighbor"),
            &host.runtime.join("own-bus"),
        ] {
            socket(path.clone());
        }
        symlink(&bus, host.root.join("bus-link")).unwrap();
        let root = host.root.to_str().unwrap();
        let place = |path: &Path| format!("app_launch_session_bus:{}", path.display());

        // The link and its target are one socket.
        let snapshot = host.plan_with_bus(
            None,
            Some(&format!(
                "unix:path={root}/place/session%20bus,guid=0123;unix:path={root}/bus-link"
            )),
        );
        assert_eq!(snapshot.mounts.get(&bus), Some(&Mount::EmptyFile));
        assert_eq!(snapshot.unenforced, [place(&bus)]);

        for key in ["dir", "tmpdir"] {
            let snapshot = host.plan_with_bus(None, Some(&format!("unix:{key}={root}/generated")));
            assert_eq!(
                snapshot.mounts.get(&generated.join("dbus-x1")),
                Some(&Mount::EmptyFile)
            );
            assert!(!snapshot.mounts.contains_key(&generated.join("neighbor")));
            assert_eq!(snapshot.unenforced, [place(&generated)]);
        }

        // Nothing at the path can be masked, and a folder must not be.
        for path in [host.root.join("later"), generated.clone(), "/".into()] {
            let address = format!("unix:path={}", path.display());
            let snapshot = host.plan_with_bus(None, Some(&address));
            assert!(!snapshot.mounts.values().any(|mount| mount.masks()));
            assert_eq!(snapshot.unenforced, [place(&path)]);
        }

        // An entry of the replaced runtime directory is simply not bound back,
        // so a later socket at its name stays hidden too.
        let own = host.runtime.to_str().unwrap();
        for address in [
            format!("unix:path={own}/own-bus"),
            format!("unix:path={own}/later"),
            format!("unix:path={own}/bus"),
            format!("unix:dir={own}"),
            "unix:runtime=yes".into(),
            "unix:abstract=/tmp/dbus-x1".into(),
        ] {
            let snapshot = host.plan_with_bus(Some(host.runtime.clone()), Some(&address));
            assert!(snapshot.unenforced.is_empty(), "{address}: {snapshot:?}");
            assert_eq!(
                snapshot.mounts.contains_key(&host.runtime.join("own-bus")),
                !address.ends_with("own-bus"),
                "{address}"
            );
        }

        for address in [
            "tcp:host=secret-host,port=4100",
            "nonce-tcp:host=secret-host",
            "unixexec:path=/secret-program",
            "autolaunch:",
            "unreadable",
        ] {
            assert_eq!(
                host.plan_with_bus(None, Some(address)).unenforced,
                ["app_launch_session_bus"],
                "{address}"
            );
        }
    }

    #[test]
    fn app_launch_drops_grants_that_would_restore_a_session_bus_in_a_private_store() {
        let mut host = fixture();
        let store = host.root.join("store");
        let bus = store.join("bus-socket");
        socket(bus.clone());
        host.profile.reads = ReadPolicy::AllowList;
        host.profile.data_policy.deny = vec![store];
        host.profile.data_policy.read_allow = vec![bus.clone()];
        host.profile.read_allow = vec![bus.clone(), host.root.join("work")];
        let snapshot = host.plan_with_bus(None, Some(&format!("unix:path={}", bus.display())));
        assert!(!snapshot.mounts.contains_key(&bus));
        assert!(snapshot.unenforced.is_empty(), "{snapshot:?}");
        let inner = prepare_inner(host.profile.clone(), &snapshot, None);
        assert_eq!(inner.profile.read_allow, [host.root.join("work")]);
    }

    #[test]
    fn app_launch_inner_profile_drops_only_hidden_read_grants() {
        let mut host = fixture();
        socket(host.runtime.join("bus"));
        socket(host.runtime.join("agent.sock"));
        host.profile.reads = ReadPolicy::AllowList;
        host.profile.read_allow = vec![
            host.runtime.clone(),
            host.runtime.join("agent.sock"),
            host.runtime.join("bus"),
            host.root.join("work"),
        ];
        let rules = SandboxOptionalRules {
            deny_app_launch: true,
            ..Default::default()
        };
        let inner = prepare_inner(host.profile.clone(), &host.plan(None), Some(&rules));
        assert!(inner.deny_app_launch);
        assert_eq!(
            inner.profile.read_allow,
            [
                host.runtime.clone(),
                host.runtime.join("agent.sock"),
                host.root.join("work"),
            ]
        );
        // Without the rule the profile and its serialized form are unchanged.
        let plain = Snapshot::take(&host.profile, Path::new(EXE)).unwrap();
        let inner = prepare_inner(host.profile.clone(), &plain, None);
        assert_eq!(inner.profile.read_allow, host.profile.read_allow);
        assert!(!serde_json::to_string(&inner)
            .unwrap()
            .contains("deny_app_launch"));
    }

    #[test]
    fn app_launch_report_names_what_is_missing() {
        let render = |entries: &[&str], abstract_sockets_denied| {
            let mut entries: Vec<_> = entries.iter().map(|entry| entry.to_string()).collect();
            report(&mut entries, abstract_sockets_denied);
            entries.join(",")
        };
        assert_eq!(
            render(&["unix_socket_connect"], true),
            "unix_socket_connect"
        );
        assert_eq!(render(&[], false), "app_launch,app_launch_abstract_sockets");
        assert_eq!(
            render(&["app_launch_runtime_dir:/run/user/7"], false),
            "app_launch,app_launch_runtime_dir:/run/user/7,app_launch_abstract_sockets"
        );
    }
}
