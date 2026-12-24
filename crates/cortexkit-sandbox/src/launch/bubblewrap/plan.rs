use super::{bwrap_command, memfd, Mount, Snapshot, BWRAP};
#[cfg(any(test, feature = "test-support"))]
use crate::SandboxProfile;
use crate::{NetworkPolicy, ReasonDelivery};
use std::collections::BTreeSet;
#[cfg(any(test, feature = "test-support"))]
use std::ffi::OsStr;
use std::ffi::OsString;
use std::fs::File;
use std::io::{self, Read, Seek, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::process::Command;

/// Inputs for a bubblewrap re-entry envelope. Descriptor numbers need not be
/// open when planning. `keep_fds` is in the order used by the launcher (ascending).
#[derive(Debug)]
pub struct Reentry<'a> {
    pub executable: &'a Path,
    pub prefix: &'a [OsString],
    pub target: &'a [OsString],
    pub profile_fd: RawFd,
    pub setup_fd: RawFd,
    pub mount_args_fd: RawFd,
    pub keep_fds: &'a [RawFd],
    pub reasons: ReasonDelivery,
}

/// What a descriptor argument is used for, independent of the allocated number.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum DescriptorRole {
    MountArgs,
    EmptyFile,
    InnerProfile,
    InnerSetup,
    Kept,
}

/// The index of a descriptor number, in either `argv` or `mount_args`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub struct DescriptorArg {
    pub index: usize,
    pub in_mount_args: bool,
    pub role: DescriptorRole,
}

#[cfg(any(test, feature = "test-support"))]
#[derive(Debug)]
#[non_exhaustive]
pub struct BubblewrapPlan {
    pub program: OsString,
    /// Arguments excluding argv[0]. Includes the launcher prefix and target.
    pub argv: Vec<OsString>,
    /// Ordered arguments in the `--args` descriptor, without NUL delimiters.
    pub mount_args: Vec<OsString>,
    pub descriptors: Vec<DescriptorArg>,
}

/// Snapshot the supplied canonical profile and render the actual bubblewrap
/// arguments without starting it or allocating descriptors. Only the empty
/// file source numbers are synthesized; other numbers are taken from `reentry`.
/// A launch also asks bubblewrap for a status report in the `--args` descriptor;
/// the plan leaves this out because it doesn't affect the sandbox.
#[cfg(any(test, feature = "test-support"))]
pub fn plan_bubblewrap(
    profile: &SandboxProfile,
    reentry: &Reentry<'_>,
) -> Result<BubblewrapPlan, String> {
    if profile.linux_mounts.is_none() {
        return Err("a Linux mount policy is required".into());
    }
    let snapshot = Snapshot::take(profile, reentry.executable)?;
    let mut descriptors = Vec::new();
    let used = [reentry.mount_args_fd, reentry.setup_fd, reentry.profile_fd];
    let mut synthetic =
        (3..=RawFd::MAX).filter(|fd| !used.contains(fd) && !reentry.keep_fds.contains(fd));
    let mount = mount_arguments(
        &snapshot,
        || {
            synthetic
                .next()
                .ok_or_else(|| io::Error::other("no free descriptor number"))
        },
        |arg| descriptors.push(arg),
    )
    .map_err(|error| error.to_string())?;
    let command = command(profile.network, profile.die_with_parent, reentry, |arg| {
        descriptors.push(arg)
    });
    let mount_args = mount
        .bytes
        .strip_suffix(&[0])
        .map_or_else(Vec::new, |bytes| {
            bytes
                .split(|&byte| byte == 0)
                .map(|arg| OsStr::from_bytes(arg).to_owned())
                .collect()
        });
    Ok(BubblewrapPlan {
        program: command.get_program().to_owned(),
        argv: command.get_args().map(OsStr::to_owned).collect(),
        mount_args,
        descriptors,
    })
}

pub(super) fn command(
    network: NetworkPolicy,
    die_with_parent: bool,
    reentry: &Reentry<'_>,
    mut descriptor: impl FnMut(DescriptorArg),
) -> Command {
    let mut command = bwrap_command(Path::new(BWRAP), network);
    if die_with_parent {
        command.arg("--die-with-parent");
    }
    let mut append_fd = |command: &mut Command, flag: &str, fd: RawFd, role| {
        command.arg(flag);
        descriptor(DescriptorArg {
            index: command.get_args().len(),
            in_mount_args: false,
            role,
        });
        command.arg(fd.to_string());
    };
    append_fd(
        &mut command,
        "--args",
        reentry.mount_args_fd,
        DescriptorRole::MountArgs,
    );
    command
        .arg("--")
        .arg(reentry.executable)
        .args(reentry.prefix)
        .arg("--bwrap-inner");
    append_fd(
        &mut command,
        "--profile-fd",
        reentry.profile_fd,
        DescriptorRole::InnerProfile,
    );
    append_fd(
        &mut command,
        if reentry.reasons == ReasonDelivery::Caller {
            "--setup-fd"
        } else {
            "--failure-fd"
        },
        reentry.setup_fd,
        DescriptorRole::InnerSetup,
    );
    for &fd in reentry.keep_fds {
        append_fd(&mut command, "--keep-fd", fd, DescriptorRole::Kept);
    }
    command.arg("--").args(reentry.target);
    command
}

