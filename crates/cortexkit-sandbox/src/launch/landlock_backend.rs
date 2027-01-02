//! Linux rule building and application for a dedicated launcher process.

use crate::profile::read_split::{
    paths_overlap, split_root_read_grants, ReadDirectoryLister, SecureReadDirectoryLister,
};
use crate::{ReadPolicy, ReadableNames, SandboxProfile};
use landlock::{
    Access, AccessFs, BitFlags, CompatLevel, Compatible, LandlockStatus, PathBeneath, Ruleset,
    RulesetAttr, RulesetCreated, RulesetCreatedAttr, RulesetStatus, Scope, ABI,
};
use std::ffi::{CString, OsStr};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::FileTypeExt;
use std::path::{Component, Path, PathBuf};
use std::{borrow::Cow, collections::BTreeMap};

/// Highest ABI understood by the pinned landlock crate.
pub const TARGET_ABI: ABI = ABI::V7;
/// Links can't widen access on any version: V1 refuses every link and rename
/// between two folders, and from V2 on the handled `Refer` right decides.
pub const REQUIRED_REFER_ABI: ABI = ABI::V1;
/// The oldest version that can hold the write allow-list. Before
/// [`TRUNCATE_ABI`], a system call filter covers what it leaves open.
pub const REQUIRED_WRITE_ABI: ABI = ABI::V1;
/// V3 adds the right to truncate a file by name.
const TRUNCATE_ABI: ABI = ABI::V3;
/// V6 adds the signal and abstract Unix socket scopes.
pub(super) const SIGNAL_ABI: ABI = ABI::V6;

pub(super) fn native_abi() -> Option<u32> {
    let version = query_native_abi().ok().flatten();
    #[cfg(test)]
    let version = version.map(|version| version.min(KERNEL_ABI.get()));
    version
}

fn query_native_abi() -> std::io::Result<Option<u32>> {
    // SAFETY: LANDLOCK_CREATE_RULESET_VERSION accepts a null attributes pointer
    // and zero size and queries the ABI without creating a ruleset.
    let version = unsafe {
        libc::syscall(
            libc::SYS_landlock_create_ruleset,
            std::ptr::null::<libc::c_void>(),
            0usize,
            1u32,
        )
    };
    if version > 0 {
        return Ok(Some((version as u32).min(TARGET_ABI as u32)));
    }
    let error = std::io::Error::last_os_error();
    match error.raw_os_error() {
        Some(libc::ENOSYS | libc::EOPNOTSUPP) => Ok(None),
        _ => Err(error),
    }
}

#[cfg(test)]
thread_local! {
    /// Lets a test see this thread's kernel as an older one. Rights that this
    /// version doesn't know are then not requested, and so not enforced.
    static KERNEL_ABI: std::cell::Cell<u32> = const { std::cell::Cell::new(TARGET_ABI as u32) };
}

fn abi_from(version: u32) -> ABI {
    match version {
        0 => ABI::Unsupported,
        1 => ABI::V1,
        2 => ABI::V2,
        3 => ABI::V3,
        4 => ABI::V4,
        5 => ABI::V5,
        6 => ABI::V6,
        _ => ABI::V7,
    }
}

#[derive(Debug)]
#[non_exhaustive]
pub enum ApplyError {
    Unavailable(String),
    Rule(String),
}

impl From<String> for ApplyError {
    fn from(error: String) -> Self {
        Self::Rule(error)
    }
}

impl std::fmt::Display for ApplyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unavailable(detail) | Self::Rule(detail) => f.write_str(detail),
        }
    }
}

impl std::error::Error for ApplyError {}

#[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
pub(crate) fn confine_to_readable_directories(readable: &[OwnedFd]) -> Result<(), ApplyError> {
    let Some(abi) = query_native_abi().map_err(|error| error.to_string())? else {
        // With no new opens, seccomp alone can keep the descriptor-only policy.
        return if readable.is_empty() {
            Ok(())
        } else {
            Err("the kernel does not provide Landlock".to_owned().into())
        };
    };
    // The syscall filter also covers operations Landlock does not mediate,
    // like path-based stat. Mapping a readable file does not grant execve.
    let mut rules = Ruleset::default()
        .set_compatibility(CompatLevel::HardRequirement)
        .handle_access(AccessFs::from_all(abi_from(abi)))
        .map_err(|error| error.to_string())?
        .create()
        .map_err(|error| error.to_string())?;
    for directory in readable {
        rules = rules
            .add_rule(PathBeneath::new(
                directory,
                AccessFs::ReadFile | AccessFs::ReadDir,
            ))
            .map_err(|error| error.to_string())?;
    }
    let status = rules.restrict_self().map_err(|error| error.to_string())?;
    if status.ruleset != RulesetStatus::FullyEnforced {
        return Err("the kernel did not enforce all requested filesystem rights"
            .to_owned()
            .into());
    }
    Ok(())
}

#[derive(Debug)]
pub struct AppliedLandlock {
    pub effective_abi: ABI,
    pub partially_enforced: bool,
    pub yama_same_uid_exposed: bool,
    pub signal_scope_enforced: bool,
    pub unenforced_reads: Vec<PathBuf>,
}

/// Apply direct Landlock rules to the current thread. The caller must arrange
/// descriptor hygiene and must not run a target if this returns an error.
pub fn apply(
    profile: &SandboxProfile,
    exact_write_denies: &[PathBuf],
) -> Result<AppliedLandlock, ApplyError> {
    apply_direct::<KernelRules>(profile, exact_write_denies, &mut SecureReadDirectoryLister)
}

fn apply_direct<R: RuleSink>(
    profile: &SandboxProfile,
    exact_write_denies: &[PathBuf],
    inventory: &mut impl ReadDirectoryLister,
) -> Result<R::Output, ApplyError> {
    if profile.reads == ReadPolicy::DenyList {
        return apply_split_root_reads::<R>(profile, inventory);
    }
    apply_allow_list::<R>(profile, exact_write_denies, true, Vec::new())
}

pub(super) fn apply_inside_bubblewrap(
    profile: &SandboxProfile,
) -> Result<AppliedLandlock, ApplyError> {
    apply_inner::<KernelRules>(profile)
}

