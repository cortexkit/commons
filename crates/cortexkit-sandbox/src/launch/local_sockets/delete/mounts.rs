use super::{at, fd_path, stat, EPERM};
use crate::DeleteRule;
use std::collections::BTreeMap;
use std::ffi::{CStr, CString, OsString};
use std::io;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use unicode_normalization::UnicodeNormalization;

pub(super) struct Mounts {
    entries: Vec<Mount>,
    bytewise_xfs: BTreeMap<(u32, u32), bool>,
}

struct Mount {
    id: u64,
    device: (u32, u32),
    root: PathBuf,
    target: PathBuf,
    kind: Vec<u8>,
    casefold_tmpfs: bool,
}

impl Mounts {
    pub fn load() -> io::Result<Self> {
        let mut mounts = Self::parse(&std::fs::read("/proc/self/mountinfo")?)
            .ok_or(io::ErrorKind::InvalidData)?;
        for mount in mounts
            .entries
            .iter()
            .filter(|mount| mount.kind.as_slice() == b"xfs")
        {
            // The XFS ASCII case-insensitive bit is fixed at filesystem
            // creation. A bind mount shares it with its source filesystem.
            if mounts.bytewise_xfs.contains_key(&mount.device) {
                continue;
            }
            if let Some(bytewise) = xfs_bytewise(mount) {
                mounts.bytewise_xfs.insert(mount.device, bytewise);
            }
        }
        Ok(mounts)
    }

    fn parse(text: &[u8]) -> Option<Self> {
        let mut mounts = Vec::new();
        for line in text
            .split(|&byte| byte == b'\n')
            .filter(|line| !line.is_empty())
        {
            let mut fields = line.split(|&byte| byte == b' ');
            let id = number(fields.next()?)?;
            fields.next()?; // parent mount ID
            let mut device = fields.next()?.split(|&byte| byte == b':');
            let device = (number(device.next()?)?, number(device.next()?)?);
            let root = path(fields.next()?)?;
            let target = path(fields.next()?)?;
            fields.find(|field| *field == b"-")?;
            let kind = fields.next()?.to_vec();
            fields.next()?; // mount source
            let casefold_tmpfs = fields
                .next()?
                .split(|&byte| byte == b',')
                .any(|option| option == b"casefold" || option.starts_with(b"casefold="));
            mounts.push(Mount {
                id,
                device,
                root,
                target,
                kind,
                casefold_tmpfs,
            });
        }
        Some(Self {
            entries: mounts,
            bytewise_xfs: BTreeMap::new(),
        })
    }

    /// Evaluate the namespace path and any other mount of the same subtree.
    /// A bind mount's root is relative to the filesystem, not the namespace.
    pub fn protected(
        &self,
        rule: &Names,
        parent: BorrowedFd<'_>,
        name: &CStr,
    ) -> Result<(bool, PathBuf), i32> {
        let info = stat(parent.as_raw_fd(), c"", libc::AT_EMPTY_PATH).map_err(|_| EPERM)?;
        if info.stx_mask & libc::STATX_MNT_ID == 0 {
            return Err(EPERM);
        }
        let mount = self
            .entries
            .iter()
            .find(|mount| mount.id == info.stx_mnt_id)
            .ok_or(EPERM)?;
        let parent_path = fd_path(parent)?;
        let name = std::ffi::OsStr::from_bytes(name.to_bytes());
        let visible = parent_path.join(name);
        let relative = parent_path.strip_prefix(&mount.target).map_err(|_| EPERM)?;
        let physical = mount.root.join(relative).join(name);
        let protected = self.blocks_on(rule, mount, &visible, &physical, || {
            case_sensitive(parent, &info).is_ok()
        });
        Ok((protected, visible))
    }

