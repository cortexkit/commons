//! Copies of root's files that belong to the target's user.
//!
//! Bubblewrap's user namespace maps only the user's own id, so root's files
//! appear to belong to nobody. Some programs refuse a configuration file whose
//! owner is neither root nor the user: OpenSSH does so for every file that
//! `/etc/ssh/ssh_config` includes. A file made by bubblewrap belongs to the
//! user, so the launcher passes the text along and lets it make one.

use super::memfd;
use super::mounts::Snapshot;
use crate::SandboxProfile;
use std::fs::File;
use std::io::{self, Read, Seek, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

const ROOT: u32 = 0;
const MAX_BYTES: u64 = 64 * 1024;

/// Break check only: whether this run leaves out one of the rules.
pub(super) fn without(rule: &str) -> bool {
    std::env::var("CK_WITHOUT_RULE").is_ok_and(|value| value == rule)
}

/// Each copy holds a descriptor open until bubblewrap has started.
const MAX_FILES: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Skip {
    Masked,
    OverLimit,
    NotCanonical,
    NotRegular,
    NotRootOwned,
    WritableByOthers,
    TooLarge,
    /// Also a file that is missing, or that has more text than its size says.
    Unreadable,
}

impl Skip {
    const fn code(self) -> &'static str {
        match self {
            Self::Masked => "user_owned_file_masked",
            Self::OverLimit => "user_owned_file_over_limit",
            Self::NotCanonical => "user_owned_file_not_canonical",
            Self::NotRegular => "user_owned_file_not_regular",
            Self::NotRootOwned => "user_owned_file_not_root_owned",
            Self::WritableByOthers => "user_owned_file_writable_by_others",
            Self::TooLarge => "user_owned_file_too_large",
            Self::Unreadable => "user_owned_file_unreadable",
        }
    }
}

impl Snapshot {
    /// Run on the finished plan, whose masks decide which files are left out.
    /// Nothing here fails the launch: the target keeps the view it would have
    /// had without the copy, and the report names the file.
    pub(super) fn add_user_owned_files(&mut self, profile: &SandboxProfile, files: &[PathBuf]) {
        self.add_files_owned_by(ROOT, profile, files);
    }

    /// Tests can't create root's files, so they name another owner here.
    fn add_files_owned_by(&mut self, owner: u32, profile: &SandboxProfile, files: &[PathBuf]) {
        for (index, path) in files.iter().enumerate() {
            if files[..index].contains(path) {
                continue;
            }
            // A copy at a hidden path would make its text readable again.
            let copy = if !without("never-reopen")
                && (self.hides_host_file(path) || read_denied(profile, path))
            {
                Err(Skip::Masked)
            } else if self.user_owned_files.len() == MAX_FILES {
                Err(Skip::OverLimit)
            } else {
                read_file(path, owner).and_then(|text| hold(&text).map_err(|_| Skip::Unreadable))
            };
            match copy {
                Ok(copy) => self.user_owned_files.push((path.clone(), copy)),
                Err(_) if without("report") => {}
                Err(skip) => self.user_owned_files_skipped.push(format!(
                    "{}:{}",
                    skip.code(),
                    path.display()
                )),
            }
        }
    }

    fn hides_host_file(&self, path: &Path) -> bool {
        path.ancestors()
            .any(|p| self.mounts.get(p).is_some_and(|mount| mount.hides_host()))
    }
}

/// Whether the policy asks to hide `path`, even if no mount does so: a denied
/// path is missing from the mounts if it didn't exist when they were planned.
fn read_denied(profile: &SandboxProfile, path: &Path) -> bool {
    let policy = profile.linux_mounts.as_ref();
    let mut trees = profile
        .read_deny
        .iter()
        .chain(&profile.data_policy.deny)
        .chain(policy.into_iter().flat_map(|policy| {
            policy
                .credential_masks
                .iter()
                .chain(&policy.read_masks)
                .chain(&policy.no_search_dirs)
        }));
    let mut prefixes = profile.deny_prefixes.iter().chain(
        policy
            .into_iter()
            .flat_map(|policy| &policy.credential_mask_prefixes),
    );
    trees.any(|tree| path.starts_with(tree))
        || prefixes.any(|prefix| path.ancestors().any(|entry| has_name_prefix(entry, prefix)))
}