fn apply_inner<R: RuleSink>(profile: &SandboxProfile) -> Result<R::Output, ApplyError> {
    if profile.reads == ReadPolicy::DenyList {
        // The mounts enforce the path policy; Landlock only adds signal scoping.
        return apply_signal_only::<R>(profile.scope_signals);
    }
    apply_allow_list::<R>(profile, &[], true, Vec::new())
}

fn apply_split_root_reads<R: RuleSink>(
    profile: &SandboxProfile,
    inventory: &mut impl ReadDirectoryLister,
) -> Result<R::Output, ApplyError> {
    let (reads, listed) = split_root_read_grants(&profile.read_deny, inventory)?;
    let unenforced_reads = profile
        .read_deny
        .iter()
        .filter(|deny| is_unix_socket(deny) || reads.iter().any(|grant| paths_overlap(deny, grant)))
        .cloned()
        .collect();
    let root = Path::new("/");
    apply_paths::<R>(
        reads
            .iter()
            .map(|path| (path.as_path(), listed.binary_search(path).is_ok())),
        [root],
        SpecialReadGrants {
            // Directory listings remain broad; file contents and execution do not.
            listing_dirs: &[root.to_path_buf()],
            ..Default::default()
        },
        RuleOptions {
            scope_signals: profile.scope_signals,
            allow_refer: true,
            unenforced_reads,
            yama_same_uid_exposed: false,
            writes_everywhere: false,
        },
        Vec::new(),
    )
}

pub(super) fn is_unix_socket(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|metadata| metadata.file_type().is_socket())
}

/// Apply allow-list rules with additional, already opened write paths. This
/// lets a caller pin an inventory before applying the rules. The caller must
/// validate those write paths and close unrelated descriptors first.
pub fn apply_with_opened_writes(
    profile: &SandboxProfile,
    exact_write_denies: &[PathBuf],
    allow_refer: bool,
    opened_writes: Vec<(PathBuf, OpenedRulePath)>,
) -> Result<AppliedLandlock, ApplyError> {
    apply_allow_list::<KernelRules>(profile, exact_write_denies, allow_refer, opened_writes)
}

fn apply_allow_list<R: RuleSink>(
    profile: &SandboxProfile,
    exact_write_denies: &[PathBuf],
    allow_refer: bool,
    opened_writes: Vec<(PathBuf, OpenedRulePath)>,
) -> Result<R::Output, ApplyError> {
    // A changed symlink must not turn a mandatory deny into an additive grant.
    for (grants, denies) in [
        (
            profile
                .read_allow
                .iter()
                .map(PathBuf::as_path)
                .collect::<Vec<_>>(),
            &profile.read_deny,
        ),
        (
            profile
                .write_allow_roots()
                .into_iter()
                .chain(profile.writable_files.iter().map(PathBuf::as_path))
                .collect(),
            &profile.write_deny,
        ),
    ] {
        for grant in grants {
            for deny in denies {
                if grant.starts_with(deny) || deny.starts_with(grant) {
                    return Err(format!(
                        "Landlock grant {} overlaps mandatory deny {}",
                        grant.display(),
                        deny.display()
                    )
                    .into());
                }
            }
        }
    }
    profile
        .data_policy
        .validate_grants(
            profile.read_allow.iter().map(PathBuf::as_path),
            &profile.data_policy.read_allow,
            &profile.writable_files,
        )
        .map_err(|error| error.to_string())?;
    profile
        .data_policy
        .validate_grants(
            profile
                .write_allow_roots()
                .into_iter()
                .chain(profile.writable_files.iter().map(PathBuf::as_path)),
            &profile.data_policy.write_allow,
            &profile.writable_files,
        )
        .map_err(|error| error.to_string())?;
    let mut session_reads = profile
        .data_policy
        .readable_names_in
        .as_ref()
        .map(named_read_paths)
        .transpose()?
        .unwrap_or_default();
    session_reads.retain(|path| {
        !profile
            .read_deny
            .iter()
            .any(|deny| path.starts_with(deny) || deny.starts_with(path))
    });
    // Landlock can omit individual file rules without changing directory grants.
    // A file must also exist because each rule is tied to an opened path.
    let writable_files = profile
        .writable_files
        .iter()
        .filter(|file| !exact_write_denies.contains(file) && file.is_file())
        .map(PathBuf::as_path);
    // Git and other standard tools open /dev/null read-write; granting only
    // file rights on this sink does not make any persistent path writable.
    apply_paths::<R>(
        profile
            .read_allow
            .iter()
            .map(|path| (path.as_path(), profile.read_allow_listed.contains(path))),
        profile
            .write_allow_roots()
            .into_iter()
            .chain(writable_files)
            .chain([Path::new("/dev/null")]),
        SpecialReadGrants {
            session_files: &session_reads,
            listing_dirs: &profile.list_directories,
        },
        RuleOptions {
            yama_same_uid_exposed: yama_same_uid_exposed(),
            scope_signals: profile.scope_signals,
            allow_refer,
            unenforced_reads: Vec::new(),
            writes_everywhere: false,
        },
        opened_writes,
    )
}

#[derive(Clone, Copy)]
enum NameLayout {
    Directory,
    Flat,
}