pub(super) struct MountInputs {
    args: File,
    /// Where bubblewrap reports the command it runs. A file and not a pipe:
    /// writing to a pipe whose reader is gone would kill bubblewrap.
    status: File,
    _empty_files: Vec<File>,
}

impl MountInputs {
    pub(super) fn new(snapshot: &Snapshot) -> io::Result<Self> {
        // Each ro-bind-data operation consumes its own source FD. Keep the
        // sources alive across exec without putting them on disk.
        let mut files = Vec::new();
        let mount = mount_arguments(
            snapshot,
            || {
                let file = memfd(c"ck-bwrap-mask")?;
                let fd = file.as_raw_fd();
                files.push(file);
                Ok(fd)
            },
            |_| {},
        )?;
        // A large inventory can exceed execve's argument-vector limit.
        let mut args = memfd(c"ck-bwrap-args")?;
        let status = memfd(c"ck-bwrap-status")?;
        write!(args, "--json-status-fd\0{}\0", status.as_raw_fd())?;
        args.write_all(&mount.bytes)?;
        args.rewind()?;
        Ok(Self {
            args,
            status,
            _empty_files: files,
        })
    }

    pub(super) fn args_fd(&self) -> RawFd {
        self.args.as_raw_fd()
    }

    /// Whether bubblewrap reports that it never started its command, which is
    /// this launcher's re-entry. Call after bubblewrap has ended.
    ///
    /// It records `child-pid` before it sets up any mount, and `exit-code` when
    /// its command ends, but only if starting the command had succeeded.
    /// Without the first record the second one's absence says nothing.
    pub(super) fn command_never_started(&self) -> bool {
        let mut text = Vec::new();
        let mut status = &self.status;
        if status
            .rewind()
            .and_then(|()| status.read_to_end(&mut text))
            .is_err()
        {
            return false;
        }
        type Record = serde_json::Map<String, serde_json::Value>;
        let records: Result<Vec<Record>, _> = serde_json::Deserializer::from_slice(&text)
            .into_iter()
            .collect();
        records.is_ok_and(|records| {
            let reported = |key| records.iter().any(|record| record.contains_key(key));
            reported("child-pid") && !reported("exit-code")
        })
    }
}

#[derive(Default)]
pub(super) struct MountArgs {
    pub(super) bytes: Vec<u8>,
    count: usize,
}

impl MountArgs {
    fn append(&mut self, args: &[&[u8]]) {
        for arg in args {
            self.bytes.extend_from_slice(arg);
            self.bytes.push(0);
        }
        self.count += args.len();
    }
}

pub(super) fn mount_arguments(
    snapshot: &Snapshot,
    mut empty_fd: impl FnMut() -> io::Result<RawFd>,
    mut descriptor: impl FnMut(DescriptorArg),
) -> io::Result<MountArgs> {
    let mut argv = MountArgs::default();
    let above = binds_above_user_owned_files(snapshot);
    let (first, rest): (Vec<_>, Vec<_>) = snapshot
        .mounts
        .iter()
        .partition(|(path, _)| above.contains(path.as_path()));
    for (path, mount) in first {
        append_mount(&mut argv, path, *mount, &mut empty_fd, &mut descriptor)?;
    }
    // Before every mask, so that a mask wins even over a file that should have
    // been skipped.
    for (path, text) in &snapshot.user_owned_files {
        argv.append(&[
            b"--perms",
            b"0444",
            b"--ro-bind-data",
            text.as_raw_fd().to_string().as_bytes(),
            path.as_os_str().as_bytes(),
        ]);
    }
    for (path, mount) in rest {
        append_mount(&mut argv, path, *mount, &mut empty_fd, &mut descriptor)?;
    }
    for (link, target) in &snapshot.links {
        argv.append(&[
            b"--symlink",
            target.as_os_str().as_bytes(),
            link.as_os_str().as_bytes(),
        ]);
    }
    if let Some((source, alias)) = &snapshot.executable_bind {
        argv.append(&[
            b"--ro-bind",
            source.as_os_str().as_bytes(),
            alias.as_os_str().as_bytes(),
        ]);
    }
    // Remount only the tmpfs, not its writable exception submounts.
    for (path, mount) in &snapshot.mounts {
        if *mount == Mount::PrivateDir {
            argv.append(&[b"--remount-ro", path.as_os_str().as_bytes()]);
        }
    }
    Ok(argv)
}