/// Like the scan for credential files, this ignores the case of the name.
fn has_name_prefix(entry: &Path, prefix: &Path) -> bool {
    let name = |path: &Path| {
        path.file_name()
            .map(|name| name.to_string_lossy().to_lowercase())
    };
    entry.parent() == prefix.parent()
        && name(entry)
            .zip(name(prefix))
            .is_some_and(|(entry, prefix)| entry.starts_with(&prefix))
}

/// Every check uses the descriptor that is read, so replacing the file at
/// `path` in the meantime can't pass another file's text through.
fn read_file(path: &Path, owner: u32) -> Result<Vec<u8>, Skip> {
    if without("checked-descriptor") {
        let mut text = Vec::new();
        File::options()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(path)
            .and_then(|mut file| file.read_to_end(&mut text))
            .map_err(|_| Skip::Unreadable)?;
        return Ok(text);
    }
    if !path.is_absolute() {
        return Err(Skip::NotCanonical);
    }
    // O_NONBLOCK keeps a pipe without a writer from stopping the launch, and
    // O_NOCTTY keeps a terminal from becoming the launcher's own. The standard
    // library adds O_CLOEXEC.
    let file = File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(path)
        .map_err(|error| match error.raw_os_error() {
            Some(libc::ELOOP) => Skip::NotCanonical,
            // Opening a socket fails this way.
            Some(libc::ENXIO) => Skip::NotRegular,
            _ => Skip::Unreadable,
        })?;
    // O_NOFOLLOW covers only the last component. The kernel's own name of the
    // opened file shows whether a parent was a link or the spelling differs.
    // Compare the text: two `Path`s are also equal if one has a doubled slash.
    let opened = std::fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd()))
        .map_err(|_| Skip::Unreadable)?;
    if opened.as_os_str() != path.as_os_str() {
        return Err(Skip::NotCanonical);
    }
    let metadata = file.metadata().map_err(|_| Skip::Unreadable)?;
    if !metadata.is_file() {
        return Err(Skip::NotRegular);
    }
    if metadata.uid() != owner {
        return Err(Skip::NotRootOwned);
    }
    if metadata.mode() & 0o022 != 0 {
        return Err(Skip::WritableByOthers);
    }
    if metadata.len() > MAX_BYTES {
        return Err(Skip::TooLarge);
    }
    let mut text = Vec::new();
    file.take(MAX_BYTES + 1)
        .read_to_end(&mut text)
        .map_err(|_| Skip::Unreadable)?;
    if text.len() as u64 > metadata.len() {
        // It grew after the size check, or it is a kernel file without a size.
        return Err(Skip::Unreadable);
    }
    Ok(text)
}