#[cfg(test)]
thread_local! {
    static SESSION_READ_BUFFER_PEAK: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Tracks, in tests, the most task candidates held at once while scanning.
fn record_session_read_buffer(_buffered: usize) {
    #[cfg(test)]
    SESSION_READ_BUFFER_PEAK.with(|peak| peak.set(peak.get().max(_buffered)));
}

#[cfg(test)]
fn reset_session_read_buffer_peak() {
    SESSION_READ_BUFFER_PEAK.with(|peak| peak.set(0));
}

#[cfg(test)]
fn session_read_buffer_peak() -> usize {
    SESSION_READ_BUFFER_PEAK.with(std::cell::Cell::get)
}

pub(super) fn named_read_paths(names: &ReadableNames) -> Result<Vec<PathBuf>, String> {
    let root = &names.dir;
    let matches_id = |id: &str| {
        id.strip_prefix(&names.prefix).is_some_and(|suffix| {
            suffix.len() == names.hex_digits
                && suffix
                    .bytes()
                    .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
        })
    };
    let mut tasks = std::collections::HashMap::<String, (std::time::SystemTime, NameLayout)>::new();
    let mut ranked =
        std::collections::BTreeSet::<(std::cmp::Reverse<std::time::SystemTime>, String)>::new();
    for entry in
        std::fs::read_dir(root).map_err(|error| format!("cannot enumerate named reads: {error}"))?
    {
        let entry = entry.map_err(|error| format!("cannot enumerate named read entry: {error}"))?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let metadata = match entry.path().symlink_metadata() {
            Ok(metadata) if !metadata.file_type().is_symlink() => metadata,
            _ => continue,
        };
        let (task, layout) = if matches_id(name) && metadata.is_dir() {
            (name, NameLayout::Directory)
        } else if let Some((id, _)) = name.split_once('.') {
            if !matches_id(id) || !metadata.is_file() {
                continue;
            }
            (id, NameLayout::Flat)
        } else {
            continue;
        };
        let modified = metadata.modified().unwrap_or(std::time::UNIX_EPOCH);
        // Keep only the best ids seen so far. An id's entries can arrive in any
        // order, so a held id moves to its newest entry; an evicted id can
        // return only with a newer entry that again ranks within the budget.
        if let Some(held) = tasks.get_mut(task) {
            if modified > held.0 {
                ranked.remove(&(std::cmp::Reverse(held.0), task.to_string()));
                ranked.insert((std::cmp::Reverse(modified), task.to_string()));
                *held = (modified, layout);
            }
            continue;
        }
        let key = (std::cmp::Reverse(modified), task.to_string());
        if ranked.len() >= names.max_entries {
            if !ranked.last().is_some_and(|worst| key < *worst) {
                continue;
            }
            if let Some((_, evicted)) = ranked.pop_last() {
                tasks.remove(&evicted);
            }
        }
        ranked.insert(key);
        tasks.insert(task.to_string(), (modified, layout));
        record_session_read_buffer(tasks.len());
    }
    // Newest first, ties by id. Old tasks beyond this snapshot stay unreadable;
    // never substitute a parent directory grant when a session has more saved
    // commands than the budget.
    let tasks = ranked
        .into_iter()
        .filter_map(|(_, task)| tasks.remove(&task).map(|value| (task, value)))
        .collect::<Vec<_>>();
    let mut paths = Vec::new();
    for (task, (_, layout)) in tasks {
        let readable = match layout {
            NameLayout::Directory => &names.directory_names,
            NameLayout::Flat => &names.flat_names,
        };
        for name in readable {
            let path = match layout {
                NameLayout::Directory => root.join(&task).join(name),
                NameLayout::Flat => root.join(format!("{task}.{name}")),
            };
            // Landlock opens every component without following symlinks. Skip
            // replaced or missing files rather than resolving them to new grants.
            if path
                .symlink_metadata()
                .is_ok_and(|metadata| metadata.is_file())
                && path.canonicalize().is_ok_and(|canonical| canonical == path)
            {
                paths.push(path);
            }
        }
    }
    Ok(paths)
}

fn apply_signal_only<R: RuleSink>(scope_signals: bool) -> Result<R::Output, ApplyError> {
    apply_paths::<R>(
        [(Path::new("/"), false)],
        [Path::new("/")],
        SpecialReadGrants::default(),
        RuleOptions {
            yama_same_uid_exposed: false,
            scope_signals,
            allow_refer: true,
            unenforced_reads: Vec::new(),
            writes_everywhere: false,
        },
        Vec::new(),
    )
}

#[derive(Default)]
struct SpecialReadGrants<'a> {
    session_files: &'a [PathBuf],
    listing_dirs: &'a [PathBuf],
}

struct RuleOptions {
    yama_same_uid_exposed: bool,
    scope_signals: bool,
    allow_refer: bool,
    unenforced_reads: Vec<PathBuf>,
    /// Set while the rules are added, when one of them grants `/` for writing.
    writes_everywhere: bool,
}

trait RuleSink: Sized {
    type Output;
    fn start(handled_access: BitFlags<AccessFs>) -> Result<Self, ApplyError>;
    fn add(
        &mut self,
        path: &Path,
        opened: OpenedRulePath,
        access: BitFlags<AccessFs>,
        purpose: &str,
    ) -> Result<(), ApplyError>;
    fn finish(self, options: RuleOptions) -> Result<Self::Output, ApplyError>;
}

fn apply_paths<'a, R: RuleSink>(
    read_paths: impl IntoIterator<Item = (&'a Path, bool)>,
    write_paths: impl IntoIterator<Item = &'a Path>,
    special_reads: SpecialReadGrants<'_>,
    options: RuleOptions,
    opened_writes: Vec<(PathBuf, OpenedRulePath)>,
) -> Result<R::Output, ApplyError> {
    let read_access = AccessFs::from_read(TARGET_ABI);
    // Refer is a V2 write-class right. Granting it only with writable-root
    // rules keeps in-root renames working without allowing access widening.
    let mut write_access = AccessFs::from_write(TARGET_ABI) & !AccessFs::IoctlDev;
    let handled_access = read_access | write_access;
    if !options.allow_refer {
        write_access &= !AccessFs::Refer;
    }
    let mut rules = R::start(handled_access)?;
    let mut options = options;

    let mut read_paths = read_paths.into_iter().collect::<BTreeMap<_, _>>();
    let write_rules = write_paths
        .into_iter()
        .map(|path| {
            open_rule_path(path)
                .map(|opened| (Cow::Borrowed(path), opened))
                .map_err(|error| error.to_string())
        })
        .chain(
            opened_writes
                .into_iter()
                .map(|(path, opened)| Ok((Cow::Owned(path), opened))),
        );
    for rule in write_rules {
        let (path, opened) = rule?;
        options.writes_everywhere |= path.as_ref() == Path::new("/");
        let access = if read_paths.remove(path.as_ref()).is_some() {
            read_access | write_access
        } else if opened.is_dir
            && special_reads
                .listing_dirs
                .iter()
                .any(|dir| dir.as_path() == path.as_ref())
        {
            write_access | AccessFs::ReadDir
        } else {
            write_access
        };
        let access = access_for_opened_path(access, opened.is_dir);
        rules.add(path.as_ref(), opened, access, "access")?;
    }

    for (path, from_listing) in read_paths {
        let Some(opened) = open_read_rule_path(path, from_listing)? else {
            continue;
        };
        let access = access_for_opened_path(read_access, opened.is_dir);
        rules.add(path, opened, access, "reads")?;
    }

    for path in special_reads.session_files {
        let Some(opened) = open_read_rule_path(path, true)? else {
            continue;
        };
        if opened.is_dir {
            return Err(format!("named read file became a directory: {}", path.display()).into());
        }
        rules.add(
            path,
            opened,
            access_for_opened_path(read_access, false),
            "named reads",
        )?;
    }
    rules.finish(options)
}

