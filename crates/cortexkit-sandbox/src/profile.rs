use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::fmt;
use std::path::{Component, Path, PathBuf};

mod local_sockets;
pub use local_sockets::AnnouncedSockets;
#[cfg(target_os = "linux")]
pub(crate) use local_sockets::SocketPlaces;
pub mod read_split;
mod rules;
#[cfg(target_os = "linux")]
pub(crate) mod session;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub(crate) use rules::{
    require_nested_profile_objects, Named, ProfileV2, PROFILE_ENVELOPE_VERSION,
};
pub use rules::{DeleteRule, NestedSocketScope, SandboxOptionalRules};

pub const SANDBOX_PROFILE_VERSION: u32 = 1;

/// Selects the path policy, with enforcement defined by the native backend.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadPolicy {
    /// Landlock allows reads only under `read_allow` and the listed and exact
    /// exceptions. Seatbelt limits writes to the write allowlist and uses
    /// `read_allow` only when `enforce_macos_read_allow_list` is enabled.
    #[default]
    AllowList,
    /// Reads are open outside the configured denies.
    DenyList,
}

impl fmt::Display for ReadPolicy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::AllowList => "allow_list",
            Self::DenyList => "deny_list",
        })
    }
}

/// Whether the target keeps the caller's network access.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
#[serde(rename_all = "snake_case")]
pub enum NetworkPolicy {
    #[default]
    Inherit,
    /// Deny network operations on macOS, or require a private network namespace on Linux.
    Off,
}

impl NetworkPolicy {
    fn is_inherited(&self) -> bool {
        *self == Self::Inherit
    }
}

/// Whether mount-backed enforcement may be degraded to direct Landlock.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LandlockFallback {
    #[default]
    Refuse,
    Degrade,
}

/// Named-file exceptions below a directory. The caller supplies both layouts.
/// An entry identifier is a prefix followed by an exact number of lowercase
/// hexadecimal digits. Seatbelt matches the names, including future entries;
/// Landlock and bubblewrap snapshot at most `max_entries` identifiers at launch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadableNames {
    pub dir: PathBuf,
    pub prefix: String,
    pub hex_digits: usize,
    /// File names readable in an identifier's subdirectory.
    pub directory_names: Vec<String>,
    /// File suffixes readable as `<identifier>.<suffix>`.
    pub flat_names: Vec<String>,
    pub max_entries: usize,
}

impl ReadableNames {
    fn canonicalize(mut self) -> Result<Self, SandboxProfileError> {
        let canonical = canonicalize_required_dir(self.dir.clone(), "readable_names_in.dir")?;
        if canonical != self.dir {
            return Err(SandboxProfileError::new(
                "readable_names_in.dir changed canonical identity",
            ));
        }
        let component = |name: &str| {
            !matches!(name, "" | "." | "..")
                && !name.contains(['/', '\\'])
                && !name.chars().any(char::is_control)
        };
        if !(1..=255).contains(&self.hex_digits)
            || self.max_entries == 0
            || (!self.prefix.is_empty() && (!component(&self.prefix) || self.prefix.contains('.')))
            || !self
                .directory_names
                .iter()
                .all(|name| name.split('/').all(&component))
            || !self.flat_names.iter().all(|name| component(name))
        {
            return Err(SandboxProfileError::new("invalid readable name pattern"));
        }
        self.dir = canonical;
        Ok(self)
    }
}

/// Seatbelt denies outbound connections to sockets matching the literal suffix
/// directly in `directory`, except for the exact `allowed` paths.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SocketScope {
    pub directory: PathBuf,
    pub denied_suffix: String,
    pub allowed: Vec<PathBuf>,
}

impl SocketScope {
    fn validate(self) -> Result<Self, SandboxProfileError> {
        validate_absolute(&self.directory, "socket_scope.directory")?;
        validate_normalized(&self.directory, "socket_scope.directory")?;
        if self.denied_suffix.is_empty()
            || self.denied_suffix.contains(['/', '\\'])
            || self.denied_suffix.chars().any(char::is_control)
        {
            return Err(SandboxProfileError::new("invalid socket scope suffix"));
        }
        for path in &self.allowed {
            validate_normalized(path, "socket_scope.allowed")?;
            if path.parent() != Some(self.directory.as_path()) {
                return Err(SandboxProfileError::new(
                    "socket exception is outside its scope",
                ));
            }
        }
        Ok(self)
    }
}

/// Private stores with narrowly scoped exceptions. These exceptions apply only
/// to these trees, never to independent path denies.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SandboxDataPolicy {
    pub deny: Vec<PathBuf>,
    pub read_allow: Vec<PathBuf>,
    /// Exact read-only file exceptions for macOS, even if a file is absent or
    /// replaced by a directory before launch. Never grants descendant access.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub read_files: Vec<PathBuf>,
    pub write_allow: Vec<PathBuf>,
    /// Exact symlink paths on the way to a readable configured directory.
    /// These aliases permit metadata only; directory contents are allowed only
    /// through the resolved `read_allow` targets, and writes stay denied.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub read_metadata_allow: Vec<PathBuf>,
    /// Exceptions for specific names beneath one protected directory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub readable_names_in: Option<ReadableNames>,
}

impl SandboxDataPolicy {
    fn canonicalize(
        self,
        exact_files: &[PathBuf],
        preserve_aliases: bool,
    ) -> Result<Self, SandboxProfileError> {
        for path in &self.read_metadata_allow {
            validate_absolute(path, "data_policy.read_metadata_allow")?;
            validate_normalized(path, "data_policy.read_metadata_allow")?;
        }
        Ok(Self {
            deny: canonicalize_denies(
                self.deny,
                "data_policy.deny",
                &mut HashMap::new(),
                preserve_aliases,
            )?,
            read_allow: canonicalize_data_allows(
                self.read_allow,
                exact_files,
                "data_policy.read_allow",
            )?,
            read_files: {
                let mut files = Vec::new();
                for path in self.read_files {
                    validate_absolute(&path, "data_policy.read_files")?;
                    validate_normalized(&path, "data_policy.read_files")?;
                    files.push(canonicalize_missing_path(path, "data_policy.read_files")?);
                }
                files.sort_unstable();
                files.dedup();
                files
            },
            write_allow: canonicalize_data_allows(
                self.write_allow,
                exact_files,
                "data_policy.write_allow",
            )?,
            read_metadata_allow: self.read_metadata_allow,
            readable_names_in: self
                .readable_names_in
                .map(ReadableNames::canonicalize)
                .transpose()?,
        })
    }

    /// Landlock grants are additive: no emitted rule may encompass private data
    /// or sit inside it unless the entire rule is inside an explicit exception.
    pub fn validate_grants<'a>(
        &self,
        grants: impl IntoIterator<Item = &'a Path>,
        exceptions: &[PathBuf],
        exact_files: &[PathBuf],
    ) -> Result<(), SandboxProfileError> {
        for grant in grants {
            for deny in &self.deny {
                if (grant.starts_with(deny) || deny.starts_with(grant))
                    && !exceptions.iter().any(|allow| {
                        allow.starts_with(deny)
                            && allow != deny
                            && if exact_files.contains(allow) {
                                grant == allow
                            } else {
                                grant.starts_with(allow)
                            }
                    })
                {
                    return Err(SandboxProfileError::new(format!(
                        "Landlock grant {} overlaps private store {} outside an exact carve-out",
                        grant.display(),
                        deny.display()
                    )));
                }
            }
        }
        Ok(())
    }
}