    fn blocks_on(
        &self,
        rules: &Names,
        mount: &Mount,
        visible: &Path,
        physical: &Path,
        bytewise_ancestors: impl FnOnce() -> bool,
    ) -> bool {
        // A filesystem can return the caller's spelling rather than the
        // stored spelling. If bytewise lookup isn't known, broaden protection
        // but never broaden an exception.
        let bytewise = match mount.kind.as_slice() {
            b"ramfs" | b"btrfs" => true,
            b"tmpfs" if !mount.casefold_tmpfs => true,
            b"xfs" => self.bytewise_xfs.get(&mount.device) == Some(&true),
            b"tmpfs" | b"ext2" | b"ext3" | b"ext4" | b"f2fs" => bytewise_ancestors(),
            _ => false,
        };
        rules.blocks(visible, bytewise)
            || self.alias_blocks(rules, mount.device, physical, bytewise)
    }

    fn alias_blocks(
        &self,
        rules: &Names,
        device: (u32, u32),
        physical: &Path,
        bytewise: bool,
    ) -> bool {
        let mut folded = None;
        for alias in self.entries.iter().filter(|alias| alias.device == device) {
            if let Ok(rest) = physical.strip_prefix(&alias.root) {
                if rules.blocks(&alias.target.join(rest), bytewise) {
                    return true;
                }
            } else if !bytewise {
                let physical = folded.get_or_insert_with(|| fold_path(physical));
                // This alias only matches after folding its mount root.
                // Its reconstructed spelling cannot establish an exception.
                if physical
                    .strip_prefix(fold_path(&alias.root))
                    .is_ok_and(|rest| {
                        rules
                            .folded_roots
                            .contains(&fold_path(&alias.target).join(rest))
                    })
                {
                    return true;
                }
            }
        }
        false
    }
}

pub(super) struct Names {
    rule: DeleteRule,
    folded_roots: ProtectedRoots,
}

struct ProtectedRoots {
    within: Vec<PathBuf>,
    deny: Vec<PathBuf>,
}

impl ProtectedRoots {
    fn contains(&self, folded_path: &Path) -> bool {
        protected(&self.within, &self.deny, folded_path).is_some()
    }
}

impl Names {
    pub fn new(rule: DeleteRule) -> Self {
        let folded = |paths: &[PathBuf]| paths.iter().map(|path| fold_path(path)).collect();
        let folded_roots = ProtectedRoots {
            within: folded(&rule.within),
            deny: folded(&rule.deny),
        };
        Self { rule, folded_roots }
    }

    fn blocks(&self, path: &Path, bytewise: bool) -> bool {
        let decision = if bytewise {
            protected(&self.rule.within, &self.rule.deny, path)
        } else {
            protected(
                &self.folded_roots.within,
                &self.folded_roots.deny,
                &fold_path(path),
            )
        };
        decision.is_some_and(|must_protect| must_protect || !self.is_excepted(path))
    }

    fn is_excepted(&self, path: &Path) -> bool {
        self.rule
            .allow
            .iter()
            .any(|dir| dir != path && path.starts_with(dir))
            || self.rule.hidden_in.iter().any(|dir| {
                path.strip_prefix(dir)
                    .ok()
                    .is_some_and(|rest| rest.as_os_str().as_bytes().starts_with(b"."))
            })
    }
}

/// None outside the protected tree. Inside it, true means no exception can
/// change the decision because the operation would remove a protected root,
/// a denied name, or an ancestor of one of those names.
fn protected(within: &[PathBuf], deny: &[PathBuf], path: &Path) -> Option<bool> {
    if within.iter().any(|root| root.starts_with(path)) {
        return Some(true);
    }
    within.iter().any(|root| path.starts_with(root)).then(|| {
        deny.iter()
            .any(|deny| path.starts_with(deny) || deny.starts_with(path))
    })
}

fn fold_path(path: &Path) -> PathBuf {
    let bytes = path.as_os_str().as_bytes();
    let mut folded = Vec::with_capacity(bytes.len());
    for (index, name) in bytes.split(|&byte| byte == b'/').enumerate() {
        if index != 0 {
            folded.push(b'/');
        }
        if name.is_ascii() {
            folded.extend(name.iter().map(u8::to_ascii_lowercase));
        } else if let Ok(unicode) = std::str::from_utf8(name) {
            for ch in unicode
                .nfd()
                .flat_map(char::to_uppercase)
                .flat_map(char::to_lowercase)
            {
                folded.extend_from_slice(ch.encode_utf8(&mut [0; 4]).as_bytes());
            }
        } else {
            folded.extend(name.iter().map(u8::to_ascii_lowercase));
        }
    }
    PathBuf::from(OsString::from_vec(folded))
}