struct KernelRules {
    ruleset: Option<RulesetCreated>,
    /// The rights this kernel knows. Asking for more would make it report a
    /// ruleset that it enforces only in part.
    known: BitFlags<AccessFs>,
}

impl RuleSink for KernelRules {
    type Output = AppliedLandlock;

    fn start(handled_access: BitFlags<AccessFs>) -> Result<Self, ApplyError> {
        let abi = abi_from(native_abi().unwrap_or(0));
        // `from_all` is empty for an unsupported kernel; `finish` names the cause.
        let known = if abi == ABI::Unsupported {
            handled_access
        } else {
            AccessFs::from_all(abi)
        };
        let ruleset = Ruleset::default()
            .set_compatibility(CompatLevel::BestEffort)
            .handle_access(handled_access & known)
            .map_err(|error| format!("failed to configure Landlock filesystem access: {error}"))?
            .create()
            .map_err(|error| format!("failed to create Landlock ruleset: {error}"))?;
        Ok(Self {
            ruleset: Some(ruleset),
            known,
        })
    }

    fn add(
        &mut self,
        path: &Path,
        opened: OpenedRulePath,
        access: BitFlags<AccessFs>,
        purpose: &str,
    ) -> Result<(), ApplyError> {
        let access = access & self.known;
        self.ruleset = Some(
            self.ruleset
                .take()
                .expect("ruleset under construction")
                .add_rule(PathBeneath::new(opened.fd, access))
                .map_err(|error| {
                    format!(
                        "failed to grant Landlock {purpose} beneath {}: {error}",
                        path.display()
                    )
                })?,
        );
        Ok(())
    }

    fn finish(self, options: RuleOptions) -> Result<AppliedLandlock, ApplyError> {
        apply_filesystem(self.ruleset.expect("ruleset under construction"), options)
    }
}

fn apply_filesystem(
    ruleset: RulesetCreated,
    options: RuleOptions,
) -> Result<AppliedLandlock, ApplyError> {
    let status = ruleset
        .restrict_self()
        .map_err(|error| format!("failed to restrict process with Landlock: {error}"))?;
    if status.ruleset == RulesetStatus::NotEnforced {
        return Err(ApplyError::Unavailable(
            "Landlock ruleset was not enforced".into(),
        ));
    }

    #[allow(unused_mut)]
    let mut effective_abi = match status.landlock {
        LandlockStatus::Available { effective_abi, .. } => effective_abi,
        LandlockStatus::NotEnabled => {
            return Err(ApplyError::Unavailable(
                "Landlock is disabled by the kernel".into(),
            ))
        }
        LandlockStatus::NotImplemented => {
            return Err(ApplyError::Unavailable(
                "Landlock is not implemented by this kernel".into(),
            ));
        }
    };
    #[cfg(test)]
    {
        effective_abi = effective_abi.min(abi_from(KERNEL_ABI.get()));
    }
    validate_required_abi(effective_abi).map_err(ApplyError::Unavailable)?;
    if status.ruleset == RulesetStatus::PartiallyEnforced {
        return Err(ApplyError::Unavailable(
            "Landlock did not fully enforce the mandatory read, write, and refer rights".into(),
        ));
    }

    if effective_abi < TRUNCATE_ABI && !options.writes_everywhere {
        super::truncate_filter::install().map_err(|error| {
            ApplyError::Unavailable(format!(
                "Landlock {} cannot enforce truncate rights, and the system call filter for them failed: {error}",
                abi_label(effective_abi)
            ))
        })?;
    }

    Ok(AppliedLandlock {
        effective_abi,
        partially_enforced: false,
        yama_same_uid_exposed: options.yama_same_uid_exposed,
        signal_scope_enforced: requested_scope(options.scope_signals)
            .map(apply_scope)
            .transpose()?
            .unwrap_or(false),
        unenforced_reads: options.unenforced_reads,
    })
}

fn requested_scope(scope_signals: bool) -> Option<Scope> {
    scope_signals.then_some(Scope::Signal)
}

/// Deny connections to abstract Unix sockets created outside this process and
/// its descendants. Returns whether the kernel enforces it.
pub(super) fn scope_abstract_sockets() -> Result<bool, ApplyError> {
    apply_scope(Scope::AbstractUnixSocket).map_err(Into::into)
}

fn apply_scope(scope: Scope) -> Result<bool, String> {
    // Keep optional ABI 6 scoping separate from mandatory filesystem rights:
    // an older kernel must not downgrade the filesystem enforcement check
    // merely because it cannot mediate signals or abstract sockets.
    if native_abi().is_none_or(|abi| abi < SIGNAL_ABI as u32) {
        return Ok(false);
    }
    // Every Landlock layer refuses links and renames between two folders unless
    // it handles `Refer` and grants it, also a layer that restricts no other
    // file access. This one grants it everywhere; the layer with the path rules
    // decides.
    let root = open_filesystem_root().map_err(|error| error.to_string())?;
    let status = Ruleset::default()
        .set_compatibility(CompatLevel::BestEffort)
        .handle_access(AccessFs::Refer)
        .map_err(|error| format!("failed to configure Landlock renames: {error}"))?
        .scope(scope)
        .map_err(|error| format!("failed to configure Landlock scope {scope:?}: {error}"))?
        .create()
        .map_err(|error| format!("failed to create Landlock scope {scope:?}: {error}"))?
        .add_rule(PathBeneath::new(root, AccessFs::Refer))
        .map_err(|error| format!("failed to allow renames in Landlock scope {scope:?}: {error}"))?
        .restrict_self()
        .map_err(|error| format!("failed to apply Landlock scope {scope:?}: {error}"))?;
    Ok(status.ruleset == RulesetStatus::FullyEnforced)
}