/// Versioned policy transferred to the launcher by descriptor or private file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SandboxProfile {
    /// Deny privileged task-port lookups on Seatbelt.
    #[serde(default, skip_serializing_if = "is_false")]
    pub deny_process_inspection: bool,
    pub v: u32,
    #[serde(default)]
    pub reads: ReadPolicy,
    /// Enforce `read_allow` on Seatbelt. Requires `reads: allow_list`.
    /// Linux already enforces it; Windows rejects this option.
    #[serde(default, skip_serializing_if = "is_false")]
    pub enforce_macos_read_allow_list: bool,
    /// Inherit networking unless isolation is explicitly requested.
    #[serde(default, skip_serializing_if = "NetworkPolicy::is_inherited")]
    pub network: NetworkPolicy,
    /// Limit signals to the sandbox domain on Seatbelt and supported Landlock ABIs.
    #[serde(default)]
    pub scope_signals: bool,
    /// Match case aliases of nested write denies on Seatbelt.
    #[serde(default, skip_serializing_if = "is_false")]
    pub case_insensitive_nested_write_denies: bool,
    /// Deny lookups of macOS authorization services in addition to keychain items.
    #[serde(default, skip_serializing_if = "is_false")]
    pub deny_authorization_services: bool,
    /// Seatbelt also denies writes to every `read_deny` path when set.
    #[serde(default, skip_serializing_if = "is_false")]
    pub deny_writes_to_read_denied: bool,
    /// Request termination on parent death when using bubblewrap.
    #[serde(default, skip_serializing_if = "is_false")]
    pub die_with_parent: bool,
    #[serde(default)]
    pub landlock_fallback: LandlockFallback,
    /// Permit recursive directory listings for these writable Landlock roots.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub list_directories: Vec<PathBuf>,
    /// macOS keychain directories denied after all file grants.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keychain_deny: Vec<PathBuf>,
    /// Deny reads and writes to credential filenames starting with these paths
    /// (for example ~/.cargo/credentials.toml), including future suffixes.
    #[serde(default)]
    pub deny_prefixes: Vec<PathBuf>,
    #[serde(default)]
    pub data_policy: SandboxDataPolicy,
    pub writable_roots: Vec<PathBuf>,
    /// Single files that may be written or created, without making their
    /// directory writable (a cache's lock files beside configuration that must
    /// stay read-only). Their parent directory must exist. Backends that can
    /// only grant existing files skip one that does not exist yet.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub writable_files: Vec<PathBuf>,
    /// Mandatory write-deny paths for backends that support nested exclusions.
    #[serde(default)]
    pub write_deny: Vec<PathBuf>,
    pub write_deny_nested: Vec<PathBuf>,
    /// Existing paths that an enforcing backend may grant read access beneath.
    #[serde(default)]
    pub read_allow: Vec<PathBuf>,
    /// Subset of `read_allow` discovered by directory enumeration. Missing entries
    /// may be dropped, but must never be replaced with a broader ancestor grant.
    #[serde(default)]
    pub read_allow_listed: Vec<PathBuf>,
    pub read_deny: Vec<PathBuf>,
    /// Exact Unix socket destinations denied by the backend, not their parent trees.
    pub socket_deny: Vec<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub socket_scope: Option<SocketScope>,
    /// With `reads: allow_list`, Seatbelt denies these loopback TCP destinations.
    /// It leaves other loopback binds and connections available.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub loopback_tcp_connect_deny: Vec<u16>,
    pub cache_roots: Vec<PathBuf>,
    pub temp_dir: PathBuf,
    /// Each path must be unreadable after any backend applies.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub must_be_denied_after_apply: Vec<PathBuf>,
    /// Checked after bubblewrap applies; the opt-in fallback reports and skips them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub denied_when_mounts_apply: Vec<PathBuf>,
    /// Selects bubblewrap when present on Linux.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linux_mounts: Option<LinuxMountPolicy>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LinuxMountPolicy {
    pub credential_masks: Vec<PathBuf>,
    pub read_masks: Vec<PathBuf>,
    pub read_only: Vec<PathBuf>,
    /// Broad write denies that would also remove an allowed checkout write.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deferred_read_only: Vec<PathBuf>,
    /// Symlink to the running launcher. Keep the alias spelling so bubblewrap
    /// can restore just that file if it masks the surrounding directory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub executable_alias: Option<PathBuf>,
    /// Existing host socket entries to restore under a private mount.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_sockets: Vec<PathBuf>,
    /// Prefixes to rescan for credential files immediately before mounting.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub credential_mask_prefixes: Vec<PathBuf>,
    /// Directories bubblewrap masks with a mode-0000 read-only tmpfs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub no_search_dirs: Vec<PathBuf>,
    /// Reject replaceable symlinks in masked and deferred read-only controls.
    #[serde(default)]
    pub check_mask_and_deferred_links: bool,
    /// Check read-only control aliases under cache and temporary write roots
    /// as well as `writable_roots`.
    #[serde(default)]
    pub check_controls_in_all_write_roots: bool,
    /// Mandatory write denies to install on direct Landlock allow-list fallback.
    pub fallback_write_deny: Vec<PathBuf>,
}

impl LinuxMountPolicy {
    fn canonicalize_credentials(
        mut self,
        resolved: &mut HashMap<PathBuf, PathBuf>,
    ) -> Result<Self, SandboxProfileError> {
        for prefix in &self.credential_mask_prefixes {
            validate_absolute(prefix, "linux_mounts.credential_mask_prefixes")?;
            validate_normalized(prefix, "linux_mounts.credential_mask_prefixes")?;
            if prefix.file_name().is_none() {
                return Err(SandboxProfileError::new(
                    "credential mask prefix needs a file name",
                ));
            }
        }
        self.credential_masks = canonicalize_denies(
            self.credential_masks,
            "linux_mounts.credential_masks",
            resolved,
            true,
        )?;
        self.fallback_write_deny = canonicalize_denies(
            self.fallback_write_deny,
            "linux_mounts.fallback_write_deny",
            resolved,
            true,
        )?;
        Ok(self)
    }
}

fn is_false(value: &bool) -> bool {
    !value
}