/// Bubblewrap reads the text from the start of an inherited descriptor and
/// closes it before the target runs.
fn hold(text: &[u8]) -> io::Result<File> {
    let mut file = memfd(c"ck-bwrap-user-owned")?;
    file.write_all(text)?;
    file.rewind()?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::super::mounts::Mount;
    use super::super::plan::mount_arguments;
    use super::super::{prepare_inner, report_mounts};
    use super::*;
    use crate::{LaunchEvent, LaunchHooks, LinuxMountPolicy, ReadPolicy, SandboxOptionalRules};
    use std::fs;
    use std::os::unix::fs::{symlink, PermissionsExt};
    use std::os::unix::net::UnixListener;

    const EXE: &str = "/bin/true";

    type Hide<'a> = &'a dyn Fn(&mut SandboxProfile, &mut LinuxMountPolicy);

    struct Fixture {
        _temp: tempfile::TempDir,
        root: PathBuf,
        profile: SandboxProfile,
    }

    fn fixture() -> Fixture {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let mut profile = SandboxProfile::build(
            vec![],
            vec![],
            vec![],
            vec![],
            vec![],
            vec![],
            vec![],
            root.clone(),
        )
        .unwrap();
        profile.reads = ReadPolicy::DenyList;
        profile.linux_mounts = Some(LinuxMountPolicy::default());
        Fixture {
            _temp: temp,
            root,
            profile,
        }
    }

    fn test_user() -> u32 {
        // SAFETY: geteuid has no preconditions and cannot fail.
        unsafe { libc::geteuid() }
    }

    impl Fixture {
        /// A file that passes every check when the test's user stands in for root.
        fn file(&self, name: &str) -> PathBuf {
            let path = self.root.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(&path, name).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
            path
        }

        fn policy(&mut self) -> &mut LinuxMountPolicy {
            self.profile.linux_mounts.as_mut().unwrap()
        }

        fn plan(&self, files: &[PathBuf]) -> Snapshot {
            let mut snapshot = Snapshot::take(&self.profile, Path::new(EXE)).unwrap();
            snapshot.add_files_owned_by(test_user(), &self.profile, files);
            snapshot
        }

        fn assert_skipped(&self, path: &Path, reason: &str) {
            let snapshot = self.plan(&[path.to_owned()]);
            assert_eq!(
                snapshot.user_owned_files_skipped,
                [format!("user_owned_file_{reason}:{}", path.display())]
            );
            assert!(snapshot.user_owned_files.is_empty(), "{path:?}");
        }
    }

    fn arguments(snapshot: &Snapshot) -> Vec<String> {
        let args = mount_arguments(snapshot, || Ok(42), |_| {}).unwrap();
        String::from_utf8(args.bytes)
            .unwrap()
            .split_terminator('\0')
            .map(str::to_owned)
            .collect()
    }

    /// Where `operation` starts in the arguments. It must appear exactly once.
    fn position(args: &[String], operation: &[&str]) -> usize {
        let starts: Vec<_> = args
            .windows(operation.len())
            .enumerate()
            .filter(|(_, window)| *window == operation)
            .map(|(index, _)| index)
            .collect();
        assert_eq!(starts.len(), 1, "{operation:?} in {args:?}");
        starts[0]
    }

    #[test]
    fn user_owned_file_is_the_only_added_mount_and_holds_the_text() {
        let host = fixture();
        let file = host.file("config");
        let before = arguments(&host.plan(&[]));
        assert!(before.iter().all(|arg| arg != "--ro-bind-data"));
        // Naming a file twice must not use a second descriptor.
        let snapshot = host.plan(&[file.clone(), file.clone()]);
        let [(path, held)] = &snapshot.user_owned_files[..] else {
            panic!("{snapshot:?}");
        };
        assert_eq!(path, &file);
        let mut text = String::new();
        let mut reader = held;
        reader.read_to_string(&mut text).unwrap();
        assert_eq!(text, "config");
        assert!(snapshot.user_owned_files_skipped.is_empty());

        let fd = held.as_raw_fd().to_string();
        let copy = [
            "--perms",
            "0444",
            "--ro-bind-data",
            &fd,
            file.to_str().unwrap(),
        ];
        let mut args = arguments(&snapshot);
        let start = position(&args, &copy);
        args.drain(start..start + copy.len());
        assert_eq!(args, before);
    }

    #[test]
    fn user_owned_files_follow_the_binds_above_them_and_precede_every_mask() {
        let mut host = fixture();
        let file = host.file("etc/app/config");
        let masked_file = host.file("etc/app/a-secret");
        let masked_dir = host.root.join("etc/a-private");
        let store = host.root.join("a-store");
        for dir in [&masked_dir, &store] {
            fs::create_dir(dir).unwrap();
        }
        host.policy().read_masks = vec![masked_file.clone(), masked_dir.clone()];
        // Bound at the listed file and above it, and from the host each time.
        host.policy().read_only = vec![host.root.join("etc/app"), file.clone()];
        host.profile.data_policy.deny = vec![store.clone()];

        let snapshot = host.plan(std::slice::from_ref(&file));
        assert_eq!(snapshot.user_owned_files.len(), 1, "{snapshot:?}");
        let args = arguments(&snapshot);
        let text = |path: &Path| path.to_str().unwrap().to_owned();
        let copy = args.iter().rposition(|arg| *arg == text(&file)).unwrap();
        assert_eq!(args[copy - 2], "--ro-bind-data", "{args:?}");
        for (bind, path) in [
            ("--dev-bind", host.root.join("etc")),
            ("--ro-bind", host.root.join("etc/app")),
            ("--ro-bind", file.clone()),
        ] {
            let path = text(&path);
            assert!(position(&args, &[bind, &path, &path]) < copy, "{args:?}");
        }
        assert!(copy < position(&args, &["--ro-bind-data", "42", &text(&masked_file)]));
        for (mode, path) in [("0555", &masked_dir), ("0755", &store)] {
            let mask = ["--perms", mode, "--tmpfs", &text(path)];
            assert!(copy < position(&args, &mask), "{args:?}");
        }
    }

    #[test]
    fn a_mask_covers_a_user_owned_file_that_was_not_skipped() {
        let mut host = fixture();
        let file = host.file("secrets/config");
        let mask = file.parent().unwrap().to_owned();
        host.policy().read_masks = vec![mask.clone()];
        let mut snapshot = Snapshot::take(&host.profile, Path::new(EXE)).unwrap();
        // Leave out the check that skips it.
        snapshot
            .user_owned_files
            .push((file.clone(), hold(b"text").unwrap()));
        let args = arguments(&snapshot);
        let copy = args
            .iter()
            .position(|arg| arg == file.to_str().unwrap())
            .unwrap();
        let mask = ["--perms", "0555", "--tmpfs", mask.to_str().unwrap()];
        assert!(copy < position(&args, &mask), "{args:?}");
    }

    #[test]
    fn user_owned_files_never_reopen_a_hidden_path() {
        let mut host = fixture();
        let path = host.file("hidden/Token.toml");
        let dir = path.parent().unwrap().to_owned();
        let plain = host.profile.clone();
        for tree in [&path, &dir] {
            let tree = vec![tree.clone()];
            let hide: [Hide<'_>; 4] = [
                &|_, policy| policy.read_masks = tree.clone(),
                &|_, policy| policy.credential_masks = tree.clone(),
                &|profile, _| profile.read_deny = tree.clone(),
                &|profile, _| profile.data_policy.deny = tree.clone(),
            ];
            for hide in hide {
                let mut policy = LinuxMountPolicy::default();
                host.profile = plain.clone();
                hide(&mut host.profile, &mut policy);
                host.profile.linux_mounts = Some(policy);
                host.assert_skipped(&path, "masked");
            }
        }

        host.profile = plain.clone();
        host.policy().no_search_dirs = vec![dir.clone()];
        host.assert_skipped(&path, "masked");

        host.profile = plain.clone();
        host.policy().credential_mask_prefixes = vec![dir.join("token")];
        host.assert_skipped(&path, "masked");
        host.profile = plain.clone();
        host.profile.deny_prefixes = vec![dir.join("token")];
        host.assert_skipped(&path, "masked");

        // An exception shows the host's file, but the store stays private.
        host.profile = plain.clone();
        host.profile.data_policy.deny = vec![dir];
        host.profile.data_policy.read_allow = vec![path.clone()];
        let snapshot = Snapshot::take(&host.profile, Path::new(EXE)).unwrap();
        assert_eq!(snapshot.mounts.get(&path), Some(&Mount::ReadException));
        host.assert_skipped(&path, "masked");

        // A mask of a link hides the file it leads to.
        host.profile = plain;
        let link = host.root.join("link");
        symlink(&path, &link).unwrap();
        host.policy().read_masks = vec![link];
        host.assert_skipped(&path, "masked");
    }

    #[test]
    fn a_file_created_after_the_mounts_were_planned_stays_hidden() {
        let mut host = fixture();
        let path = host.root.join("later");
        host.policy().read_masks = vec![path.clone()];
        let mut snapshot = Snapshot::take(&host.profile, Path::new(EXE)).unwrap();
        host.file("later");
        snapshot.add_files_owned_by(test_user(), &host.profile, std::slice::from_ref(&path));
        assert_eq!(
            snapshot.user_owned_files_skipped,
            [format!("user_owned_file_masked:{}", path.display())]
        );
    }

    #[test]
    fn user_owned_file_must_be_root_owned() {
        let host = fixture();
        let path = host.file("config");
        let expected = [format!("user_owned_file_not_root_owned:{}", path.display())];
        let files = [path];
        let mut snapshot = Snapshot::take(&host.profile, Path::new(EXE)).unwrap();
        snapshot.add_files_owned_by(test_user() + 1, &host.profile, &files);
        assert_eq!(snapshot.user_owned_files_skipped, expected);

        // Outside tests the owner is always root.
        if test_user() != ROOT {
            let mut snapshot = Snapshot::take(&host.profile, Path::new(EXE)).unwrap();
            snapshot.add_user_owned_files(&host.profile, &files);
            assert_eq!(snapshot.user_owned_files_skipped, expected);
        }
    }

    #[test]
    fn user_owned_file_must_not_be_writable_by_others() {
        let host = fixture();
        let path = host.file("config");
        for mode in [0o664, 0o646] {
            fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
            host.assert_skipped(&path, "writable_by_others");
        }
    }

    #[test]
    fn user_owned_file_has_a_size_limit() {
        let host = fixture();
        let path = host.file("config");
        fs::write(&path, vec![b'x'; MAX_BYTES as usize]).unwrap();
        assert_eq!(
            host.plan(std::slice::from_ref(&path))
                .user_owned_files
                .len(),
            1
        );
        fs::write(&path, vec![b'x'; MAX_BYTES as usize + 1]).unwrap();
        host.assert_skipped(&path, "too_large");
    }

    #[test]
    fn user_owned_file_must_be_a_regular_file() {
        let host = fixture();
        host.assert_skipped(&host.root, "not_regular");

        // A pipe without a writer would stop a blocking open for good.
        let pipe = host.root.join("pipe");
        let name = std::ffi::CString::new(pipe.to_str().unwrap()).unwrap();
        // SAFETY: `name` is a live NUL-terminated path.
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o644) }, 0);
        host.assert_skipped(&pipe, "not_regular");

        let socket = host.root.join("socket");
        let _listener = UnixListener::bind(&socket).unwrap();
        host.assert_skipped(&socket, "not_regular");
    }

    #[test]
    fn user_owned_file_path_must_be_canonical() {
        let host = fixture();
        let path = host.file("real/config");
        let link = host.root.join("link");
        let parent = host.root.join("parent");
        symlink(&path, &link).unwrap();
        symlink(host.root.join("real"), &parent).unwrap();
        let root = host.root.display();
        for path in [
            link,
            parent.join("config"),
            format!("{root}/real/../real/config").into(),
            format!("{root}/real/./config").into(),
            format!("{root}//real/config").into(),
            "real/config".into(),
        ] {
            host.assert_skipped(&path, "not_canonical");
        }
    }

    #[test]
    fn user_owned_file_must_be_readable_and_no_longer_than_its_size() {
        let host = fixture();
        host.assert_skipped(&host.root.join("missing"), "unreadable");
        host.assert_skipped(&host.root.join("nul\0byte"), "unreadable");

        // The kernel says that this file is empty, but reading it returns text.
        let path = Path::new("/proc/version");
        let metadata = fs::metadata(path).unwrap();
        assert_eq!(metadata.len(), 0);
        assert_eq!(read_file(path, metadata.uid()), Err(Skip::Unreadable));
    }

    #[test]
    fn user_owned_files_over_the_limit_are_skipped() {
        let host = fixture();
        let mut files: Vec<_> = (0..MAX_FILES + 2)
            .map(|index| host.file(&format!("{index:03}")))
            .collect();
        // A skipped file holds no descriptor, so it doesn't use up the limit.
        files.insert(0, host.root.join("missing"));
        let snapshot = host.plan(&files);
        assert_eq!(snapshot.user_owned_files.len(), MAX_FILES);
        assert_eq!(snapshot.user_owned_files_skipped.len(), 3);
        for (entry, path) in snapshot.user_owned_files_skipped[1..]
            .iter()
            .zip(&files[MAX_FILES + 1..])
        {
            assert_eq!(
                entry,
                &format!("user_owned_file_over_limit:{}", path.display())
            );
        }
    }

    #[test]
    fn skipped_files_are_reported_apart_from_missing_protections() {
        #[derive(Default)]
        struct Hooks(Vec<String>);
        impl LaunchHooks for Hooks {
            fn report(&mut self, event: &LaunchEvent<'_>) {
                match event {
                    LaunchEvent::MountReport { unenforced, .. } => {
                        self.0.push(format!("unenforced {unenforced:?}"));
                    }
                    LaunchEvent::UserOwnedFilesSkipped { skipped } => {
                        self.0.push(format!("skipped {skipped:?}"));
                    }
                    _ => panic!("unexpected {event:?}"),
                }
            }
        }
        let host = fixture();
        let missing = host.root.join("missing");
        let rules = SandboxOptionalRules::default();
        let report = |files: &[PathBuf]| {
            let inner = prepare_inner(host.profile.clone(), &host.plan(files), Some(&rules));
            // The launcher sends this form to the process inside bubblewrap.
            let inner = serde_json::to_string(&inner).unwrap();
            let decoded: super::super::InnerProfile = serde_json::from_str(&inner).unwrap();
            let mut hooks = Hooks::default();
            report_mounts(
                &decoded.profile,
                &decoded.unenforced,
                &decoded.user_owned_files_skipped,
                &mut hooks,
            );
            (hooks.0, inner)
        };
        let (events, inner) = report(&[host.file("config")]);
        assert_eq!(events, ["unenforced []"]);
        assert!(!inner.contains("user_owned"), "{inner}");
        let (events, _) = report(std::slice::from_ref(&missing));
        assert_eq!(
            events,
            [
                "unenforced []".to_owned(),
                format!(
                    "skipped {:?}",
                    [format!("user_owned_file_unreadable:{}", missing.display())]
                )
            ]
        );
    }
}