/// A pre-kernel Landlock rule trace. Access bits are those passed to Landlock
/// after masking by opened file type, before kernel ABI compatibility filtering.
#[cfg(any(test, feature = "test-support"))]
#[derive(Debug)]
#[non_exhaustive]
pub struct LandlockTrace {
    pub handled_access: BitFlags<AccessFs>,
    pub rules: Vec<(PathBuf, BitFlags<AccessFs>)>,
    pub signal_scope: Option<Scope>,
}

#[cfg(any(test, feature = "test-support"))]
impl RuleSink for LandlockTrace {
    type Output = Self;

    fn start(handled_access: BitFlags<AccessFs>) -> Result<Self, ApplyError> {
        Ok(Self {
            handled_access,
            rules: Vec::new(),
            signal_scope: None,
        })
    }

    fn add(
        &mut self,
        path: &Path,
        _opened: OpenedRulePath,
        access: BitFlags<AccessFs>,
        _purpose: &str,
    ) -> Result<(), ApplyError> {
        self.rules.push((path.to_owned(), access));
        Ok(())
    }

    fn finish(mut self, options: RuleOptions) -> Result<Self, ApplyError> {
        self.signal_scope = requested_scope(options.scope_signals);
        Ok(self)
    }
}

#[cfg(any(test, feature = "test-support"))]
pub(super) fn trace_inner(profile: &SandboxProfile) -> Result<LandlockTrace, ApplyError> {
    apply_inner::<LandlockTrace>(profile)
}

#[cfg(any(test, feature = "test-support"))]
pub(super) fn trace_direct(
    profile: &SandboxProfile,
    exact_write_denies: &[PathBuf],
    inventory: &mut impl ReadDirectoryLister,
) -> Result<LandlockTrace, ApplyError> {
    apply_direct::<LandlockTrace>(profile, exact_write_denies, inventory)
}

fn access_for_opened_path(access: BitFlags<AccessFs>, is_dir: bool) -> BitFlags<AccessFs> {
    if is_dir {
        access
    } else {
        access & AccessFs::from_file(TARGET_ABI)
    }
}

fn validate_required_abi(effective_abi: ABI) -> Result<(), String> {
    if effective_abi < REQUIRED_WRITE_ABI {
        return Err(format!(
            "Landlock {} or newer is required",
            abi_label(REQUIRED_WRITE_ABI)
        ));
    }
    Ok(())
}

fn yama_same_uid_exposed() -> bool {
    yama_value_same_uid_exposed(std::fs::read_to_string("/proc/sys/kernel/yama/ptrace_scope").ok())
}

fn yama_value_same_uid_exposed(value: Option<String>) -> bool {
    value
        .and_then(|value| value.trim().parse::<u32>().ok())
        .is_none_or(|scope| scope == 0)
}

/// A pinned inode and its directory status for installing a Landlock rule.
pub struct OpenedRulePath {
    pub fd: OwnedFd,
    pub is_dir: bool,
}