impl SandboxProfile {
    /// Build a profile whose existing paths are canonical before serialization.
    ///
    /// Writable roots, read grants, cache roots, and the task temp directory must already
    /// exist. Missing deny targets are normalized through their nearest
    /// existing ancestor so resources created after launch remain enforceable.
    #[allow(clippy::too_many_arguments)]
    pub fn build(
        writable_roots: Vec<PathBuf>,
        write_deny: Vec<PathBuf>,
        write_deny_nested: Vec<PathBuf>,
        read_allow: Vec<PathBuf>,
        read_deny: Vec<PathBuf>,
        socket_deny: Vec<PathBuf>,
        cache_roots: Vec<PathBuf>,
        temp_dir: PathBuf,
    ) -> Result<Self, SandboxProfileError> {
        // Credential paths can appear in both write and read denies. Resolve
        // each path once in this profile's snapshot, never across launches:
        // symlinks and formerly missing paths may change between spawns.
        let mut deny_paths = HashMap::new();
        Ok(Self {
            deny_process_inspection: false,
            v: SANDBOX_PROFILE_VERSION,
            reads: ReadPolicy::AllowList,
            enforce_macos_read_allow_list: false,
            network: NetworkPolicy::Inherit,
            scope_signals: false,
            case_insensitive_nested_write_denies: false,
            deny_authorization_services: false,
            deny_writes_to_read_denied: false,
            die_with_parent: false,
            landlock_fallback: LandlockFallback::Refuse,
            list_directories: Vec::new(),
            keychain_deny: Vec::new(),
            deny_prefixes: Vec::new(),
            data_policy: SandboxDataPolicy::default(),
            writable_roots: canonicalize_required_dirs(writable_roots, "writable_roots")?,
            writable_files: Vec::new(),
            write_deny: canonicalize_denies(write_deny, "write_deny", &mut deny_paths, true)?,
            // Keep a protected symlink's own path as well as its target, so the
            // link cannot be deleted and replaced with a different file.
            write_deny_nested: canonicalize_denies(
                write_deny_nested,
                "write_deny_nested",
                &mut deny_paths,
                true,
            )?,
            read_allow: canonicalize_required_paths(read_allow, "read_allow")?,
            read_allow_listed: Vec::new(),
            read_deny: canonicalize_denies(read_deny, "read_deny", &mut deny_paths, true)?,
            socket_deny: canonicalize_denies(
                socket_deny,
                "socket_deny",
                &mut deny_paths,
                cfg!(target_os = "macos"),
            )?,
            loopback_tcp_connect_deny: Vec::new(),
            socket_scope: None,
            cache_roots: canonicalize_required_dirs(cache_roots, "cache_roots")?,
            temp_dir: canonicalize_required_dir(temp_dir, "temp_dir")?,
            must_be_denied_after_apply: Vec::new(),
            denied_when_mounts_apply: Vec::new(),
            linux_mounts: None,
        })
    }