fn xfs_bytewise(mount: &Mount) -> Option<bool> {
    // xfs_fsop_geom_v1 has a stable 120-byte layout on both 64-bit ABIs.
    #[repr(C)]
    struct Geometry {
        before_flags: [u8; 100],
        flags: u32,
        after_flags: [u8; 16],
    }
    const XFS_IOC_FSGEOMETRY_V1: libc::c_ulong = 0x8078_5864;
    const XFS_ASCII_CI: u32 = 1 << 12;
    let path = CString::new(mount.target.as_os_str().as_bytes()).ok()?;
    let directory = at(
        libc::AT_FDCWD,
        &path,
        libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NONBLOCK,
    )
    .ok()?;
    let fd = directory.as_raw_fd();
    let info = stat(fd, c"", libc::AT_EMPTY_PATH).ok()?;
    if info.stx_mask & libc::STATX_MNT_ID == 0 || info.stx_mnt_id != mount.id {
        return None;
    }
    let mut geometry = std::mem::MaybeUninit::<Geometry>::zeroed();
    // SAFETY: the ioctl only writes the V1 geometry structure to this buffer.
    if unsafe { libc::ioctl(fd, XFS_IOC_FSGEOMETRY_V1, geometry.as_mut_ptr()) } < 0 {
        return None;
    }
    // SAFETY: the ioctl succeeded and filled the structure.
    Some(unsafe { geometry.assume_init() }.flags & XFS_ASCII_CI == 0)
}

fn case_sensitive(parent: BorrowedFd<'_>, info: &libc::statx) -> Result<(), i32> {
    // FS_IOC_GETFLAGS uses a long in the request number and writes an int.
    const GET_FLAGS: libc::c_ulong = 0x8008_6601;
    const CASEFOLD: libc::c_int = 0x4000_0000;
    let mut at_parent = None;
    loop {
        let fd = at_parent.as_ref().map_or(parent, AsFd::as_fd).as_raw_fd();
        let dir = at(
            fd,
            c".",
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NONBLOCK,
        )?;
        let mut flags: libc::c_int = 0;
        // SAFETY: this ioctl writes one integer to the supplied pointer.
        if unsafe { libc::ioctl(dir.as_raw_fd(), GET_FLAGS, &mut flags) } < 0
            || flags & CASEFOLD != 0
        {
            return Err(EPERM);
        }
        let above = at(fd, c"..", libc::O_PATH | libc::O_DIRECTORY)?;
        let current = stat(fd, c"", libc::AT_EMPTY_PATH)?;
        let upper = stat(above.as_raw_fd(), c"", libc::AT_EMPTY_PATH)?;
        if upper.stx_mnt_id != info.stx_mnt_id || upper.stx_ino == current.stx_ino {
            return Ok(());
        }
        at_parent = Some(above);
    }
}

fn number<T: std::str::FromStr>(bytes: &[u8]) -> Option<T> {
    std::str::from_utf8(bytes).ok()?.parse().ok()
}

fn path(bytes: &[u8]) -> Option<PathBuf> {
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut bytes = bytes.iter().copied();
    while let Some(byte) = bytes.next() {
        decoded.push(if byte == b'\\' {
            let a = bytes.next()?.checked_sub(b'0')?;
            let b = bytes.next()?.checked_sub(b'0')?;
            let c = bytes.next()?.checked_sub(b'0')?;
            if a > 3 || b > 7 || c > 7 {
                return None;
            }
            a * 64 + b * 8 + c
        } else {
            byte
        });
    }
    let path = PathBuf::from(OsString::from_vec(decoded));
    path.is_absolute().then_some(path)
}