fn open_read_rule_path(path: &Path, from_listing: bool) -> Result<Option<OpenedRulePath>, String> {
    match open_rule_path(path) {
        Ok(opened) => Ok(Some(opened)),
        // A child can disappear even after launcher validation. Removing this
        // read rule cannot widen access; never substitute its parent directory.
        Err(error) if from_listing && error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

fn open_rule_path(path: &Path) -> std::io::Result<OpenedRulePath> {
    if !path.is_absolute() {
        return Err(std::io::Error::other(format!(
            "Landlock rule path is not absolute: {}",
            path.display()
        )));
    }
    if path == Path::new("/") {
        let fd = open_filesystem_root()?;
        return Ok(OpenedRulePath { fd, is_dir: true });
    }

    let parent = path.parent().ok_or_else(|| {
        std::io::Error::other(format!(
            "Landlock rule path has no parent directory: {}",
            path.display()
        ))
    })?;
    let name = path.file_name().ok_or_else(|| {
        std::io::Error::other(format!(
            "Landlock rule path has no final component: {}",
            path.display()
        ))
    })?;
    let parent_fd = open_directory_no_symlinks(parent)?;
    let fd = open_relative_no_symlinks(parent_fd.as_fd(), name, false).map_err(|error| {
        std::io::Error::new(
            error.kind(),
            format!("failed to securely open {}: {error}", path.display()),
        )
    })?;
    let metadata = fstat_fd(&fd).map_err(|error| {
        std::io::Error::new(
            error.kind(),
            format!("failed to inspect opened path {}: {error}", path.display()),
        )
    })?;
    if file_type(&metadata) == libc::S_IFLNK {
        return Err(std::io::Error::other(format!(
            "Landlock rule path resolved to a symlink: {}",
            path.display()
        )));
    }
    Ok(OpenedRulePath {
        fd,
        is_dir: file_type(&metadata) == libc::S_IFDIR,
    })
}

fn open_filesystem_root() -> std::io::Result<OwnedFd> {
    let fd = unsafe {
        libc::open(
            c"/".as_ptr(),
            libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        let error = std::io::Error::last_os_error();
        Err(std::io::Error::new(
            error.kind(),
            format!("failed to open filesystem root for Landlock: {}", error),
        ))
    } else {
        Ok(unsafe { OwnedFd::from_raw_fd(fd) })
    }
}

/// Pin a directory without following symlinks in any part of its absolute path.
pub fn open_directory_no_symlinks(path: &Path) -> std::io::Result<OwnedFd> {
    let components = normalized_relative_components(path).map_err(std::io::Error::other)?;
    let root = open_filesystem_root()?;
    if components.is_empty() {
        return Ok(root);
    }

    let relative = components
        .iter()
        .fold(PathBuf::new(), |path, component| path.join(component));
    let relative = CString::new(relative.as_os_str().as_bytes())
        .map_err(|_| std::io::Error::other(format!("path contains NUL: {}", path.display())))?;
    let how = OpenHow {
        flags: (libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC) as u64,
        mode: 0,
        resolve: RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS,
    };
    let opened = unsafe {
        libc::syscall(
            libc::SYS_openat2,
            root.as_raw_fd(),
            relative.as_ptr(),
            &how,
            std::mem::size_of::<OpenHow>(),
        ) as libc::c_int
    };
    if opened >= 0 {
        return Ok(unsafe { OwnedFd::from_raw_fd(opened) });
    }
    let error = std::io::Error::last_os_error();
    if error.raw_os_error() != Some(libc::ENOSYS) {
        return Err(std::io::Error::new(
            error.kind(),
            format!("openat2 secure walk failed for {}: {error}", path.display()),
        ));
    }

    let mut current = root;
    for component in components {
        current = open_relative_no_symlinks(current.as_fd(), component, true).map_err(|error| {
            std::io::Error::new(
                error.kind(),
                format!(
                    "component-wise secure walk failed for {}: {error}",
                    path.display()
                ),
            )
        })?;
    }
    Ok(current)
}

/// Open one child of a pinned directory without following a symlink.
pub fn open_relative_no_symlinks(
    parent: BorrowedFd<'_>,
    name: &OsStr,
    directory: bool,
) -> Result<OwnedFd, std::io::Error> {
    let bytes = name.as_bytes();
    if matches!(bytes, b"" | b"." | b"..") || bytes.contains(&b'/') {
        return Err(std::io::Error::from_raw_os_error(libc::EINVAL));
    }
    let parent_fd = parent.as_raw_fd();
    let name = CString::new(name.as_bytes())
        .map_err(|_| std::io::Error::from_raw_os_error(libc::EINVAL))?;
    let flags = libc::O_PATH | libc::O_CLOEXEC | if directory { libc::O_DIRECTORY } else { 0 };
    let how = OpenHow {
        flags: flags as u64,
        mode: 0,
        resolve: RESOLVE_BENEATH | RESOLVE_NO_SYMLINKS,
    };
    let opened = unsafe {
        libc::syscall(
            libc::SYS_openat2,
            parent_fd,
            name.as_ptr(),
            &how,
            std::mem::size_of::<OpenHow>(),
        ) as libc::c_int
    };
    if opened >= 0 {
        return Ok(unsafe { OwnedFd::from_raw_fd(opened) });
    }
    let error = std::io::Error::last_os_error();
    if error.raw_os_error() != Some(libc::ENOSYS) {
        return Err(error);
    }

    let flags = libc::O_PATH
        | libc::O_CLOEXEC
        | libc::O_NOFOLLOW
        | if directory { libc::O_DIRECTORY } else { 0 };
    let opened = unsafe { libc::openat(parent_fd, name.as_ptr(), flags) };
    if opened < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let opened = unsafe { OwnedFd::from_raw_fd(opened) };
    let metadata = fstat_fd(&opened)?;
    if file_type(&metadata) == libc::S_IFLNK {
        return Err(std::io::Error::from_raw_os_error(libc::ELOOP));
    }
    Ok(opened)
}

pub fn fstat_fd(fd: &OwnedFd) -> Result<libc::stat, std::io::Error> {
    let mut metadata = std::mem::MaybeUninit::<libc::stat>::uninit();
    if unsafe { libc::fstat(fd.as_raw_fd(), metadata.as_mut_ptr()) } < 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(unsafe { metadata.assume_init() })
}

fn file_type(metadata: &libc::stat) -> libc::mode_t {
    metadata.st_mode & libc::S_IFMT
}

fn normalized_relative_components(path: &Path) -> Result<Vec<&OsStr>, String> {
    let mut components = Vec::new();
    for component in path.components() {
        match component {
            Component::RootDir => {}
            Component::Normal(component) => components.push(component),
            _ => {
                return Err(format!(
                    "path is not normalized for secure open: {}",
                    path.display()
                ));
            }
        }
    }
    Ok(components)
}

#[repr(C)]
struct OpenHow {
    flags: u64,
    mode: u64,
    resolve: u64,
}

const RESOLVE_NO_SYMLINKS: u64 = 0x04;
const RESOLVE_BENEATH: u64 = 0x08;

pub fn abi_label(abi: ABI) -> String {
    if abi == ABI::Unsupported {
        "unsupported".to_string()
    } else {
        format!("V{abi}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn secure_child_open_accepts_only_one_name() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().canonicalize().unwrap();
        std::fs::write(path.join("entry"), "contents").unwrap();
        let fd = open_directory_no_symlinks(&path).unwrap();
        assert!(open_relative_no_symlinks(fd.as_fd(), OsStr::new("entry"), false).is_ok());
        for name in ["", ".", "..", "./entry", "entry/nested"] {
            let error = open_relative_no_symlinks(fd.as_fd(), OsStr::new(name), false).unwrap_err();
            assert_eq!(error.raw_os_error(), Some(libc::EINVAL));
        }
    }

    #[test]
    fn split_root_reads_deny_the_target_of_a_symlinked_parent() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let parent = root.join("actual");
        let alias = root.join("alias");
        std::fs::create_dir(&parent).unwrap();
        std::os::unix::fs::symlink(&parent, &alias).unwrap();
        let deny = parent.join("key");
        let allowed = parent.join("unrelated");
        std::fs::write(&deny, "secret").unwrap();
        std::fs::write(&allowed, "public").unwrap();
        let mut profile = SandboxProfile::build(
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            root,
        )
        .unwrap();
        profile.reads = ReadPolicy::DenyList;
        profile.read_deny = vec![alias.join("key")];
        let profile = profile.canonicalize_for_launch().unwrap();
        assert!(profile.read_deny.contains(&deny));
        let (reads, _) =
            split_root_read_grants(&profile.read_deny, &mut SecureReadDirectoryLister).unwrap();
        assert!(reads.contains(&allowed));
        assert!(reads
            .iter()
            .all(|grant| !paths_overlap(grant, &deny) && !grant.starts_with(&alias)));
    }

    #[test]
    fn vanished_listed_read_rule_is_omitted_after_validation() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let sibling = root.join("listed");
        let readable = sibling.join("readable");
        std::fs::create_dir(&sibling).unwrap();
        std::fs::write(&readable, "listed file").unwrap();
        let mut profile = SandboxProfile::build(
            Vec::new(),
            Vec::new(),
            Vec::new(),
            vec![readable.clone()],
            Vec::new(),
            Vec::new(),
            Vec::new(),
            root,
        )
        .unwrap();
        profile.read_allow_listed = vec![readable.clone()];
        let profile = profile.canonicalize_for_launch().unwrap();
        assert!(open_read_rule_path(&profile.read_allow[0], true)
            .unwrap()
            .is_some());
        std::fs::remove_file(&readable).unwrap();
        assert!(open_read_rule_path(&profile.read_allow[0], true)
            .unwrap()
            .is_none());
        std::fs::remove_dir(&sibling).unwrap();
        assert!(open_read_rule_path(&profile.read_allow[0], true)
            .unwrap()
            .is_none());
        assert!(open_read_rule_path(&profile.read_allow[0], false).is_err());
        assert!(
            open_rule_path(&profile.read_allow[0]).is_err(),
            "writes remain required"
        );
    }

    #[test]
    fn listed_read_rule_non_missing_open_errors_still_refuse() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let link = root.join("link");
        std::os::unix::fs::symlink(&root, &link).unwrap();
        assert!(open_read_rule_path(&link, true).is_err());
        assert!(open_read_rule_path(&link.join("file"), true).is_err());
        assert!(open_read_rule_path(Path::new("relative"), true).is_err());
    }

    /// Runs on a thread of its own that sees an older kernel, confined to
    /// writing inside the given folder. Everything may be read.
    fn on_kernel(abi: u32, writable: &Path, check: impl FnOnce() + Send + 'static) {
        let writable = writable.to_owned();
        std::thread::spawn(move || {
            KERNEL_ABI.set(abi);
            let applied = apply_paths::<KernelRules>(
                [(Path::new("/"), false)],
                [writable.as_path()],
                SpecialReadGrants::default(),
                RuleOptions {
                    yama_same_uid_exposed: false,
                    scope_signals: false,
                    allow_refer: true,
                    unenforced_reads: Vec::new(),
                    writes_everywhere: false,
                },
                Vec::new(),
            )
            .unwrap();
            assert_eq!(applied.effective_abi as u32, abi);
            check();
        })
        .join()
        .unwrap();
    }

    /// Calls that reach the kernel without the C library's `open`, each of which
    /// could truncate `name` or open it without naming it.
    fn assert_no_way_around_the_filter(name: &CString) {
        let refused = |call: &str, answer: libc::c_long, errno: i32| {
            let error = std::io::Error::last_os_error().raw_os_error();
            assert_eq!((answer, error), (-1, Some(errno)), "{call}");
        };
        let read_and_truncate = libc::O_RDONLY | libc::O_TRUNC;
        // SAFETY: every pointer names memory that outlives its call.
        unsafe {
            let how: [u64; 3] = [read_and_truncate as u64, 0, 0];
            let answer = libc::syscall(
                libc::SYS_openat2,
                libc::AT_FDCWD,
                name.as_ptr(),
                how.as_ptr(),
                std::mem::size_of_val(&how),
            );
            refused("openat2", answer, libc::ENOSYS);
            let mut setup = [0u8; 256];
            let answer = libc::syscall(libc::SYS_io_uring_setup, 1, setup.as_mut_ptr());
            refused("io_uring_setup", answer, libc::ENOSYS);
            let handle = [0u8; 256];
            let answer = libc::syscall(
                libc::SYS_open_by_handle_at,
                libc::AT_FDCWD,
                handle.as_ptr(),
                read_and_truncate,
            );
            refused("open_by_handle_at", answer, libc::EPERM);
            #[cfg(target_arch = "x86_64")]
            {
                let answer = libc::syscall(libc::SYS_open, name.as_ptr(), read_and_truncate);
                refused("open", answer, libc::EACCES);
            }
        }
    }

    #[test]
    fn an_older_kernel_keeps_every_file_outside_the_writable_folder() {
        use std::io::{Seek, Write};
        use std::os::unix::fs::OpenOptionsExt;
        if native_abi().is_none_or(|abi| abi < 3) {
            return;
        }
        for abi in 1..=3 {
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path().canonicalize().unwrap();
            let (inside, outside) = (root.join("inside"), root.join("outside"));
            for dir in [&inside, &outside] {
                fs::create_dir_all(dir.join("sub")).unwrap();
                fs::write(dir.join("kept"), "text").unwrap();
            }
            let kept = outside.join("kept");
            let paths = (inside.clone(), outside.clone());
            on_kernel(abi, &inside, move || {
                let (inside, outside) = paths;
                let kept = outside.join("kept");
                let name = CString::new(kept.as_os_str().as_bytes()).unwrap();
                // SAFETY: the name is a C string.
                assert_eq!(unsafe { libc::truncate(name.as_ptr(), 0) }, -1, "ABI {abi}");
                for flags in [
                    libc::O_RDONLY | libc::O_TRUNC,
                    libc::O_ACCMODE | libc::O_TRUNC,
                    libc::O_WRONLY | libc::O_TRUNC,
                ] {
                    // SAFETY: as above; on success the test fails.
                    let raw = unsafe { libc::open(name.as_ptr(), flags) };
                    assert_eq!(raw, -1, "ABI {abi}, flags {flags:#o}");
                }
                if abi < 3 {
                    assert_no_way_around_the_filter(&name);
                }
                assert_eq!(fs::read_to_string(&kept).unwrap(), "text");
                fs::write(outside.join("new"), "x").unwrap_err();
                fs::remove_file(&kept).unwrap_err();
                fs::rename(&kept, inside.join("taken")).unwrap_err();
                fs::hard_link(&kept, inside.join("linked")).unwrap_err();

                // The usual ways to write go on working inside.
                let own = inside.join("kept");
                fs::write(&own, "shorter").unwrap();
                let mut file = fs::OpenOptions::new()
                    .write(true)
                    .custom_flags(libc::O_CLOEXEC)
                    .open(&own)
                    .unwrap();
                file.set_len(2).unwrap();
                file.rewind().unwrap();
                file.write_all(b"ok").unwrap();
                assert_eq!(fs::read_to_string(&own).unwrap(), "ok");
                fs::rename(&own, inside.join("renamed")).unwrap();
                // V1 refuses a move between two folders. Programs copy then.
                let moved = fs::rename(inside.join("renamed"), inside.join("sub/moved"));
                assert_eq!(moved.is_ok(), abi >= 2, "ABI {abi}: {moved:?}");
                let ran = std::process::Command::new("/bin/sh")
                    .args(["-c", "echo from-child > \"$1\" && cat \"$1\"", "sh"])
                    .arg(inside.join("child"))
                    .output()
                    .unwrap();
                assert_eq!(ran.stdout, b"from-child\n", "ABI {abi}: {ran:?}");
            });
            assert_eq!(fs::read_to_string(kept).unwrap(), "text", "ABI {abi}");
        }
    }

    /// A deny-list profile leaves writing open, so a move between two folders of
    /// the project must work with every layer that a launch can add.
    #[test]
    fn a_file_moves_between_folders_with_every_scope_applied() {
        if native_abi().is_none_or(|abi| abi < 2) {
            return;
        }
        for (signals, sockets) in [(false, false), (true, false), (false, true), (true, true)] {
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path().canonicalize().unwrap();
            let (project, keys) = (root.join("work/project"), root.join("home/keys"));
            fs::create_dir_all(project.join("folder")).unwrap();
            fs::create_dir_all(&keys).unwrap();
            fs::write(keys.join("key"), "secret").unwrap();
            fs::write(project.join("old"), "old").unwrap();
            let mut profile = SandboxProfile::build(
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
                root.join("home"),
            )
            .unwrap();
            profile.reads = ReadPolicy::DenyList;
            profile.read_deny = vec![keys.clone()];
            profile.scope_signals = signals;
            std::thread::spawn(move || {
                apply(&profile, &[]).unwrap();
                if sockets {
                    scope_abstract_sockets().unwrap();
                }
                let case = format!("signals {signals}, sockets {sockets}");
                fs::read_to_string(keys.join("key")).unwrap_err();
                fs::write(project.join("new"), "new").unwrap();
                for name in ["old", "new"] {
                    fs::rename(project.join(name), project.join("folder").join(name))
                        .unwrap_or_else(|error| panic!("{case}, {name}: {error}"));
                    assert_eq!(
                        fs::read_to_string(project.join("folder").join(name)).unwrap(),
                        name
                    );
                }
            })
            .join()
            .unwrap();
        }
    }

    #[test]
    fn a_kernel_without_landlock_cannot_meet_the_floor() {
        validate_required_abi(ABI::Unsupported).unwrap_err();
        validate_required_abi(ABI::V1).unwrap();
    }

    #[test]
    fn file_rules_drop_directory_only_access() {
        let read = AccessFs::from_read(TARGET_ABI);
        let file = access_for_opened_path(read, false);
        assert!(file.contains(AccessFs::ReadFile));
        assert!(!file.contains(AccessFs::ReadDir));
    }

    #[test]
    fn abstract_socket_scope_denies_outside_listeners_where_supported() {
        use std::os::linux::net::SocketAddrExt;
        use std::os::unix::net::{SocketAddr, UnixListener, UnixStream};
        let name = format!("ck-sandbox-scope-{}", std::process::id());
        let address = SocketAddr::from_abstract_name(name).unwrap();
        let _listener = UnixListener::bind_addr(&address).unwrap();
        // Landlock restricts only the thread that applies it.
        let (scoped, connected) = std::thread::spawn(move || {
            let scoped = scope_abstract_sockets().unwrap();
            (scoped, UnixStream::connect_addr(&address))
        })
        .join()
        .unwrap();
        let supported = native_abi().is_some_and(|abi| abi >= SIGNAL_ABI as u32);
        assert_eq!(scoped, supported);
        if supported {
            assert_eq!(
                connected.unwrap_err().kind(),
                std::io::ErrorKind::PermissionDenied
            );
        } else {
            use std::io::Write as _;
            writeln!(
                std::io::stderr(),
                "This kernel lacks the Landlock abstract socket scope; checked only that it is reported as missing."
            )
            .unwrap();
            connected.unwrap();
        }
    }

    #[test]
    fn yama_missing_unparseable_and_zero_values_warn_conservatively() {
        assert!(yama_value_same_uid_exposed(None));
        assert!(yama_value_same_uid_exposed(Some("invalid".to_string())));
        assert!(yama_value_same_uid_exposed(Some("0\n".to_string())));
        assert!(!yama_value_same_uid_exposed(Some("1\n".to_string())));
    }
}

#[cfg(test)]
mod named_read_tests {
    use super::*;
    use std::{
        fs,
        time::{Duration, UNIX_EPOCH},
    };

    #[test]
    fn named_read_inventory_keeps_only_recent_exact_files() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let names = ReadableNames {
            dir: root.clone(),
            prefix: "bash-".into(),
            hex_digits: 16,
            directory_names: vec!["io/stdout".into()],
            flat_names: vec!["stdout".into()],
            max_entries: 500,
        };
        let id = |index: usize| format!("bash-{index:016x}");
        let time = |index: usize| UNIX_EPOCH + Duration::from_secs(1_000 + (index / 2) as u64);
        let total = names.max_entries + 101;
        for index in 0..total {
            let set_time = |path, when| fs::File::open(path).unwrap().set_modified(when).unwrap();
            if index % 3 != 1 {
                let dir = root.join(id(index));
                fs::create_dir_all(dir.join("io")).unwrap();
                fs::write(dir.join("io/stdout"), "output").unwrap();
                fs::write(dir.join("io/environment"), "private").unwrap();
                set_time(
                    dir,
                    if index % 3 == 0 {
                        time(index)
                    } else {
                        UNIX_EPOCH
                    },
                );
            }
            if index % 3 != 0 {
                let stdout = root.join(format!("{}.stdout", id(index)));
                fs::write(&stdout, "output").unwrap();
                set_time(stdout, time(index));
            }
        }
        // Ids 101 and 100 share the boundary timestamp; the lower id wins.
        let mut indices = (102..total).chain([100]).collect::<Vec<_>>();
        indices.sort_by(|a, b| time(*b).cmp(&time(*a)).then_with(|| a.cmp(b)));
        let mut expected = indices
            .into_iter()
            .map(|index| {
                if index % 3 == 0 {
                    root.join(id(index)).join("io/stdout")
                } else {
                    root.join(format!("{}.stdout", id(index)))
                }
            })
            .collect::<Vec<_>>();
        reset_session_read_buffer_peak();
        assert_eq!(named_read_paths(&names).unwrap(), expected);
        assert!(session_read_buffer_peak() <= names.max_entries);

        let prior = expected.remove(0);
        fs::remove_file(&prior).unwrap();
        std::os::unix::fs::symlink(root.join("private"), &prior).unwrap();
        assert!(!named_read_paths(&names).unwrap().contains(&prior));
    }
}