    /// Revalidate an inherited profile and canonicalize it in the launcher.
    ///
    /// Missing deny targets remain enforceable by resolving their nearest
    /// existing ancestor. Directory grants and ordinary explicit read grants must
    /// exist; exact files need only their parent. Missing inventory and exact-file
    /// read grants are omitted on backends that require existing files.
    pub fn canonicalize_for_launch(self) -> Result<Self, SandboxProfileError> {
        if self.v != SANDBOX_PROFILE_VERSION {
            return Err(SandboxProfileError::new(format!(
                "unsupported sandbox profile version {}; expected {SANDBOX_PROFILE_VERSION}",
                self.v
            )));
        }
        if self.enforce_macos_read_allow_list {
            if self.reads != ReadPolicy::AllowList {
                return Err(SandboxProfileError::new(
                    "enforce_macos_read_allow_list requires reads: allow_list",
                ));
            }
            if cfg!(windows) {
                return Err(SandboxProfileError::new(
                    "enforce_macos_read_allow_list is unsupported on Windows",
                ));
            }
        }

        let mut deny_paths = HashMap::new();
        let linux_mounts = self
            .linux_mounts
            .map(|mounts| mounts.canonicalize_credentials(&mut deny_paths))
            .transpose()?;
        let preserve_aliases = self.reads == ReadPolicy::DenyList;
        let writable_files = canonicalize_files(self.writable_files, "writable_files")?;
        let (read_allow, read_allow_listed) =
            canonicalize_read_grants(self.read_allow, self.read_allow_listed, &writable_files)?;
        Ok(Self {
            deny_process_inspection: self.deny_process_inspection,
            linux_mounts,
            v: self.v,
            reads: self.reads,
            enforce_macos_read_allow_list: self.enforce_macos_read_allow_list,
            network: self.network,
            scope_signals: self.scope_signals,
            case_insensitive_nested_write_denies: self.case_insensitive_nested_write_denies,
            deny_authorization_services: self.deny_authorization_services,
            deny_writes_to_read_denied: self.deny_writes_to_read_denied,
            die_with_parent: self.die_with_parent,
            landlock_fallback: self.landlock_fallback,
            list_directories: canonicalize_required_dirs(
                self.list_directories,
                "list_directories",
            )?,
            keychain_deny: canonicalize_denies(
                self.keychain_deny,
                "keychain_deny",
                &mut deny_paths,
                true,
            )?,
            deny_prefixes: canonicalize_denies(
                self.deny_prefixes,
                "deny_prefixes",
                &mut deny_paths,
                true,
            )?,
            data_policy: self
                .data_policy
                .canonicalize(&writable_files, preserve_aliases)?,
            writable_roots: canonicalize_required_dirs(self.writable_roots, "writable_roots")?,
            writable_files,
            write_deny: canonicalize_denies(self.write_deny, "write_deny", &mut deny_paths, true)?,
            write_deny_nested: canonicalize_denies(
                self.write_deny_nested,
                "write_deny_nested",
                &mut deny_paths,
                true,
            )?,
            read_allow,
            read_allow_listed,
            read_deny: canonicalize_denies(self.read_deny, "read_deny", &mut deny_paths, true)?,
            socket_deny: canonicalize_denies(
                self.socket_deny,
                "socket_deny",
                &mut deny_paths,
                cfg!(target_os = "macos"),
            )?,
            socket_scope: self.socket_scope.map(SocketScope::validate).transpose()?,
            cache_roots: canonicalize_required_dirs(self.cache_roots, "cache_roots")?,
            loopback_tcp_connect_deny: self.loopback_tcp_connect_deny,
            temp_dir: canonicalize_required_dir(self.temp_dir, "temp_dir")?,
            must_be_denied_after_apply: canonicalize_required_paths(
                self.must_be_denied_after_apply,
                "must_be_denied_after_apply",
            )?,
            denied_when_mounts_apply: canonicalize_required_paths(
                self.denied_when_mounts_apply,
                "denied_when_mounts_apply",
            )?,
        })
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn validate_deferred_mount_assertions(&self) -> Result<(), SandboxProfileError> {
        for path in &self.denied_when_mounts_apply {
            let canonical = canonicalize_required_path(path, "denied_when_mounts_apply")?;
            // Path equality ignores some lexical differences. Require the exact
            // spelling so Inner checks the name declared before the hook ran.
            if canonical.as_os_str() != path.as_os_str() {
                return Err(SandboxProfileError::new(format!(
                    "denied_when_mounts_apply requires a canonical absolute path: {}",
                    path.display()
                )));
            }
        }
        Ok(())
    }

    pub fn write_allow_roots(&self) -> Vec<&Path> {
        let mut roots: Vec<&Path> = self
            .writable_roots
            .iter()
            .chain(&self.cache_roots)
            .map(PathBuf::as_path)
            .collect();
        roots.push(self.temp_dir.as_path());
        roots.sort_unstable();
        roots.dedup();
        roots
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxProfileError {
    message: String,
}

impl SandboxProfileError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for SandboxProfileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for SandboxProfileError {}

fn canonicalize_path(path: &Path) -> std::io::Result<PathBuf> {
    #[cfg(test)]
    CANONICALIZE_CALLS.with(|count| count.set(count.get() + 1));
    path.canonicalize()
}

#[cfg(test)]
thread_local! {
    static CANONICALIZE_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn canonicalize_required_dirs(
    paths: Vec<PathBuf>,
    field: &str,
) -> Result<Vec<PathBuf>, SandboxProfileError> {
    paths
        .into_iter()
        .map(|path| canonicalize_required_dir(path, field))
        .collect()
}

fn canonicalize_required_dir(path: PathBuf, field: &str) -> Result<PathBuf, SandboxProfileError> {
    validate_absolute(&path, field)?;
    let canonical = canonicalize_path(&path).map_err(|error| {
        SandboxProfileError::new(format!(
            "{field} path is not an existing directory: {}: {error}",
            path.display()
        ))
    })?;
    if !canonical.is_dir() {
        return Err(SandboxProfileError::new(format!(
            "{field} path is not a directory: {}",
            path.display()
        )));
    }
    Ok(canonical)
}

/// Resolve each file through its existing parent directory, keeping the final
/// name as written: a final symlink is never followed into a wider grant.
fn canonicalize_files(
    paths: Vec<PathBuf>,
    field: &str,
) -> Result<Vec<PathBuf>, SandboxProfileError> {
    let mut canonical = Vec::with_capacity(paths.len());
    for path in paths {
        validate_absolute(&path, field)?;
        let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
            return Err(SandboxProfileError::new(format!(
                "{field} path has no parent directory: {}",
                path.display()
            )));
        };
        canonical.push(canonicalize_required_dir(parent.to_path_buf(), field)?.join(name));
    }
    canonical.sort_unstable();
    canonical.dedup();
    Ok(canonical)
}

fn canonicalize_required_paths(
    paths: Vec<PathBuf>,
    field: &str,
) -> Result<Vec<PathBuf>, SandboxProfileError> {
    let mut canonical = Vec::with_capacity(paths.len());
    for path in paths {
        canonical.push(canonicalize_required_path(&path, field)?);
    }
    canonical.sort_unstable();
    canonical.dedup();
    Ok(canonical)
}

fn canonicalize_required_path(path: &Path, field: &str) -> Result<PathBuf, SandboxProfileError> {
    validate_absolute(path, field)?;
    canonicalize_path(path).map_err(|error| {
        SandboxProfileError::new(format!(
            "{field} path does not exist: {}: {error}",
            path.display()
        ))
    })
}

/// Exact-file exceptions share the writable-file provenance, so a transient Git
/// lock never becomes a required path or resolves through its final symlink.
fn canonicalize_data_allows(
    paths: Vec<PathBuf>,
    exact_files: &[PathBuf],
    field: &str,
) -> Result<Vec<PathBuf>, SandboxProfileError> {
    let mut canonical = Vec::new();
    let mut required = Vec::new();
    for path in paths {
        if let Some(file) = canonicalize_exact_file(&path, exact_files, field)? {
            canonical.push(file);
        } else {
            required.push(path);
        }
    }
    canonical.extend(canonicalize_required_paths(required, field)?);
    canonical.sort_unstable();
    canonical.dedup();
    Ok(canonical)
}

fn canonicalize_exact_file(
    path: &Path,
    exact_files: &[PathBuf],
    field: &str,
) -> Result<Option<PathBuf>, SandboxProfileError> {
    if !exact_files
        .iter()
        .any(|file| file.file_name() == path.file_name())
    {
        return Ok(None);
    }
    let mut files = canonicalize_files(vec![path.to_path_buf()], field)?;
    Ok(files.pop().filter(|file| exact_files.contains(file)))
}

fn canonicalize_read_grants(
    paths: Vec<PathBuf>,
    listed: Vec<PathBuf>,
    exact_files: &[PathBuf],
) -> Result<(Vec<PathBuf>, Vec<PathBuf>), SandboxProfileError> {
    let inventory = listed.into_iter().collect::<BTreeSet<_>>();
    let path_set = paths.iter().collect::<BTreeSet<_>>();
    if inventory.iter().any(|path| !path_set.contains(path)) {
        return Err(SandboxProfileError::new(
            "read_allow_listed must be a subset of read_allow",
        ));
    }
    let mut canonical = Vec::new();
    let mut canonical_listed = Vec::new();
    let mut required = BTreeSet::new();
    for path in paths {
        validate_absolute(&path, "read_allow")?;
        if let Some(resolved) = canonicalize_exact_file(&path, exact_files, "read_allow")? {
            if resolved.is_file() {
                canonical_listed.push(resolved.clone());
                canonical.push(resolved);
            }
            continue;
        }
        let from_listing = inventory.contains(&path);
        let resolved = match canonicalize_path(&path) {
            Ok(resolved) => resolved,
            // Omitting a vanished inventory entry only removes an additive read
            // grant. Explicit read paths still fail closed, even after transfer.
            Err(error) if from_listing && error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => {
                return Err(SandboxProfileError::new(format!(
                    "read_allow path does not exist: {}: {error}",
                    path.display()
                )))
            }
        };
        if from_listing {
            canonical_listed.push(resolved.clone());
        } else {
            required.insert(resolved.clone());
        }
        canonical.push(resolved);
    }
    canonical.sort_unstable();
    canonical.dedup();
    canonical_listed.sort_unstable();
    canonical_listed.dedup();
    canonical_listed.retain(|path| !required.contains(path));
    Ok((canonical, canonical_listed))
}

fn canonicalize_denies(
    paths: Vec<PathBuf>,
    field: &str,
    resolved: &mut HashMap<PathBuf, PathBuf>,
    preserve_aliases: bool,
) -> Result<Vec<PathBuf>, SandboxProfileError> {
    let mut canonical = canonicalize_optional_paths(paths.clone(), field, resolved)?;
    if preserve_aliases {
        // Protect the alias as well as its target: replacing a config symlink
        // must not replace an immutable file with target-controlled contents.
        canonical.extend(
            paths
                .into_iter()
                .filter(|path| validate_normalized(path, field).is_ok()),
        );
        canonical.sort_unstable();
        canonical.dedup();
    }
    Ok(canonical)
}

fn canonicalize_optional_paths(
    paths: Vec<PathBuf>,
    field: &str,
    resolved: &mut HashMap<PathBuf, PathBuf>,
) -> Result<Vec<PathBuf>, SandboxProfileError> {
    let mut canonical = Vec::with_capacity(paths.len());
    for path in paths {
        validate_absolute(&path, field)?;
        if let Some(known) = resolved.get(&path) {
            canonical.push(known.clone());
            continue;
        }
        let normalized = match canonicalize_path(&path) {
            Ok(path) => path,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                validate_normalized(&path, field)?;
                canonicalize_missing_path(path.clone(), field)?
            }
            Err(error) => {
                return Err(canonicalization_error(&path, field, &error));
            }
        };
        resolved.insert(path, normalized.clone());
        canonical.push(normalized);
    }
    canonical.sort_unstable();
    canonical.dedup();
    Ok(canonical)
}

fn canonicalize_missing_path(path: PathBuf, field: &str) -> Result<PathBuf, SandboxProfileError> {
    let original = path.clone();
    let mut ancestor = path;
    let mut missing_tail = Vec::new();

    loop {
        match canonicalize_path(&ancestor) {
            Ok(mut canonical) => {
                for component in missing_tail.iter().rev() {
                    canonical.push(component);
                }
                return Ok(canonical);
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                match std::fs::symlink_metadata(&ancestor) {
                    Ok(metadata) if metadata.file_type().is_symlink() => {
                        return resolve_dangling_symlinks(&original, field);
                    }
                    Ok(_) => return Err(canonicalization_error(&original, field, &error)),
                    Err(probe_error) if probe_error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(probe_error) => {
                        return Err(canonicalization_error(&original, field, &probe_error));
                    }
                }
                let Some(component) = ancestor.file_name().map(ToOwned::to_owned) else {
                    return Err(canonicalization_error(&original, field, &error));
                };
                missing_tail.push(component);
                if !ancestor.pop() {
                    return Err(canonicalization_error(&original, field, &error));
                }
            }
            Err(error) => return Err(canonicalization_error(&original, field, &error)),
        }
    }
}

fn resolve_dangling_symlinks(path: &Path, field: &str) -> Result<PathBuf, SandboxProfileError> {
    const MAX_SYMLINKS: usize = 8;
    let mut pending: VecDeque<_> = path
        .components()
        .map(|component| component.as_os_str().to_owned())
        .collect();
    let mut canonical = PathBuf::new();
    let mut visited = BTreeSet::new();
    let mut links = 0;
    while let Some(component) = pending.pop_front() {
        match Path::new(&component).components().next().unwrap() {
            Component::ParentDir => {
                canonical.pop();
                continue;
            }
            Component::CurDir => continue,
            _ => canonical.push(&component),
        }
        match std::fs::symlink_metadata(&canonical) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                // Include the remaining suffix so a finite path that visits a
                // link twice (for example via `..`) is not mistaken for a loop.
                if !visited.insert((canonical.clone(), pending.clone())) {
                    return Err(SandboxProfileError::new(format!(
                        "symlink loop in {field} path: {}",
                        path.display()
                    )));
                }
                links += 1;
                if links > MAX_SYMLINKS {
                    return Err(SandboxProfileError::new(format!(
                        "symlink limit ({MAX_SYMLINKS}) exceeded in {field} path: {}",
                        path.display()
                    )));
                }
                let target = std::fs::read_link(&canonical)
                    .map_err(|error| canonicalization_error(path, field, &error))?;
                if target.to_str().is_none() {
                    return Err(SandboxProfileError::new(format!(
                        "non-UTF-8 symlink target in {field} path: {}",
                        path.display()
                    )));
                }
                // Resolve relative targets against the link's resolved parent.
                // Process components in order: lexical cleanup before following
                // another symlink would give `..` the wrong parent.
                if target.is_absolute() {
                    canonical.clear();
                } else {
                    canonical.pop();
                }
                for part in target.components().rev() {
                    pending.push_front(part.as_os_str().to_owned());
                }
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(canonicalization_error(path, field, &error)),
        }
    }
    // Seatbelt matches the resolved target, not the symlink's spelling.
    // Landlock grants also follow links, but cannot express negative socket
    // rules; the launcher reports that existing limitation separately.
    canonicalize_missing_path(canonical, field)
}

fn canonicalization_error(path: &Path, field: &str, error: &std::io::Error) -> SandboxProfileError {
    #[cfg(unix)]
    let symlink_loop = error.raw_os_error() == Some(libc::ELOOP);
    #[cfg(windows)]
    let symlink_loop = error.raw_os_error() == Some(1921); // ERROR_CANT_RESOLVE_FILENAME
    #[cfg(not(any(unix, windows)))]
    let symlink_loop = false;
    if symlink_loop {
        return SandboxProfileError::new(format!(
            "symlink loop while canonicalizing {field} path {}: {error}",
            path.display()
        ));
    }
    SandboxProfileError::new(format!(
        "failed to canonicalize {field} path {}: {error}",
        path.display()
    ))
}

fn validate_absolute(path: &Path, field: &str) -> Result<(), SandboxProfileError> {
    if path.is_absolute() {
        Ok(())
    } else {
        Err(SandboxProfileError::new(format!(
            "{field} paths must be absolute: {}",
            path.display()
        )))
    }
}

fn validate_normalized(path: &Path, field: &str) -> Result<(), SandboxProfileError> {
    if path
        .components()
        .any(|component| matches!(component, Component::ParentDir | Component::CurDir))
    {
        return Err(SandboxProfileError::new(format!(
            "nonexistent {field} paths must be normalized: {}",
            path.display()
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn macos_read_allow_list_opt_in_wire_and_validation() {
        let dir = tempfile::tempdir().unwrap();
        let mut profile = SandboxProfile::build(
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            dir.path().to_path_buf(),
        )
        .unwrap();
        let key = "enforce_macos_read_allow_list";
        let legacy = serde_json::to_value(&profile).unwrap();
        assert!(legacy.get(key).is_none());
        let decoded: SandboxProfile = serde_json::from_value(legacy).unwrap();
        assert!(!decoded.enforce_macos_read_allow_list);

        profile.enforce_macos_read_allow_list = true;
        let opted_in = serde_json::to_value(&profile).unwrap();
        assert_eq!(opted_in[key], true);
        let decoded: SandboxProfile = serde_json::from_value(opted_in).unwrap();
        let result = decoded.canonicalize_for_launch();
        if cfg!(windows) {
            assert!(result
                .unwrap_err()
                .to_string()
                .contains("unsupported on Windows"));
        } else {
            assert!(result.unwrap().enforce_macos_read_allow_list);
        }

        profile.reads = ReadPolicy::DenyList;
        assert!(profile
            .canonicalize_for_launch()
            .unwrap_err()
            .to_string()
            .contains("requires reads: allow_list"));
    }

    #[test]
    fn exact_file_exceptions_survive_disappearing_locks_without_widening() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let common = root.join("main/.git");
        std::fs::create_dir_all(&common).unwrap();
        let files =
            ["packed-refs", "packed-refs.lock", "packed-refs.new"].map(|name| common.join(name));
        let mut profile = SandboxProfile::build(
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            root.clone(),
        )
        .unwrap();
        profile.writable_files = files.to_vec();
        profile.data_policy = SandboxDataPolicy {
            deny: vec![common.clone()],
            read_allow: files.to_vec(),
            read_files: Vec::new(),
            write_allow: files.to_vec(),
            read_metadata_allow: Vec::new(),
            readable_names_in: None,
        };
        // None of Git's optional files needs to exist at initial profile build.
        let mut profile = profile.canonicalize_for_launch().unwrap();
        for file in &files {
            std::fs::write(file, "temporary Git state").unwrap();
        }
        profile.read_allow = files.to_vec();
        let profile = profile.canonicalize_for_launch().unwrap();
        let bytes = serde_json::to_vec(&profile).unwrap();
        for file in &files {
            std::fs::remove_file(file).unwrap();
        }
        // A lock present at build can be gone when the launcher receives it.
        let transferred: SandboxProfile = serde_json::from_slice(&bytes).unwrap();
        let profile = transferred.canonicalize_for_launch().unwrap();
        assert!(profile.read_allow.is_empty());
        assert_eq!(profile.writable_files.len(), 3);
        for allows in [
            &profile.data_policy.read_allow,
            &profile.data_policy.write_allow,
        ] {
            for file in &files {
                assert!(allows.contains(file));
                profile
                    .data_policy
                    .validate_grants([file.as_path()], allows, &profile.writable_files)
                    .unwrap();
            }
            for path in [
                common.clone(),
                common.join("config"),
                common.join("hooks/post-commit"),
                common.join("worktrees/sibling"),
                common.join("packed-refs.other"),
                common.join("packed-refs.lock/child"),
                common.join("packed-refs.new/child"),
            ] {
                assert!(
                    profile
                        .data_policy
                        .validate_grants([path.as_path()], allows, &profile.writable_files,)
                        .is_err(),
                    "unexpected private-store grant: {path:?}"
                );
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn exact_file_exceptions_resolve_parent_aliases_but_not_final_symlinks() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let common = root.join("common");
        let alias = root.join("alias");
        std::fs::create_dir(&common).unwrap();
        symlink(&common, &alias).unwrap();
        let target = root.join("config");
        std::fs::write(&target, "protected").unwrap();
        symlink(&target, common.join("packed-refs.lock")).unwrap();
        let file = alias.join("packed-refs.lock");
        let mut profile = SandboxProfile::build(
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            root.clone(),
        )
        .unwrap();
        profile.writable_files = vec![common.join("packed-refs.lock")];
        profile.read_allow = vec![file.clone()];
        profile.data_policy = SandboxDataPolicy {
            read_allow: vec![file.clone()],
            write_allow: vec![file],
            ..Default::default()
        };
        let profile = profile.canonicalize_for_launch().unwrap();
        assert_eq!(profile.data_policy.read_allow, profile.writable_files);
        assert_eq!(profile.data_policy.write_allow, profile.writable_files);
        assert_eq!(profile.read_allow, profile.writable_files);
        assert!(!profile.data_policy.read_allow.contains(&target));
    }

    #[test]
    fn private_store_lock_exception_stays_a_single_file_after_transfer() {
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path().canonicalize().unwrap().join("store");
        std::fs::create_dir_all(&store).unwrap();
        let lock = store.join("queue.lock");
        std::fs::write(&lock, "lock").unwrap();
        let policy = SandboxDataPolicy {
            deny: vec![store.clone()],
            read_allow: vec![lock.clone()],
            read_files: Vec::new(),
            write_allow: vec![lock.clone()],
            read_metadata_allow: Vec::new(),
            readable_names_in: None,
        }
        .canonicalize(&[], false)
        .unwrap();
        let transferred: SandboxDataPolicy =
            serde_json::from_slice(&serde_json::to_vec(&policy).unwrap()).unwrap();
        let transferred = transferred.canonicalize(&[], false).unwrap();
        assert_eq!(transferred, policy);
        assert!(policy
            .validate_grants([lock.as_path()], &policy.write_allow, &[])
            .is_ok());
        for path in [&store, &store.join("other.lock")] {
            assert!(policy
                .validate_grants([path.as_path()], &policy.write_allow, &[])
                .is_err());
        }
    }

    #[test]
    fn private_store_grants_require_exact_descendant_carve_outs() {
        let base = tempfile::tempdir().unwrap();
        let store = base.path().join("cortexkit");
        let own = store.join("worktrees/own");
        let io = store.join("tasks/own/io");
        let hooks = store.join("git-hooks/current");
        let policy = SandboxDataPolicy {
            deny: vec![store.clone()],
            read_allow: vec![own.clone(), io.clone(), hooks.clone()],
            read_files: Vec::new(),
            write_allow: vec![own.clone(), io.clone()],
            read_metadata_allow: Vec::new(),
            readable_names_in: None,
        };
        for allowed in [&own, &io, &own.join("new-file"), &io.join("temp")] {
            policy
                .validate_grants([allowed.as_path()], &policy.read_allow, &[])
                .unwrap();
            policy
                .validate_grants([allowed.as_path()], &policy.write_allow, &[])
                .unwrap();
        }
        policy
            .validate_grants([hooks.as_path()], &policy.read_allow, &[])
            .unwrap();
        for denied in [
            store.clone(),
            base.path().to_path_buf(),
            store.join("worktrees/other"),
            store.join("tasks/other/io"),
            hooks,
        ] {
            assert!(
                policy
                    .validate_grants([denied.as_path()], &policy.write_allow, &[])
                    .is_err(),
                "{}",
                denied.display()
            );
        }
        assert!(
            policy
                .validate_grants([store.as_path()], std::slice::from_ref(&store), &[])
                .is_err(),
            "a whole-store exception must fail closed"
        );
    }

    #[test]
    fn shared_denies_normalize_each_path_once_per_profile() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let deny: Vec<_> = [".ssh", ".aws", ".gnupg", ".config/gcloud", ".azure"]
            .into_iter()
            .map(|name| root.join(name))
            .collect();
        CANONICALIZE_CALLS.with(|count| count.set(0));
        let profile = SandboxProfile::build(
            vec![root.clone()],
            deny.clone(),
            Vec::new(),
            Vec::new(),
            deny.clone(),
            Vec::new(),
            Vec::new(),
            root.clone(),
        )
        .unwrap();
        let calls = CANONICALIZE_CALLS.with(std::cell::Cell::get);
        eprintln!("canonicalization calls per profile: {calls}");
        assert_eq!(calls, 18);
        let mut expected = deny;
        expected.sort_unstable();
        assert_eq!(profile.write_deny, expected);
        assert_eq!(profile.read_deny, expected);
        assert!(!profile.read_deny.contains(&root.join(".config/cortexkit")));
        CANONICALIZE_CALLS.with(|count| count.set(0));
        assert_eq!(profile.clone().canonicalize_for_launch().unwrap(), profile);
        assert_eq!(CANONICALIZE_CALLS.with(std::cell::Cell::get), 18);
    }

    #[cfg(unix)]
    #[test]
    fn deny_normalization_is_fresh_for_every_profile_and_launcher() {
        use std::os::unix::fs::symlink;

        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let target = root.join("credential-target");
        std::fs::create_dir(&target).unwrap();
        let deny = root.join(".ssh");
        let build = || {
            SandboxProfile::build(
                vec![root.clone()],
                vec![deny.clone()],
                Vec::new(),
                Vec::new(),
                vec![deny.clone()],
                Vec::new(),
                Vec::new(),
                root.clone(),
            )
            .unwrap()
        };
        let missing = build();
        assert_eq!(missing.read_deny, vec![deny.clone()]);
        symlink(&target, &deny).unwrap();
        let existing = build();
        // Revalidation adds the current target without dropping the spelling
        // an agent could replace or retarget after launch.
        let paths = vec![deny.clone(), target];
        assert_eq!(existing.read_deny, paths);
        assert_eq!(existing.write_deny, existing.read_deny);
        assert_eq!(missing.canonicalize_for_launch().unwrap().read_deny, paths);
        std::fs::remove_file(&deny).unwrap();
        assert_eq!(build().read_deny, vec![deny]);
    }

    #[cfg(unix)]
    fn dangling_deny_profile(root: &Path, deny: &Path) -> SandboxProfile {
        SandboxProfile {
            write_deny: vec![deny.to_path_buf()],
            write_deny_nested: vec![deny.to_path_buf()],
            read_deny: vec![deny.to_path_buf()],
            socket_deny: vec![deny.to_path_buf()],
            ..SandboxProfile::build(
                vec![root.to_path_buf()],
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
                root.to_path_buf(),
            )
            .unwrap()
        }
    }

    #[cfg(unix)]
    fn assert_dangling_denies_resolve(root: &Path, deny: &Path, target: &Path) {
        let raw = dangling_deny_profile(root, deny);
        let socket_only = SandboxProfile::build(
            raw.writable_roots.clone(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            raw.socket_deny.clone(),
            Vec::new(),
            root.to_path_buf(),
        )
        .expect("compile dangling socket deny");
        // An absolute file deny protects both the current target and the alias
        // an agent could replace after the launcher resolves the symlink.
        let mut paths = vec![deny.to_path_buf(), target.to_path_buf()];
        paths.sort();
        let socket_paths = if cfg!(target_os = "macos") {
            paths.clone()
        } else {
            vec![target.to_path_buf()]
        };
        assert_eq!(socket_only.socket_deny, socket_paths);
        let compiled = SandboxProfile::build(
            raw.writable_roots.clone(),
            raw.write_deny.clone(),
            raw.write_deny_nested.clone(),
            raw.read_allow.clone(),
            raw.read_deny.clone(),
            raw.socket_deny.clone(),
            raw.cache_roots.clone(),
            raw.temp_dir.clone(),
        )
        .expect("compile dangling deny");
        let launched = raw.canonicalize_for_launch().expect("launch dangling deny");
        assert_eq!(compiled, launched);
        assert_eq!(compiled.write_deny, paths);
        assert_eq!(compiled.read_deny, paths);
        assert_eq!(compiled.write_deny_nested, paths);
        assert_eq!(compiled.socket_deny, socket_paths);
        assert_eq!(
            compiled.clone().canonicalize_for_launch().unwrap(),
            compiled
        );
    }

    #[cfg(unix)]
    #[test]
    fn dangling_symlink_denies_resolve_missing_target() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let target_dir = root.join("target-dir");
        std::fs::create_dir(&target_dir).unwrap();
        let alias = root.join("target-alias");
        std::os::unix::fs::symlink(&target_dir, &alias).unwrap();
        let deny = root.join("docker.sock");
        std::os::unix::fs::symlink(alias.join("missing/docker.sock"), &deny).unwrap();
        assert_dangling_denies_resolve(&root, &deny, &target_dir.join("missing/docker.sock"));
    }

    #[cfg(unix)]
    #[test]
    fn dangling_symlink_denies_resolve_relative_two_hop_chain() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        std::fs::create_dir(root.join("links")).unwrap();
        let deny = root.join("links/docker.sock");
        std::os::unix::fs::symlink("../relay", &deny).unwrap();
        std::os::unix::fs::symlink("missing/docker.sock", root.join("relay")).unwrap();
        assert_dangling_denies_resolve(&root, &deny, &root.join("missing/docker.sock"));
        assert_dangling_denies_resolve(
            &root,
            &deny.join("nested"),
            &root.join("missing/docker.sock/nested"),
        );
    }

    #[cfg(unix)]
    #[test]
    fn dangling_symlink_denies_reject_loop_by_name() {
        let root = tempfile::tempdir().unwrap();
        let deny = root.path().join("docker.sock");
        std::os::unix::fs::symlink("relay", &deny).unwrap();
        std::os::unix::fs::symlink("docker.sock", root.path().join("relay")).unwrap();
        let error = dangling_deny_profile(root.path(), &deny)
            .canonicalize_for_launch()
            .unwrap_err()
            .to_string();
        assert!(error.contains("symlink loop"), "{error}");
        assert!(error.contains("write_deny"), "{error}");
    }

    #[cfg(unix)]
    #[test]
    fn dangling_symlink_denies_reject_chain_limit_by_name() {
        let root = tempfile::tempdir().unwrap();
        for index in 0..9 {
            std::os::unix::fs::symlink(
                format!("link-{}", index + 1),
                root.path().join(format!("link-{index}")),
            )
            .unwrap();
        }
        let error = dangling_deny_profile(root.path(), &root.path().join("link-0"))
            .canonicalize_for_launch()
            .unwrap_err()
            .to_string();
        assert!(error.contains("symlink limit (8)"), "{error}");
    }

    #[cfg(unix)]
    #[test]
    fn dangling_symlink_denies_accept_eight_hops() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        for index in 0..8 {
            std::os::unix::fs::symlink(
                format!("link-{}", index + 1),
                root.join(format!("link-{index}")),
            )
            .unwrap();
        }
        assert_dangling_denies_resolve(&root, &root.join("link-0"), &root.join("link-8"));
    }

    #[cfg(unix)]
    #[test]
    fn dangling_symlink_denies_reject_non_utf8_target_by_name() {
        use std::os::unix::ffi::OsStrExt;
        let root = tempfile::tempdir().unwrap();
        let deny = root.path().join("docker.sock");
        std::os::unix::fs::symlink(std::ffi::OsStr::from_bytes(b"missing-\xff"), &deny).unwrap();
        let error = dangling_deny_profile(root.path(), &deny)
            .canonicalize_for_launch()
            .unwrap_err()
            .to_string();
        assert!(error.contains("non-UTF-8 symlink target"), "{error}");
    }

    #[test]
    fn build_canonicalizes_write_paths_and_retains_missing_denies() {
        let root = tempfile::tempdir().expect("temp root");
        let project = root.path().join("project");
        let cache = root.path().join("cache");
        let temp = root.path().join("temp");
        std::fs::create_dir_all(&project).expect("project");
        std::fs::create_dir_all(&cache).expect("cache");
        std::fs::create_dir_all(&temp).expect("temp");
        std::fs::write(project.join("readable.txt"), b"readable").expect("readable file");
        let missing = root.path().join("missing-secret");
        let canonical_missing = root
            .path()
            .canonicalize()
            .expect("canonical root")
            .join("missing-secret");

        let profile = SandboxProfile::build(
            vec![project.clone()],
            Vec::new(),
            Vec::new(),
            vec![project.join("readable.txt")],
            vec![missing.clone()],
            Vec::new(),
            vec![cache.clone()],
            temp.clone(),
        )
        .expect("build profile");

        assert_eq!(
            profile.writable_roots,
            vec![project.canonicalize().unwrap()]
        );
        assert_eq!(
            profile.read_allow,
            vec![project.join("readable.txt").canonicalize().unwrap()]
        );
        assert_eq!(profile.cache_roots, vec![cache.canonicalize().unwrap()]);
        assert_eq!(profile.temp_dir, temp.canonicalize().unwrap());
        // The deny list retains the supplied spelling as well as the canonical path.
        // A Windows temp path can use a short name; matching spellings need one entry.
        let mut expected_denies = vec![missing, canonical_missing];
        expected_denies.sort_unstable();
        expected_denies.dedup();
        assert_eq!(profile.read_deny, expected_denies);
    }

    #[test]
    fn explicit_read_allow_missing_at_build_or_launch_still_refuses() {
        let root = tempfile::tempdir().unwrap();
        let readable = root.path().join("explicit");
        let build = || {
            SandboxProfile::build(
                Vec::new(),
                Vec::new(),
                Vec::new(),
                vec![readable.clone()],
                Vec::new(),
                Vec::new(),
                Vec::new(),
                root.path().to_path_buf(),
            )
        };
        assert!(build()
            .unwrap_err()
            .to_string()
            .contains("read_allow path does not exist"));
        std::fs::write(&readable, "explicit grant").unwrap();
        let profile = build().unwrap();
        assert!(profile.read_allow_listed.is_empty());
        let transferred: SandboxProfile =
            serde_json::from_slice(&serde_json::to_vec(&profile).unwrap()).unwrap();
        std::fs::remove_file(&readable).unwrap();
        assert!(transferred
            .canonicalize_for_launch()
            .unwrap_err()
            .to_string()
            .contains("read_allow path does not exist"));
    }

    #[test]
    fn listed_read_allow_provenance_survives_transfer_and_only_narrows_grants() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let kept = root.join("kept");
        let vanished = root.join("vanished");
        for path in [&kept, &vanished] {
            std::fs::write(path, "listed file").unwrap();
        }
        let mut profile = SandboxProfile::build(
            Vec::new(),
            Vec::new(),
            Vec::new(),
            vec![kept.clone(), vanished.clone()],
            Vec::new(),
            Vec::new(),
            Vec::new(),
            root.clone(),
        )
        .unwrap();
        profile.read_allow_listed = vec![kept.clone(), vanished.clone()];
        let transferred: SandboxProfile =
            serde_json::from_slice(&serde_json::to_vec(&profile).unwrap()).unwrap();
        std::fs::remove_file(&vanished).unwrap();
        let validated = transferred.canonicalize_for_launch().unwrap();
        assert_eq!(validated.read_allow, vec![kept.clone()]);
        assert_eq!(validated.read_allow_listed, vec![kept]);
        assert!(!validated.read_allow.contains(&root));
        assert!(validated
            .read_allow
            .iter()
            .all(|path| profile.read_allow.contains(path)));
        assert_eq!(
            validated.clone().canonicalize_for_launch().unwrap(),
            validated
        );
    }

    #[test]
    fn listed_read_allow_rejects_unrelated_provenance() {
        let root = tempfile::tempdir().unwrap();
        let mut profile = SandboxProfile::build(
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            root.path().to_path_buf(),
        )
        .unwrap();
        profile
            .read_allow_listed
            .push(root.path().join("not-a-grant"));
        assert!(profile
            .canonicalize_for_launch()
            .unwrap_err()
            .to_string()
            .contains("subset"));
    }

    #[cfg(unix)]
    #[test]
    fn listed_read_allow_does_not_hide_non_missing_errors_or_explicit_aliases() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let explicit = root.join("explicit");
        let alias = root.join("listed-alias");
        std::fs::write(&explicit, "required").unwrap();
        std::os::unix::fs::symlink(&explicit, &alias).unwrap();
        let (paths, listed) = canonicalize_read_grants(
            vec![explicit.clone(), alias.clone()],
            vec![alias.clone()],
            &[],
        )
        .unwrap();
        assert_eq!(paths, vec![explicit]);
        assert!(
            listed.is_empty(),
            "explicit grants must win canonical collisions"
        );
        std::fs::remove_file(&alias).unwrap();
        std::os::unix::fs::symlink(&alias, &alias).unwrap();
        assert!(canonicalize_read_grants(vec![alias.clone()], vec![alias], &[]).is_err());
    }

    #[test]
    fn mixed_profile_versions_fail_closed() {
        let root = tempfile::tempdir().unwrap();
        let mut profile = SandboxProfile::build(
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            root.path().to_path_buf(),
        )
        .unwrap();
        profile.v = SANDBOX_PROFILE_VERSION + 1;
        assert!(profile
            .canonicalize_for_launch()
            .unwrap_err()
            .to_string()
            .contains("unsupported sandbox profile version"));
    }

    #[test]
    fn launch_validation_retains_normalized_missing_deny_paths() {
        let root = tempfile::tempdir().expect("temp root");
        let root = root.path().canonicalize().expect("canonical root");
        let profile = SandboxProfile::build(
            vec![root.clone()],
            vec![root.join("missing-write-deny")],
            vec![root.join("missing-nested")],
            vec![root.clone()],
            vec![root.join("missing-secret")],
            vec![root.join("missing.sock")],
            Vec::new(),
            root.clone(),
        )
        .unwrap()
        .canonicalize_for_launch()
        .expect("validate profile");

        assert_eq!(profile.write_deny, vec![root.join("missing-write-deny")]);
        assert_eq!(profile.write_deny_nested, vec![root.join("missing-nested")]);
        assert_eq!(profile.read_deny, vec![root.join("missing-secret")]);
        assert_eq!(profile.socket_deny, vec![root.join("missing.sock")]);
    }

    #[cfg(unix)]
    #[test]
    fn relaxed_denies_retain_symlink_identity_and_resolved_target() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path().canonicalize().unwrap();
        let target = root.join("operator-config");
        let alias = root.join("config");
        std::fs::write(&target, "operator").unwrap();
        std::os::unix::fs::symlink(&target, &alias).unwrap();
        let mut profile = SandboxProfile::build(
            vec![root.clone()],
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
        profile.write_deny.push(alias.clone());
        let profile = profile.canonicalize_for_launch().unwrap();
        assert!(profile.write_deny.contains(&alias));
        assert!(profile.write_deny.contains(&target));
        assert_eq!(profile.clone().canonicalize_for_launch().unwrap(), profile);
    }
}