/// The binds of the user-owned files themselves and of the folders above them.
/// Bubblewrap binds from the host's own tree. A bind of `/etc`, which any mask
/// inside `/etc` needs, would therefore cover a copy mounted before it and show
/// root's file again. These binds can move ahead of unrelated mounts, because
/// every bind above one of them moves as well.
fn binds_above_user_owned_files(snapshot: &Snapshot) -> BTreeSet<&Path> {
    let mut binds = BTreeSet::new();
    for (file, _) in &snapshot.user_owned_files {
        let mut above: Vec<_> = file.ancestors().collect();
        above.reverse();
        for path in above {
            match snapshot.mounts.get(path) {
                Some(mount) if mount.hides_host() => break,
                Some(_) => {
                    binds.insert(path);
                }
                None => {}
            }
        }
    }
    binds
}

fn append_mount(
    argv: &mut MountArgs,
    path: &Path,
    mount: Mount,
    empty_fd: &mut impl FnMut() -> io::Result<RawFd>,
    descriptor: &mut impl FnMut(DescriptorArg),
) -> io::Result<()> {
    let path = path.as_os_str().as_bytes();
    match mount {
        Mount::Guard => argv.append(&[b"--dev-bind", path, path]),
        Mount::WriteException => argv.append(&[b"--bind", path, path]),
        Mount::ReadOnly | Mount::DeferredReadOnly | Mount::ReadException => {
            argv.append(&[b"--ro-bind", path, path]);
        }
        Mount::EmptyDir => {
            argv.append(&[b"--perms", b"0555", b"--tmpfs", path, b"--remount-ro", path])
        }
        Mount::NoSearchDir => {
            argv.append(&[b"--perms", b"0000", b"--tmpfs", path, b"--remount-ro", path])
        }
        // The private tmpfs needs only placeholders for binds from the host.
        Mount::PrivateDir => argv.append(&[b"--perms", b"0755", b"--tmpfs", path]),
        Mount::RuntimeDir => argv.append(&[b"--perms", b"0700", b"--tmpfs", path]),
        Mount::RuntimeEntry => argv.append(&[b"--bind-try", path, path]),
        Mount::EmptyFile => {
            let fd = empty_fd()?.to_string();
            argv.append(&[b"--perms", b"0444", b"--ro-bind-data"]);
            descriptor(DescriptorArg {
                index: argv.count,
                in_mount_args: true,
                role: DescriptorRole::EmptyFile,
            });
            argv.append(&[fd.as_bytes(), path]);
        }
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn sandbox_v2_mount_arguments_bind_exact_file_and_preserve_socket_exception() {
    use std::{fs, os::unix::net::UnixListener};

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let store = root.join("private");
    fs::create_dir(&store).unwrap();
    let file = store.join("example.txt");
    let neighbor = store.join("neighbor.txt");
    let socket = store.join("endpoint.sock");
    fs::write(&file, b"sample").unwrap();
    fs::write(&neighbor, b"neighbor").unwrap();
    let _listener = UnixListener::bind(&socket).unwrap();
    let mut profile =
        SandboxProfile::build(vec![], vec![], vec![], vec![], vec![], vec![], vec![], root)
            .unwrap();
    profile.data_policy.deny = vec![store.clone()];
    profile.linux_mounts = Some(crate::LinuxMountPolicy {
        allowed_sockets: vec![socket.clone()],
        ..Default::default()
    });
    let snapshot = Snapshot::take_with_read_only_files(
        &profile,
        Path::new("/bin/true"),
        std::slice::from_ref(&file),
    )
    .unwrap();
    let args = mount_arguments(&snapshot, || Ok(42), |_| {}).unwrap();
    let tokens: Vec<_> = args.bytes.split(|&byte| byte == 0).collect();
    for path in [&file, &socket] {
        let path = path.as_os_str().as_bytes();
        assert!(tokens
            .windows(3)
            .any(|args| args == [b"--ro-bind", path, path]));
    }
    assert!(!tokens.contains(&neighbor.as_os_str().as_bytes()));
    profile.linux_mounts.as_mut().unwrap().read_masks = vec![store];
    let error = Snapshot::take_with_read_only_files(&profile, Path::new("/bin/true"), &[file]);
    assert!(matches!(error, Err(detail) if detail.contains("conflicts with a denied path")));
}