#[test]
fn delete_protection_checks_the_origin_of_a_bind_mount() {
    let mounts = Mounts::parse(
        b"21 20 8:1 / / rw - ext4 /dev/sda1 rw\n\
        22 21 8:1 /home/held /tmp/other\\040name rw - ext4 /dev/sda1 rw\n\
        23 21 0:44 / /tmp/elsewhere rw - tmpfs tmpfs rw\n",
    )
    .unwrap();
    let rules = Names::new(DeleteRule {
        within: vec!["/home/held".into()],
        allow: vec!["/home/held/work".into()],
        deny: vec!["/home/held/work/keys".into()],
        ..Default::default()
    });
    assert_eq!(mounts.entries[1].target, Path::new("/tmp/other name"));
    assert!(mounts.alias_blocks(&rules, (8, 1), Path::new("/home/held/doc"), true));
    assert!(!mounts.alias_blocks(&rules, (8, 1), Path::new("/home/held/work/note"), true));
    assert!(mounts.alias_blocks(
        &rules,
        (8, 1),
        Path::new("/home/held/work/keys/secret"),
        true
    ));
    assert!(!mounts.alias_blocks(&rules, (0, 44), Path::new("/home/held/doc"), true));
}

#[test]
fn delete_protection_allows_exact_exceptions_on_unknown_filesystems() {
    let rules = Names::new(DeleteRule {
        within: vec![
            "/home/held".into(),
            "/home/Café".into(),
            "/home/sk".into(),
            PathBuf::from(OsString::from_vec(b"/home/Raw\xff".to_vec())),
        ],
        allow: vec!["/home/held/work".into()],
        hidden_in: vec!["/home/held".into()],
        deny: vec!["/home/held/work/Keys".into()],
    });
    for kind in [
        "btrfs", "overlay", "9p", "fuseblk", "nfs4", "unknown", "ext4",
    ] {
        let line = format!("21 20 8:1 / / rw - {kind} none rw\n");
        let mounts = Mounts::parse(line.as_bytes()).unwrap();
        // For ext4, emulate a casefolded directory or an unreadable flag.
        let blocks =
            |path: &Path| mounts.blocks_on(&rules, &mounts.entries[0], path, path, || false);
        assert!(!blocks(Path::new("/home/held/work/x")), "{kind}");
        assert!(!blocks(Path::new("/home/held/.cache/x")), "{kind}");
        assert!(!blocks(Path::new("/home/sibling/x")), "{kind}");
        assert!(blocks(Path::new("/home/held/WORK/x")), "{kind}");
        assert!(blocks(Path::new("/home/held/work/Keys/x")), "{kind}");
        for alternate in [
            "/home/Held/doc",
            "/home/HELD/doc",
            "/home/Cafe\u{301}/doc",
            "/home/ſK/doc",
            "/home/HELD/.cache/x",
            "/home/held/work/KEYS/doc",
        ] {
            assert_eq!(
                blocks(Path::new(alternate)),
                kind != "btrfs",
                "{kind}: {alternate}"
            );
        }
        let raw = OsString::from_vec(b"/home/RAW\xff/doc".to_vec());
        assert_eq!(blocks(Path::new(&raw)), kind != "btrfs", "{kind}");
        let mixed = OsString::from_vec(b"/home/Cafe\xcc\x81/\xff".to_vec());
        assert_eq!(blocks(Path::new(&mixed)), kind != "btrfs", "{kind}");
    }
}

#[test]
fn delete_protection_matches_folded_bind_roots_without_granting_exceptions() {
    let mounts = Mounts::parse(
        b"21 20 0:44 / /view rw - nfs4 none rw\n\
        22 21 0:44 /Held /bound rw - nfs4 none rw\n",
    )
    .unwrap();
    let rules = Names::new(DeleteRule {
        within: vec!["/bound".into()],
        allow: vec!["/bound/work".into()],
        ..Default::default()
    });
    assert!(mounts.alias_blocks(&rules, (0, 44), Path::new("/HELD/doc"), false));
    assert!(mounts.alias_blocks(&rules, (0, 44), Path::new("/HELD/work/doc"), false));
    assert!(!mounts.alias_blocks(&rules, (0, 44), Path::new("/Held/work/doc"), false));
}
