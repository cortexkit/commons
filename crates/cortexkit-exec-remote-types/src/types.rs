use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::BTreeMap;
use std::path::{Component, Path};
pub use uuid::Uuid;

/// Raw bytes, not text: an output chunk can split a UTF-8 character.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BytePayload(pub Vec<u8>);

impl Serialize for BytePayload {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&STANDARD.encode(&self.0))
    }
}

impl<'de> Deserialize<'de> for BytePayload {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let encoded = String::deserialize(deserializer)?;
        STANDARD
            .decode(encoded)
            .map(Self)
            .map_err(serde::de::Error::custom)
    }
}

/// Network access requested by a caller or actually granted by a runner.
///
/// A job granted outbound access may have had outside effects. A caller must
/// not automatically rerun it after an unknown outcome.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[non_exhaustive]
#[serde(from = "String", into = "String")]
pub enum Network {
    /// The job may open outbound connections to the internet. This never means
    /// access to the caller's machine or local network; the runner must enforce
    /// that isolation.
    Outbound,
    /// The caller wants no internet access for this job, whatever the default
    /// of its Remote Builds settings says. Never upgraded to another access.
    ///
    /// Only the caller's own Remote Builds needs it: it settles the question and
    /// then sends the job to a build server with the field absent, which a server
    /// has always taken as offline. A program that is older than this value reads
    /// it as [`Network::Unknown`] and refuses the job before it starts.
    Offline,
    /// A network mode this version does not recognise. A runner receiving it in
    /// a request must refuse the job before start with
    /// [`RefusalReason::NetworkUnsupported`], not downgrade or upgrade access.
    Unknown(String),
}

impl From<String> for Network {
    fn from(network: String) -> Self {
        match network.as_str() {
            "outbound" => Self::Outbound,
            "offline" => Self::Offline,
            _ => Self::Unknown(network),
        }
    }
}

impl From<Network> for String {
    fn from(network: Network) -> Self {
        match network {
            Network::Outbound => "outbound".into(),
            Network::Offline => "offline".into(),
            Network::Unknown(network) => network,
        }
    }
}

/// The operating system requested for a run or used by the runner.
///
/// An absent request means Linux. Runners must refuse unknown requested platforms
/// before start rather than silently running the command elsewhere.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[non_exhaustive]
#[serde(from = "String", into = "String")]
pub enum Platform {
    /// Run on Linux.
    Linux,
    /// Run on Windows.
    Windows,
    /// Run on macOS.
    Macos,
    /// A platform string this version does not recognise.
    Unknown(String),
}

impl From<String> for Platform {
    fn from(platform: String) -> Self {
        match platform.as_str() {
            "linux" => Self::Linux,
            "windows" => Self::Windows,
            "macos" => Self::Macos,
            _ => Self::Unknown(platform),
        }
    }
}

impl From<Platform> for String {
    fn from(platform: Platform) -> Self {
        match platform {
            Platform::Linux => "linux".into(),
            Platform::Windows => "windows".into(),
            Platform::Macos => "macos".into(),
            Platform::Unknown(platform) => platform,
        }
    }
}

/// `exec.run` parameters; executor-owned IDs and snapshot metadata are absent.
/// Both timeout and queue_wait_limit_s are measured in seconds.
///
/// Use [`Self::new`] and the `with_*` setters so future optional fields remain
/// additive for callers.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[non_exhaustive]
pub struct RunRequest {
    pub workspace_key: String,
    pub repository_root: String,
    pub cwd: String,
    pub command: String,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weight_hint: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue_wait_limit_s: Option<u64>,
    #[serde(default)]
    pub siblings: Vec<String>,
    /// Requested network access. What an absent field means depends on who sends
    /// it. From a caller to its own Remote Builds, it means "as Remote Builds'
    /// settings say", which can be online; a caller that needs a job to stay off
    /// the internet says [`Network::Offline`]. On its way to a build server, it
    /// means offline. The runner enforces the isolation and reports the access actually granted in [`Accepted::network`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<Network>,
    /// Requested execution platform. Absent means Linux; the runner reports the
    /// platform it actually uses in [`Accepted::platform`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<Platform>,
    /// Paths relative to `cwd` to return with the stream. An empty list disables
    /// returned-file collection and its `return_result` record (or, with
    /// `return_chunked`, its `return_chunk` and `return_manifest` records).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub return_paths: Vec<String>,
    /// Total returned-file byte cap. `None` selects [`RETURN_MAX_BYTES_CAP`], or
    /// [`RETURN_CHUNKED_MAX_BYTES_CAP`] when `return_chunked` is set.
    /// Send values above [`RETURN_CHUNKED_MAX_BYTES_CAP`] only with chunked
    /// return to a runner advertising [`RETURN_LARGE_CAPABILITY`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub return_max_bytes: Option<u64>,
    /// Return the requested files as `return_chunk` records followed by one
    /// `return_manifest`, instead of one `return_result`. Set it only for a
    /// runner that advertises [`RETURN_CHUNKED_CAPABILITY`]. It has no effect
    /// when `return_paths` is empty. Omitted on the wire when false.
    #[serde(default, skip_serializing_if = "is_false")]
    pub return_chunked: bool,
    /// Opaque caller-chosen idempotency key: 16..=128 bytes of ASCII 0x21..=0x7e.
    /// Send only to an executor advertising [`SUBMISSION_KEY_CAPABILITY`]; older
    /// executors ignore unknown fields and could start a second job on resubmit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub submission_key: Option<String>,
    /// Resume an existing keyed job with records whose seq is strictly greater
    /// than this value. Requires `submission_key`; absent means replay from the
    /// beginning. Send only to an executor advertising [`SUBMISSION_KEY_CAPABILITY`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_from_seq: Option<u64>,
    /// Ask for display-only progress. Send `true` only to a
    /// runner advertising [`PROGRESS_CAPABILITY`]. Omitted when false.
    #[serde(default, skip_serializing_if = "is_false")]
    pub progress: bool,
    /// Stated job memory in MiB, in whole GiB from 1,024 to [`MEMORY_MAX_MIB`].
    /// Send only to a runner advertising [`MEMORY_CAPABILITY`]. When absent,
    /// the runner applies its default of 2 GiB per vCPU.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_mib: Option<u64>,
    /// Git-ignored files to add to the job snapshot, as forward-slash paths
    /// relative to `repository_root`. Send only to a runner advertising
    /// [`NAMED_IGNORED_FILES_CAPABILITY`]; older executors ignore this field.
    /// The runner re-checks every path and refuses the run before it starts
    /// if any check fails.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ignored_files: Vec<String>,
}

#[derive(Deserialize)]
struct RunRequestInput {
    workspace_key: String,
    repository_root: String,
    cwd: String,
    command: String,
    #[serde(default)]
    env: BTreeMap<String, String>,
    weight_hint: Option<u32>,
    timeout: Option<u64>,
    queue_wait_limit_s: Option<u64>,
    #[serde(default)]
    siblings: Vec<String>,
    network: Option<Network>,
    platform: Option<Platform>,
    #[serde(default)]
    return_paths: Vec<String>,
    return_max_bytes: Option<u64>,
    #[serde(default)]
    return_chunked: bool,
    submission_key: Option<String>,
    resume_from_seq: Option<u64>,
    #[serde(default)]
    progress: bool,
    #[serde(default, deserialize_with = "deserialize_memory_mib")]
    memory_mib: Option<u64>,
    #[serde(default)]
    ignored_files: Vec<String>,
}

fn deserialize_memory_mib<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<u64>, D::Error> {
    Option::<u64>::deserialize(deserializer)
        .map_err(|error| serde::de::Error::custom(format!("memory_mib: {error}")))
}

impl<'de> Deserialize<'de> for RunRequest {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let input = RunRequestInput::deserialize(deserializer)?;
        if let Some(key) = &input.submission_key {
            if !(16..=128).contains(&key.len())
                || !key.bytes().all(|byte| (0x21..=0x7e).contains(&byte))
            {
                return Err(serde::de::Error::custom(
                    "submission_key must be 16..=128 bytes of ASCII 0x21..=0x7e",
                ));
            }
        } else if input.resume_from_seq.is_some() {
            return Err(serde::de::Error::custom(
                "resume_from_seq requires submission_key",
            ));
        }
        if let Some(memory_mib) = input.memory_mib {
            if !(1024..=MEMORY_MAX_MIB).contains(&memory_mib) || memory_mib % 1024 != 0 {
                return Err(serde::de::Error::custom(
                    "memory_mib must be a whole GiB (multiple of 1024 MiB) from 1024 to 262144 MiB",
                ));
            }
        }
        Ok(Self {
            workspace_key: input.workspace_key,
            repository_root: input.repository_root,
            cwd: input.cwd,
            command: input.command,
            env: input.env,
            weight_hint: input.weight_hint,
            timeout: input.timeout,
            queue_wait_limit_s: input.queue_wait_limit_s,
            siblings: input.siblings,
            network: input.network,
            platform: input.platform,
            return_paths: input.return_paths,
            return_max_bytes: input.return_max_bytes,
            return_chunked: input.return_chunked,
            submission_key: input.submission_key,
            resume_from_seq: input.resume_from_seq,
            progress: input.progress,
            memory_mib: input.memory_mib,
            ignored_files: input.ignored_files,
        })
    }
}

// serde's `skip_serializing_if` needs a function taking a reference.
fn is_false(value: &bool) -> bool {
    !*value
}

impl RunRequest {
    /// An offline request with empty env/siblings and executor-default scheduling limits.
    pub fn new(
        workspace_key: impl Into<String>,
        repository_root: impl Into<String>,
        cwd: impl Into<String>,
        command: impl Into<String>,
    ) -> Self {
        Self {
            workspace_key: workspace_key.into(),
            repository_root: repository_root.into(),
            cwd: cwd.into(),
            command: command.into(),
            env: BTreeMap::new(),
            weight_hint: None,
            timeout: None,
            queue_wait_limit_s: None,
            siblings: Vec::new(),
            network: None,
            platform: None,
            return_paths: Vec::new(),
            return_max_bytes: None,
            return_chunked: false,
            submission_key: None,
            resume_from_seq: None,
            progress: false,
            memory_mib: None,
            ignored_files: Vec::new(),
        }
    }

    /// Set caller environment overrides; filtering belongs to the executor.
    pub fn with_env(mut self, env: BTreeMap<String, String>) -> Self {
        self.env = env;
        self
    }

    /// Set an idempotency key, only after checking [`SUBMISSION_KEY_CAPABILITY`].
    pub fn with_submission_key(mut self, submission_key: impl Into<String>) -> Self {
        self.submission_key = Some(submission_key.into());
        self
    }

    /// Caller-chosen idempotency key, if supplied.
    pub fn submission_key(&self) -> Option<&str> {
        self.submission_key.as_deref()
    }

    /// Resume after this sequence number; requires a key and the executor's
    /// [`SUBMISSION_KEY_CAPABILITY`] advertisement.
    pub fn with_resume_from_seq(mut self, resume_from_seq: u64) -> Self {
        self.resume_from_seq = Some(resume_from_seq);
        self
    }

    /// Exclusive replay cursor, or `None` to replay from the beginning.
    pub fn resume_from_seq(&self) -> Option<u64> {
        self.resume_from_seq
    }

    /// Ask for progress only after checking [`PROGRESS_CAPABILITY`].
    pub fn with_progress(mut self, progress: bool) -> Self {
        self.progress = progress;
        self
    }

    /// Whether display-only progress is requested.
    pub fn progress(&self) -> bool {
        self.progress
    }

    /// State job memory only after checking [`MEMORY_CAPABILITY`]. Decoding
    /// validates whole GiB from 1,024 MiB through [`MEMORY_MAX_MIB`].
    pub fn with_memory_mib(mut self, memory_mib: u64) -> Self {
        self.memory_mib = Some(memory_mib);
        self
    }

    /// Stated memory in MiB, or `None` for the runner's 2 GiB per vCPU default.
    pub fn memory_mib(&self) -> Option<u64> {
        self.memory_mib
    }

    /// Set the scheduling weight hint.
    pub fn with_weight_hint(mut self, weight_hint: u32) -> Self {
        self.weight_hint = Some(weight_hint);
        self
    }

    /// Set the command timeout in seconds.
    pub fn with_timeout(mut self, timeout: u64) -> Self {
        self.timeout = Some(timeout);
        self
    }

    /// Set the queue wait limit in seconds, including an explicit zero.
    pub fn with_queue_wait_limit_s(mut self, queue_wait_limit_s: u64) -> Self {
        self.queue_wait_limit_s = Some(queue_wait_limit_s);
        self
    }

    /// Set sibling repositories by their canonical absolute paths.
    pub fn with_siblings(mut self, siblings: Vec<String>) -> Self {
        self.siblings = siblings;
        self
    }

    /// Name ignored files only after checking [`NAMED_IGNORED_FILES_CAPABILITY`].
    pub fn with_ignored_files(mut self, ignored_files: Vec<String>) -> Self {
        self.ignored_files = ignored_files;
        self
    }

    /// Request network access; the runner must acknowledge what it granted. Use
    /// [`Network::Offline`] only after checking [`NETWORK_OFFLINE_CAPABILITY`].
    pub fn with_network(mut self, network: Network) -> Self {
        self.network = Some(network);
        self
    }

    /// Requested network access, or `None` when the request doesn't say, which
    /// is not the same as offline: see the field of the same name.
    pub fn network(&self) -> Option<&Network> {
        self.network.as_ref()
    }

    /// Request a platform; the runner must acknowledge the platform it uses.
    pub fn with_platform(mut self, platform: Platform) -> Self {
        self.platform = Some(platform);
        self
    }

    /// Requested execution platform, or `None` for the default Linux platform.
    pub fn platform(&self) -> Option<&Platform> {
        self.platform.as_ref()
    }

    /// Request files relative to `cwd` in a `return_result` stream record.
    pub fn with_return_paths(mut self, return_paths: Vec<String>) -> Self {
        self.return_paths = return_paths;
        self
    }

    /// Return the requested cwd-relative paths; an empty slice disables file collection.
    pub fn return_paths(&self) -> &[String] {
        &self.return_paths
    }

    /// Set the total returned-file byte cap. Without `return_chunked`, the
    /// runner must reject values above [`RETURN_MAX_BYTES_CAP`]. Send values
    /// above [`RETURN_CHUNKED_MAX_BYTES_CAP`] only with `return_chunked` to a
    /// runner advertising [`RETURN_LARGE_CAPABILITY`], up to that runner's
    /// limit and never above [`RETURN_LARGE_MAX_BYTES_CAP`].
    pub fn with_return_max_bytes(mut self, return_max_bytes: u64) -> Self {
        self.return_max_bytes = Some(return_max_bytes);
        self
    }

    /// Read the explicit total byte cap, or `None` for the default cap.
    pub fn return_max_bytes(&self) -> Option<u64> {
        self.return_max_bytes
    }

    /// Ask for chunked returned files. Only send `true` to a runner that
    /// advertises [`RETURN_CHUNKED_CAPABILITY`].
    pub fn with_return_chunked(mut self, return_chunked: bool) -> Self {
        self.return_chunked = return_chunked;
        self
    }

    /// Whether returned files are requested as chunks plus a manifest.
    pub fn return_chunked(&self) -> bool {
        self.return_chunked
    }
}

/// `workspace.prepare` parameters, without runner snapshot/transfer metadata.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[non_exhaustive]
pub struct PrepareRequest {
    pub workspace_key: String,
    pub repository_root: String,
    pub base_commit: String,
    #[serde(default)]
    pub siblings: Vec<String>,
}

impl PrepareRequest {
    /// Prepare the named workspace with no sibling repositories.
    pub fn new(
        workspace_key: impl Into<String>,
        repository_root: impl Into<String>,
        base_commit: impl Into<String>,
    ) -> Self {
        Self {
            workspace_key: workspace_key.into(),
            repository_root: repository_root.into(),
            base_commit: base_commit.into(),
            siblings: Vec::new(),
        }
    }

    /// Set sibling repositories by their canonical absolute paths.
    pub fn with_siblings(mut self, siblings: Vec<String>) -> Self {
        self.siblings = siblings;
        self
    }
}

/// Why the executor refused a command before starting it. Every reason,
/// including an unrecognised one, means the command did not start.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[non_exhaustive]
#[serde(from = "String", into = "String")]
pub enum RefusalReason {
    Unreachable,
    RunnerVersionMismatch,
    SnapshotFailed,
    WorkspaceKeyRejected,
    RunnerFull,
    /// Transient: the runner is draining and is not accepting new work.
    RunnerDraining,
    /// Transient: the runner needs disk space freed before accepting new work.
    RunnerDiskFull,
    QueueWaitExceeded,
    TransferInterrupted,
    TreeHashMismatch,
    BundleRejected,
    WorkspaceSetupFailed,
    /// Not transient: the runner does not support the requested network mode.
    /// The job was refused before start, without downgrading or upgrading access.
    NetworkUnsupported,
    /// The runner does not support the requested platform. The job was refused
    /// before start; `refusal_detail` carries the requested platform wire name.
    PlatformUnsupported,
    /// An admission that had not started was lost during runner recovery. The
    /// caller may resubmit fresh under its own time budget. The tag alone does
    /// not prove the job never started; that guarantee comes only from the
    /// refused-before-start contract.
    LostToRestart,
    /// The operation or its parameters are not permitted. The caller should
    /// correct or avoid the request rather than retry it unchanged.
    /// `refusal_detail` carries a specific human-only code, such as
    /// `prepare_unsupported` or `direct_timeout_refused`.
    RequestRejected,
    /// The executor could not authenticate the job to its runner: credentials
    /// were unavailable, a grant was refused, the agent or signing failed, or
    /// SSH configuration was invalid. The job's caller cannot fix this, and a
    /// retry is not expected to help. `refusal_detail` carries a safe human-only
    /// fault code, never credential material.
    RunnerAuthenticationFailed,
    /// Final refusal, sent only for a request with `submission_key`: no runner
    /// ever accepted the earlier submission and this resubmit was refused too.
    /// Nothing ran under the key; the caller may resubmit under a new key.
    SubmissionNeverAccepted,
    /// The runner is configured not to accept named ignored files.
    NamedIgnoredFilesDisabled,
    /// A named file failed validation: paths must be relative and inside the
    /// checkout, with no symlink or Windows reparse point in any component.
    /// Each file must be regular and ignored by Git, and its name must pass the
    /// [credential-name check](https://docs.rs/cortexkit-worktree-include/0.1.0/cortexkit_worktree_include/fn.is_credential_name.html).
    /// The list must fit [`IGNORED_FILES_MAX_COUNT`] and [`IGNORED_FILES_MAX_BYTES`].
    NamedIgnoredFileRejected,
    /// A refusal tag this version does not recognise. The refused command
    /// still did not start.
    Unknown(String),
}

impl From<String> for RefusalReason {
    fn from(reason: String) -> Self {
        match reason.as_str() {
            "unreachable" => Self::Unreachable,
            "runner_version_mismatch" => Self::RunnerVersionMismatch,
            "snapshot_failed" => Self::SnapshotFailed,
            "workspace_key_rejected" => Self::WorkspaceKeyRejected,
            "runner_full" => Self::RunnerFull,
            "runner_draining" => Self::RunnerDraining,
            "runner_disk_full" => Self::RunnerDiskFull,
            "queue_wait_exceeded" => Self::QueueWaitExceeded,
            "transfer_interrupted" => Self::TransferInterrupted,
            "tree_hash_mismatch" => Self::TreeHashMismatch,
            "bundle_rejected" => Self::BundleRejected,
            "workspace_setup_failed" => Self::WorkspaceSetupFailed,
            "network_unsupported" => Self::NetworkUnsupported,
            "platform_unsupported" => Self::PlatformUnsupported,
            "lost_to_restart" => Self::LostToRestart,
            "request_rejected" => Self::RequestRejected,
            "runner_authentication_failed" => Self::RunnerAuthenticationFailed,
            "submission_never_accepted" => Self::SubmissionNeverAccepted,
            "named_ignored_files_disabled" => Self::NamedIgnoredFilesDisabled,
            "named_ignored_file_rejected" => Self::NamedIgnoredFileRejected,
            _ => Self::Unknown(reason),
        }
    }
}

impl From<RefusalReason> for String {
    fn from(reason: RefusalReason) -> Self {
        match reason {
            RefusalReason::Unreachable => "unreachable".into(),
            RefusalReason::RunnerVersionMismatch => "runner_version_mismatch".into(),
            RefusalReason::SnapshotFailed => "snapshot_failed".into(),
            RefusalReason::WorkspaceKeyRejected => "workspace_key_rejected".into(),
            RefusalReason::RunnerFull => "runner_full".into(),
            RefusalReason::RunnerDraining => "runner_draining".into(),
            RefusalReason::RunnerDiskFull => "runner_disk_full".into(),
            RefusalReason::QueueWaitExceeded => "queue_wait_exceeded".into(),
            RefusalReason::TransferInterrupted => "transfer_interrupted".into(),
            RefusalReason::TreeHashMismatch => "tree_hash_mismatch".into(),
            RefusalReason::BundleRejected => "bundle_rejected".into(),
            RefusalReason::WorkspaceSetupFailed => "workspace_setup_failed".into(),
            RefusalReason::NetworkUnsupported => "network_unsupported".into(),
            RefusalReason::PlatformUnsupported => "platform_unsupported".into(),
            RefusalReason::LostToRestart => "lost_to_restart".into(),
            RefusalReason::RequestRejected => "request_rejected".into(),
            RefusalReason::RunnerAuthenticationFailed => "runner_authentication_failed".into(),
            RefusalReason::SubmissionNeverAccepted => "submission_never_accepted".into(),
            RefusalReason::NamedIgnoredFilesDisabled => "named_ignored_files_disabled".into(),
            RefusalReason::NamedIgnoredFileRejected => "named_ignored_file_rejected".into(),
            RefusalReason::Unknown(reason) => reason,
        }
    }
}

/// A command's terminal outcome. Only `refused_before_start` proves that the
/// submitted command did not start; expired or unknown history does not.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Outcome {
    Exit {
        code: i32,
    },
    /// The full unsigned 32-bit value reported by `GetExitCodeProcess`. Normal
    /// exits carry their status; crashes carry their NTSTATUS, not a signed
    /// Linux-style exit code. Use [`Self::ntstatus_failure`] to identify crashes.
    ///
    /// Older callers decode this tag as [`Outcome::Unknown`] and must grade it
    /// as `outcome_unknown`, never as proof that the command did not run.
    WindowsExit {
        code: u32,
    },
    Signal {
        signal: i32,
    },
    Cancelled,
    RefusedBeforeStart {
        reason: RefusalReason,
    },
    OutcomeUnknown,
    HistoryExpired,
    /// An unrecognised terminal outcome tag. Callers grade it exactly like
    /// `outcome_unknown`: never assume the command did not run, and never
    /// re-run it locally. Only the tag is retained; unknown fields are ignored.
    Unknown {
        kind: String,
    },
}

/// Known tags are decoded separately so a malformed known outcome cannot fall
/// through into the unknown-tag arm.
#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum KnownOutcome {
    Exit { code: i32 },
    WindowsExit { code: u32 },
    Signal { signal: i32 },
    Cancelled,
    RefusedBeforeStart { reason: RefusalReason },
    OutcomeUnknown,
    HistoryExpired,
}

#[derive(Deserialize)]
struct OutcomeTag {
    #[serde(rename = "type")]
    kind: String,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum OutcomeInput {
    Known(KnownOutcome),
    Tag(OutcomeTag),
}

impl Serialize for Outcome {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let known = match self {
            Self::Exit { code } => KnownOutcome::Exit { code: *code },
            Self::WindowsExit { code } => KnownOutcome::WindowsExit { code: *code },
            Self::Signal { signal } => KnownOutcome::Signal { signal: *signal },
            Self::Cancelled => KnownOutcome::Cancelled,
            Self::RefusedBeforeStart { reason } => KnownOutcome::RefusedBeforeStart {
                reason: reason.clone(),
            },
            Self::OutcomeUnknown => KnownOutcome::OutcomeUnknown,
            Self::HistoryExpired => KnownOutcome::HistoryExpired,
            Self::Unknown { kind } => {
                use serde::ser::SerializeMap;
                let mut map = serializer.serialize_map(Some(1))?;
                map.serialize_entry("type", kind)?;
                return map.end();
            }
        };
        known.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Outcome {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let known = match OutcomeInput::deserialize(deserializer)? {
            OutcomeInput::Known(known) => known,
            OutcomeInput::Tag(OutcomeTag { kind }) => {
                if matches!(
                    kind.as_str(),
                    "exit"
                        | "windows_exit"
                        | "signal"
                        | "cancelled"
                        | "refused_before_start"
                        | "outcome_unknown"
                        | "history_expired"
                ) {
                    return Err(serde::de::Error::custom(format!(
                        "malformed fields for known outcome tag {kind}"
                    )));
                }
                return Ok(Self::Unknown { kind });
            }
        };
        Ok(match known {
            KnownOutcome::Exit { code } => Self::Exit { code },
            KnownOutcome::WindowsExit { code } => Self::WindowsExit { code },
            KnownOutcome::Signal { signal } => Self::Signal { signal },
            KnownOutcome::Cancelled => Self::Cancelled,
            KnownOutcome::RefusedBeforeStart { reason } => Self::RefusedBeforeStart { reason },
            KnownOutcome::OutcomeUnknown => Self::OutcomeUnknown,
            KnownOutcome::HistoryExpired => Self::HistoryExpired,
        })
    }
}

impl Outcome {
    /// Whether this Windows exit code is an NTSTATUS failure.
    ///
    /// Callers should display such codes in hexadecimal as a crash, rather
    /// than as an ordinary process exit status. Other outcome variants return
    /// `false`.
    pub fn ntstatus_failure(&self) -> bool {
        matches!(self, Self::WindowsExit { code } if code & 0xC000_0000 == 0xC000_0000)
    }
}

/// Why the executor killed a running command.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[non_exhaustive]
#[serde(from = "String", into = "String")]
pub enum Killed {
    Deadline,
    Cancel,
    /// The command was killed for a reason this version does not recognise.
    Unknown(String),
}

impl From<String> for Killed {
    fn from(reason: String) -> Self {
        match reason.as_str() {
            "deadline" => Self::Deadline,
            "cancel" => Self::Cancel,
            _ => Self::Unknown(reason),
        }
    }
}

impl From<Killed> for String {
    fn from(reason: Killed) -> Self {
        match reason {
            Killed::Deadline => "deadline".into(),
            Killed::Cancel => "cancel".into(),
            Killed::Unknown(reason) => reason,
        }
    }
}

/// Execution location; `None` is the wire string `"none"`, not a JSON null.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[non_exhaustive]
#[serde(from = "String", into = "String")]
pub enum Ran {
    Remote,
    None,
    /// An execution location this version does not recognise. Never treat it as
    /// `None`: the command may have run. Grade it like `outcome_unknown` for
    /// re-run decisions; never re-run it locally.
    Unknown(String),
}

impl From<String> for Ran {
    fn from(location: String) -> Self {
        match location.as_str() {
            "remote" => Self::Remote,
            "none" => Self::None,
            _ => Self::Unknown(location),
        }
    }
}

impl From<Ran> for String {
    fn from(location: Ran) -> Self {
        match location {
            Ran::Remote => "remote".into(),
            Ran::None => "none".into(),
            Ran::Unknown(location) => location,
        }
    }
}

/// Server-side Git state before and after a command; it is not copied back.
///
/// A reporting producer sends this even when the values are unchanged. Use
/// [`Self::changed`] to distinguish a reported change from a reported no-change.
/// Construct with [`Self::new`] and fill the available IDs with `with_*` setters.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[non_exhaustive]
pub struct GitStateChange {
    /// Commit ID before execution, or `None` for an unborn HEAD.
    pub head_before: Option<String>,
    /// Commit ID after execution, or `None` for an unborn HEAD.
    pub head_after: Option<String>,
    /// Symbolic ref before execution, or `None` when detached.
    pub ref_before: Option<String>,
    /// Symbolic ref after execution, or `None` when detached.
    pub ref_after: Option<String>,
    /// Index tree ID before execution, or `None` if no tree is available.
    pub index_tree_before: Option<String>,
    /// Index tree ID after execution, or `None` if no tree is available.
    pub index_tree_after: Option<String>,
    pub stash_count_before: u32,
    pub stash_count_after: u32,
}

impl GitStateChange {
    /// Record stash counts with unavailable commit, ref and index tree IDs.
    pub fn new(stash_count_before: u32, stash_count_after: u32) -> Self {
        Self {
            head_before: None,
            head_after: None,
            ref_before: None,
            ref_after: None,
            index_tree_before: None,
            index_tree_after: None,
            stash_count_before,
            stash_count_after,
        }
    }

    /// Record the commit ID before execution.
    pub fn with_head_before(mut self, head_before: impl Into<String>) -> Self {
        self.head_before = Some(head_before.into());
        self
    }

    /// Record the commit ID after execution.
    pub fn with_head_after(mut self, head_after: impl Into<String>) -> Self {
        self.head_after = Some(head_after.into());
        self
    }

    /// Record the symbolic ref before execution; leave unset when detached.
    pub fn with_ref_before(mut self, ref_before: impl Into<String>) -> Self {
        self.ref_before = Some(ref_before.into());
        self
    }

    /// Record the symbolic ref after execution; leave unset when detached.
    pub fn with_ref_after(mut self, ref_after: impl Into<String>) -> Self {
        self.ref_after = Some(ref_after.into());
        self
    }

    /// Record the index tree ID before execution.
    pub fn with_index_tree_before(mut self, index_tree_before: impl Into<String>) -> Self {
        self.index_tree_before = Some(index_tree_before.into());
        self
    }

    /// Record the index tree ID after execution.
    pub fn with_index_tree_after(mut self, index_tree_after: impl Into<String>) -> Self {
        self.index_tree_after = Some(index_tree_after.into());
        self
    }

    /// Whether any reported before/after pair differs, including availability.
    pub fn changed(&self) -> bool {
        self.head_before != self.head_after
            || self.ref_before != self.ref_after
            || self.index_tree_before != self.index_tree_after
            || self.stash_count_before != self.stash_count_after
    }
}

/// New untracked, non-ignored paths on the server, not copied back.
///
/// Producers should cap `paths` at 100 entries and set `truncated` when more
/// paths exist. The runner enforces the cap; this type does not. An empty list
/// with `truncated: false` reports that no new untracked paths were found.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[non_exhaustive]
pub struct UntrackedFiles {
    pub paths: Vec<String>,
    /// Whether the list omits additional new untracked paths.
    pub truncated: bool,
}

impl UntrackedFiles {
    /// Record a complete list of new untracked paths, including an empty list.
    pub fn new(paths: Vec<String>) -> Self {
        Self {
            paths,
            truncated: false,
        }
    }

    /// Indicate that additional paths were omitted by the producer's cap.
    pub fn with_truncated(mut self, truncated: bool) -> Self {
        self.truncated = truncated;
        self
    }
}

/// Server writes under ignored paths outside `target/`, `node_modules/`, and
/// `dist/`; these writes are not copied back.
///
/// `count` is the total, not the sample length. Producers should cap
/// `sample_paths` at 20 entries without capping `count`. The runner enforces the
/// cap and build-directory exclusions; this type does not. A zero count and
/// empty sample report that no such writes were found.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[non_exhaustive]
pub struct IgnoredWrites {
    pub count: u64,
    pub sample_paths: Vec<String>,
}

impl IgnoredWrites {
    /// Record the total number of ignored writes with an empty sample.
    pub fn new(count: u64) -> Self {
        Self {
            count,
            sample_paths: Vec::new(),
        }
    }

    /// Record a sample of ignored paths; the producer caps its length (see the type's doc).
    pub fn with_sample_paths(mut self, sample_paths: Vec<String>) -> Self {
        self.sample_paths = sample_paths;
        self
    }
}

/// Maximum UTF-8 byte length producers may send in a refusal detail.
///
/// Producers must never include secrets, tokens or credential material. This is
/// a producer obligation, not a decoder limit: longer received details are kept
/// intact, without truncation or rejection.
pub const REFUSAL_DETAIL_MAX_BYTES: usize = 1024;
/// Maximum requested returned-file bytes, also used when `return_max_bytes` is
/// absent. Applies to requests without `return_chunked`.
pub const RETURN_MAX_BYTES_CAP: u64 = 262_144;
/// Capability a runner advertises when it supports `RunRequest.return_chunked`.
pub const RETURN_CHUNKED_CAPABILITY: &str = "exec-remote-return/v2";
/// Capability for explicit chunked return caps above 10 MiB, up to the runner's
/// own limit. Advertising it implies [`RETURN_CHUNKED_CAPABILITY`] support and
/// never raises the default cap.
pub const RETURN_LARGE_CAPABILITY: &str = "exec-remote-return/v3";
/// Hard ceiling for an explicit chunked return cap on a runner advertising
/// [`RETURN_LARGE_CAPABILITY`]. This is not a default.
pub const RETURN_LARGE_MAX_BYTES_CAP: u64 = 134_217_728;
/// Capability an executor advertises for idempotent keyed submissions. A caller
/// sends `RunRequest.submission_key` or `RunRequest.resume_from_seq` only after
/// checking this advertisement: older executors silently ignore those fields.
pub const SUBMISSION_KEY_CAPABILITY: &str = "exec-remote-submission-key/v1";
/// Capability a runner advertises when it can send opt-in progress before
/// acceptance. A caller sends `RunRequest.progress: true` only after checking it.
pub const PROGRESS_CAPABILITY: &str = "exec-remote-progress/v1";
/// Capability a runner advertises for stated job memory. A caller sends
/// `RunRequest.memory_mib` only after checking this advertisement.
pub const MEMORY_CAPABILITY: &str = "exec-remote-memory/v1";
/// Hard ceiling for stated job memory in MiB (256 GiB), not a default.
pub const MEMORY_MAX_MIB: u64 = 262_144;
/// Capability a runner advertises when it accepts [`RunRequest::ignored_files`].
pub const NAMED_IGNORED_FILES_CAPABILITY: &str = "named_ignored_files";

/// The caller's Remote Builds understands [`Network::Offline`]. It declares this
/// always, whatever its settings say. Ask for an offline job only after checking
/// it: an older Remote Builds refuses such a job before it starts.
pub const NETWORK_OFFLINE_CAPABILITY: &str = "exec-remote-offline/v1";
/// Maximum number of named ignored files per run.
pub const IGNORED_FILES_MAX_COUNT: usize = 64;
/// Maximum total bytes of named ignored files per run.
pub const IGNORED_FILES_MAX_BYTES: u64 = 16 * 1024 * 1024;
/// Maximum requested returned-file bytes on a v2-only runner, and the default
/// when `return_max_bytes` is absent from any `return_chunked` request, even v3.
pub const RETURN_CHUNKED_MAX_BYTES_CAP: u64 = 10_485_760;
/// Maximum decoded bytes in one `return_chunk` record. Every chunk carries at
/// least one byte.
pub const RETURN_CHUNK_MAX_BYTES: usize = 524_288;

/// JSON `detail` for an `invalid_params` error refusing a returned-file cap.
///
/// This is a submit-call error before job acceptance, not a terminal record or
/// a human-readable `refusal_detail`. Older error details may omit `max_bytes`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[non_exhaustive]
pub struct ReturnCapRefusal {
    field: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    max_bytes: Option<u64>,
}

impl ReturnCapRefusal {
    /// Name the cap field and the largest value accepted for this request mode.
    pub fn new(max_bytes: u64) -> Self {
        Self {
            field: "return_max_bytes".into(),
            max_bytes: Some(max_bytes),
        }
    }

    /// The request field named by the error, normally `return_max_bytes`.
    pub fn field(&self) -> &str {
        &self.field
    }

    /// The runner's accepted maximum, or `None` when an older runner omitted it.
    pub fn max_bytes(&self) -> Option<u64> {
        self.max_bytes
    }
}

/// Check a returned-file cap before accepting or starting a job, without IO.
///
/// A v2-only runner passes [`RETURN_CHUNKED_MAX_BYTES_CAP`] as `runner_max`.
/// A v3 runner passes its own limit; the contract ceiling still applies. The
/// runner must support chunked returns when requested; capability negotiation
/// belongs to the caller and runner, not this helper.
///
/// Defaults remain 10 MiB chunked and 256 KiB otherwise. Neither an explicit cap
/// nor a default is clamped to fit a lower runner limit. Put a returned refusal
/// in the submit call's `invalid_params` error `detail`, never a job terminal.
pub fn check_return_cap(request: &RunRequest, runner_max: u64) -> Result<u64, ReturnCapRefusal> {
    let (default, ceiling) = if request.return_chunked {
        (RETURN_CHUNKED_MAX_BYTES_CAP, RETURN_LARGE_MAX_BYTES_CAP)
    } else {
        (RETURN_MAX_BYTES_CAP, RETURN_MAX_BYTES_CAP)
    };
    let max_bytes = runner_max.min(ceiling);
    let requested = request.return_max_bytes.unwrap_or(default);
    if requested > max_bytes {
        Err(ReturnCapRefusal::new(max_bytes))
    } else {
        Ok(requested)
    }
}

/// JSON `detail` for an `invalid_params` error refusing stated job memory.
/// This submit-call error has no job ID; no job has been accepted or started.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[non_exhaustive]
pub struct MemoryCapRefusal {
    field: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    max_mib: Option<u64>,
}

impl MemoryCapRefusal {
    /// Name the memory field and the runner's largest accepted value in MiB.
    pub fn new(max_mib: u64) -> Self {
        Self {
            field: "memory_mib".into(),
            max_mib: Some(max_mib),
        }
    }

    /// The request field named by the error, normally `memory_mib`.
    pub fn field(&self) -> &str {
        &self.field
    }

    /// The runner's accepted maximum in MiB, or `None` if it was not reported.
    pub fn max_mib(&self) -> Option<u64> {
        self.max_mib
    }
}

/// Check stated memory against the runner's limit before accepting a job.
/// The contract ceiling applies even if `runner_max` is higher. Never clamp a
/// request: put a refusal in the submit call's `invalid_params` error `detail`.
/// Request syntax is checked on decode, as for `submission_key`.
///
/// `None` stays absent: the runner, not this crate, computes and applies its
/// default of 2 GiB per vCPU. Capability negotiation also belongs to the caller
/// and runner.
pub fn check_memory_cap(
    request: &RunRequest,
    runner_max: u64,
) -> Result<Option<u64>, MemoryCapRefusal> {
    let max_mib = runner_max.min(MEMORY_MAX_MIB);
    if request.memory_mib.is_some_and(|memory| memory > max_mib) {
        Err(MemoryCapRefusal::new(max_mib))
    } else {
        Ok(request.memory_mib)
    }
}

/// The job hit its own memory cap, including a burst account's burst cap.
pub const OOM_KILL_CAUSE_JOB_LIMIT: &str = "job_limit";
/// The host ran short and stopped the job furthest over its stated memory.
pub const OOM_KILL_CAUSE_HOST_PRESSURE: &str = "host_pressure";
/// The host or VM kernel killed the job outside the runner's memory cap.
pub const OOM_KILL_CAUSE_HOST_OOM: &str = "host_oom";

/// Memory-kill metadata, reported only when a job was killed for memory.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[non_exhaustive]
pub struct OomKill {
    /// Open cause string. Unknown causes are retained verbatim on decode.
    pub cause: String,
}

impl OomKill {
    /// Record a memory-kill cause, including causes not yet named by this crate.
    pub fn new(cause: impl Into<String>) -> Self {
        Self {
            cause: cause.into(),
        }
    }

    /// Read the cause without discarding an unrecognised value.
    pub fn cause(&self) -> &str {
        &self.cause
    }
}

/// Host or pool that ran a hosted job and its optional billing measurement.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[non_exhaustive]
pub struct HostedUsage {
    /// Host or pool identifier, such as `ovh-1` or `boat:<sandbox_id>`.
    pub placement: String,
    /// Billed virtual-CPU milliseconds, absent while billing is pending.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub billed_vcpu_ms: Option<u64>,
}

impl HostedUsage {
    /// Hosted placement with billing still pending.
    pub fn new(placement: impl Into<String>) -> Self {
        Self {
            placement: placement.into(),
            billed_vcpu_ms: None,
        }
    }

    /// Set the final billed virtual-CPU duration.
    pub fn with_billed_vcpu_ms(mut self, billed_vcpu_ms: u64) -> Self {
        self.billed_vcpu_ms = Some(billed_vcpu_ms);
        self
    }

    /// Read the host or pool placement.
    pub fn placement(&self) -> &str {
        &self.placement
    }

    /// Read billed virtual-CPU milliseconds, if billing has completed.
    pub fn billed_vcpu_ms(&self) -> Option<u64> {
        self.billed_vcpu_ms
    }
}

/// The last record on an `exec.run` or `exec.attach` reply stream.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[non_exhaustive]
pub struct TerminalRecord {
    pub job_id: Uuid,
    pub outcome: Outcome,
    /// Human-readable refusal explanation for quoting verbatim, never parsing.
    /// Producers must keep it within [`REFUSAL_DETAIL_MAX_BYTES`] UTF-8 bytes and
    /// exclude secrets, tokens and credential material. Decoders preserve longer
    /// received values. `None` means no detail was reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refusal_detail: Option<String>,
    /// Millisecond hint that a refusal is transient. Ignore this field unless
    /// `outcome` is [`Outcome::RefusedBeforeStart`]; wait at most the smaller of
    /// this hint and the caller's remaining budget before retrying. `None` means
    /// no retry hint was reported, not proof that a refusal is permanent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_after_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub killed: Option<Killed>,
    /// True only when the producer has proof that no process of the job remains:
    /// the unit was confirmed exited, or a real exit status was read. False is
    /// omitted on the wire and means the same as an absent field: execution has
    /// not been proven to have ended, so the job may still be running. This says
    /// nothing about the exit code or success.
    #[serde(default, skip_serializing_if = "is_false")]
    pub execution_ended: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pipestatus: Option<Vec<i32>>,
    pub wall_ms: u64,
    pub queue_wait_ms: u64,
    pub bundle_bytes: u64,
    /// Null only for expired history; refusal and pre-dispatch cancellation use
    /// `Some(Ran::None)`. Always emitted, even when null.
    pub ran: Option<Ran>,
    /// Null before hashing or for expired history. Always emitted.
    pub tree_hash: Option<String>,
    /// Null unless the command ran remotely. An empty array means no changes,
    /// not unavailable history. Remote writes are never copied back.
    pub workspace_changes: Option<Vec<String>>,
    /// Server-side Git state, not copied back. `None` means not reported, never
    /// no change. A reporting runner sends `Some` even for unchanged values;
    /// consumers can use [`GitStateChange::changed`] to check for differences.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_state_changed: Option<GitStateChange>,
    /// New untracked, non-ignored server paths, not copied back. `None` means not
    /// reported, never no change; a reporting runner sends an empty report when
    /// no paths were found. See [`UntrackedFiles`] for the recommended cap.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub untracked_files: Option<UntrackedFiles>,
    /// Ignored server writes outside known build directories, not copied back.
    /// `None` means not reported, never no change; a reporting runner sends a
    /// zero-count, empty-sample report when none were found. See [`IgnoredWrites`]
    /// for the recommended sample cap and build-directory exclusions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ignored_writes: Option<IgnoredWrites>,
    /// Hosted placement and billing. Build-server jobs do not report this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hosted: Option<HostedUsage>,
    /// Memory the job ran with in MiB: the stated value or the runner's default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_stated_mib: Option<u64>,
    /// Peak working memory in MiB, excluding file cache.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_peak_working_mib: Option<u64>,
    /// Seconds above stated memory, possible only on burst accounts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_over_s: Option<u64>,
    /// Present only when the job was killed for memory; independent of hosting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oom_kill: Option<OomKill>,
    /// The runner's report on source-write protection for this job: whether
    /// it made the files Git tracks in the job's source tree read-only while
    /// the command ran. Untracked and ignored files are not covered. `Some(true)`:
    /// protection was on for this job. `Some(false)`: it was not on, for
    /// example because the runner has none on that platform. `None`: not
    /// reported. A runner that supports the report sends it for every job that
    /// ran; refused-before-start records and expired history omit it. The
    /// runner, not this type, applies the protection, and the report gives
    /// context for a failed write without proving its cause.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_read_only: Option<bool>,
    /// The highest `seq` of any sequenced record the job emitted on its stream
    /// before terminal: `started`, `output`, `return_result`, `return_chunk`,
    /// `return_manifest`, and any unknown or future record carrying `seq`.
    /// No numbering base is promised.
    ///
    /// A producer that reports `last_seq` sets it on every terminal of a job
    /// that emitted at least one sequenced record. It omits the field only when
    /// it does not know, or the job emitted none (the job never started and the
    /// terminal carries `ran: none`). `None` means unknown, or never started,
    /// never "ran with no output".
    ///
    /// With `Some(n)`, a reader that received every record with seq up to `n`
    /// has the whole stream. Records below an output chunk's
    /// `truncated_before_seq` were dropped by retention: known truncation, not
    /// a gap. Apart from that known truncation, a reader whose highest received
    /// seq is below `n` has missed records.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seq: Option<u64>,
}

impl TerminalRecord {
    /// Construct a terminal record with unavailable execution metadata.
    /// Executors must fill availability fields according to the outcome before
    /// sending it; these wire types do not enforce execution policy.
    pub fn new(
        job_id: Uuid,
        outcome: Outcome,
        wall_ms: u64,
        queue_wait_ms: u64,
        bundle_bytes: u64,
    ) -> Self {
        Self {
            job_id,
            outcome,
            refusal_detail: None,
            retry_after_ms: None,
            killed: None,
            execution_ended: false,
            pipestatus: None,
            wall_ms,
            queue_wait_ms,
            bundle_bytes,
            ran: None,
            tree_hash: None,
            workspace_changes: None,
            git_state_changed: None,
            untracked_files: None,
            ignored_writes: None,
            hosted: None,
            memory_stated_mib: None,
            memory_peak_working_mib: None,
            memory_over_s: None,
            oom_kill: None,
            source_read_only: None,
            last_seq: None,
        }
    }

    /// Set a verbatim refusal explanation. The producer must obey
    /// [`REFUSAL_DETAIL_MAX_BYTES`] and exclude secrets and credential material;
    /// this setter does not validate or truncate the detail.
    pub fn with_refusal_detail(mut self, refusal_detail: impl Into<String>) -> Self {
        self.refusal_detail = Some(refusal_detail.into());
        self
    }

    /// Read the verbatim refusal explanation, if reported.
    pub fn refusal_detail(&self) -> Option<&str> {
        self.refusal_detail.as_deref()
    }

    /// Set a transient-refusal retry hint in milliseconds. Callers must ignore
    /// it for other outcomes and cap their wait at their remaining budget.
    pub fn with_retry_after_ms(mut self, retry_after_ms: u64) -> Self {
        self.retry_after_ms = Some(retry_after_ms);
        self
    }

    /// Read the retry hint, if reported. This does not check the outcome or cap
    /// the hint to the caller's remaining budget.
    pub fn retry_after_ms(&self) -> Option<u64> {
        self.retry_after_ms
    }

    /// Record why a command was killed.
    pub fn with_killed(mut self, killed: Killed) -> Self {
        self.killed = Some(killed);
        self
    }

    /// Record proof that no process of the job remains.
    pub fn with_execution_ended(mut self) -> Self {
        self.execution_ended = true;
        self
    }

    /// Read whether the producer has proved that no process of the job remains.
    pub fn execution_ended(&self) -> bool {
        self.execution_ended
    }

    /// Record the pipeline exit statuses.
    pub fn with_pipestatus(mut self, pipestatus: Vec<i32>) -> Self {
        self.pipestatus = Some(pipestatus);
        self
    }

    /// Set known execution location (including the explicit before-start none).
    pub fn with_ran(mut self, ran: Ran) -> Self {
        self.ran = Some(ran);
        self
    }

    /// Record the snapshot tree hash.
    pub fn with_tree_hash(mut self, tree_hash: impl Into<String>) -> Self {
        self.tree_hash = Some(tree_hash.into());
        self
    }

    /// Record changed paths from remote execution, including an empty list.
    pub fn with_workspace_changes(mut self, workspace_changes: Vec<String>) -> Self {
        self.workspace_changes = Some(workspace_changes);
        self
    }

    /// Report server-side Git state, including unchanged before/after values.
    pub fn with_git_state_changed(mut self, git_state_changed: GitStateChange) -> Self {
        self.git_state_changed = Some(git_state_changed);
        self
    }

    /// Report new untracked server paths, including an empty report.
    pub fn with_untracked_files(mut self, untracked_files: UntrackedFiles) -> Self {
        self.untracked_files = Some(untracked_files);
        self
    }

    /// Report ignored server writes, including a zero-count report.
    pub fn with_ignored_writes(mut self, ignored_writes: IgnoredWrites) -> Self {
        self.ignored_writes = Some(ignored_writes);
        self
    }

    /// Report hosted placement and billing, if available.
    pub fn with_hosted(mut self, hosted: HostedUsage) -> Self {
        self.hosted = Some(hosted);
        self
    }

    /// Read hosted placement and billing, when reported.
    pub fn hosted(&self) -> Option<&HostedUsage> {
        self.hosted.as_ref()
    }

    /// Report the memory the job ran with, whether stated or defaulted.
    pub fn with_memory_stated_mib(mut self, memory_stated_mib: u64) -> Self {
        self.memory_stated_mib = Some(memory_stated_mib);
        self
    }

    /// Read the job's stated or defaulted memory in MiB, if reported.
    pub fn memory_stated_mib(&self) -> Option<u64> {
        self.memory_stated_mib
    }

    /// Report peak working memory in MiB, excluding file cache.
    pub fn with_memory_peak_working_mib(mut self, memory_peak_working_mib: u64) -> Self {
        self.memory_peak_working_mib = Some(memory_peak_working_mib);
        self
    }

    /// Read peak working memory in MiB, if reported.
    pub fn memory_peak_working_mib(&self) -> Option<u64> {
        self.memory_peak_working_mib
    }

    /// Report seconds spent above stated memory on a burst account.
    pub fn with_memory_over_s(mut self, memory_over_s: u64) -> Self {
        self.memory_over_s = Some(memory_over_s);
        self
    }

    /// Read seconds above stated memory, if reported.
    pub fn memory_over_s(&self) -> Option<u64> {
        self.memory_over_s
    }

    /// Report a memory kill, without changing the command's exit outcome.
    pub fn with_oom_kill(mut self, oom_kill: OomKill) -> Self {
        self.oom_kill = Some(oom_kill);
        self
    }

    /// Read memory-kill metadata, if reported.
    pub fn oom_kill(&self) -> Option<&OomKill> {
        self.oom_kill.as_ref()
    }

    /// Report whether source-write protection was on for this job; see
    /// [`TerminalRecord::source_read_only`] for the files covered.
    pub fn with_source_read_only(mut self, source_read_only: bool) -> Self {
        self.source_read_only = Some(source_read_only);
        self
    }

    /// Read the runner's source-write-protection report, if present; see the
    /// field of the same name for the files covered.
    pub fn source_read_only(&self) -> Option<bool> {
        self.source_read_only
    }

    /// Report the highest sequence number emitted before terminal; see
    /// [`TerminalRecord::last_seq`] for the producer and reader rules.
    pub fn with_last_seq(mut self, last_seq: u64) -> Self {
        self.last_seq = Some(last_seq);
        self
    }

    /// Read the highest sequence number emitted before terminal, if known.
    pub fn last_seq(&self) -> Option<u64> {
        self.last_seq
    }
}

/// The output file descriptor a chunk came from.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[non_exhaustive]
#[serde(from = "String", into = "String")]
pub enum OutputStream {
    Stdout,
    Stderr,
    /// Only the stream label is unrecognised. Callers still deliver the chunk's
    /// bytes and sequence number.
    Unknown(String),
}

impl From<String> for OutputStream {
    fn from(stream: String) -> Self {
        match stream.as_str() {
            "stdout" => Self::Stdout,
            "stderr" => Self::Stderr,
            _ => Self::Unknown(stream),
        }
    }
}

impl From<OutputStream> for String {
    fn from(stream: OutputStream) -> Self {
        match stream {
            OutputStream::Stdout => "stdout".into(),
            OutputStream::Stderr => "stderr".into(),
            OutputStream::Unknown(stream) => stream,
        }
    }
}

/// A raw output chunk with its replay sequence number.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[non_exhaustive]
pub struct Output {
    pub seq: u64,
    pub stream: OutputStream,
    pub bytes: BytePayload,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub truncated_before_seq: Option<u64>,
}

impl Output {
    /// An output chunk with no replay truncation notice.
    pub fn new(seq: u64, stream: OutputStream, bytes: BytePayload) -> Self {
        Self {
            seq,
            stream,
            bytes,
            truncated_before_seq: None,
        }
    }

    /// Indicate the oldest sequence retained for replay.
    pub fn with_truncated_before_seq(mut self, truncated_before_seq: u64) -> Self {
        self.truncated_before_seq = Some(truncated_before_seq);
        self
    }
}

/// A file returned from the job's cwd, with decoded bytes and their SHA-256.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[non_exhaustive]
pub struct ReturnedFile {
    /// Path relative to the request's `cwd`.
    pub path: String,
    /// Lowercase hexadecimal SHA-256 of `data`.
    pub sha256: String,
    /// File bytes, encoded as standard padded base64 on the wire.
    pub data: BytePayload,
    /// Whether any execute bit was set on the runner; `None` means unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub executable: Option<bool>,
}

impl ReturnedFile {
    /// Create a returned file from its cwd-relative path, digest, and bytes.
    pub fn new(path: impl Into<String>, sha256: impl Into<String>, data: BytePayload) -> Self {
        Self {
            path: path.into(),
            sha256: sha256.into(),
            data,
            executable: None,
        }
    }

    /// Record whether any execute bit was set on the runner.
    pub fn with_executable(mut self, executable: bool) -> Self {
        self.executable = Some(executable);
        self
    }

    /// Read the cwd-relative path.
    pub fn path(&self) -> &str {
        &self.path
    }

    /// Read the file digest.
    pub fn sha256(&self) -> &str {
        &self.sha256
    }

    /// Read the decoded file bytes.
    pub fn data(&self) -> &[u8] {
        &self.data.0
    }

    /// Read the reported executable bit, or `None` if unknown.
    pub fn executable(&self) -> Option<bool> {
        self.executable
    }
}

/// Choose the Unix creation mode for a returned file, before applying the umask.
///
/// `None` leaves the caller's existing behavior unchanged. Even with a true
/// flag, keep files under `.git` (including ASCII case variants) non-executable
/// so a returned file cannot become an executable Git hook by setting the flag.
/// This only checks the supplied path components; callers still check confinement.
pub fn returned_file_mode(executable: Option<bool>, relative_path: &Path) -> Option<u32> {
    let executable = executable?;
    let in_git = relative_path.components().any(|component| {
        matches!(component, Component::Normal(name) if name.as_encoded_bytes().eq_ignore_ascii_case(b".git"))
    });
    Some(if executable && !in_git { 0o777 } else { 0o666 })
}

/// Why requested files could not be returned. Unknown strings remain readable.
///
/// In chunked mode (`RunRequest.return_chunked`) each cause describes one path
/// in a [`ReturnManifestEntry`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[non_exhaustive]
#[serde(from = "String", into = "String")]
pub enum ReturnPathsFailureCause {
    /// The file would take the total past the cap. In chunked mode this is
    /// decided before any of the file's bytes are sent.
    OverCap,
    /// No such path.
    Missing,
    /// The path, or a symlink it resolves through, leads outside the job root.
    Escape,
    /// The path is not a regular file.
    NotRegular,
    /// The `return_result` record would exceed the runner's record size limit.
    /// Does not occur in chunked mode.
    FrameLimit,
    /// Chunked mode only: reading failed, or the file's bytes changed while it
    /// was read. Chunks may already have been sent for the path; the caller
    /// discards them. It is the only known cause that may follow chunks; a
    /// cause this version does not recognise may also follow them.
    ReadError,
    /// Chunked mode only: a replay after the runner stopped keeping the job's
    /// returned bytes. The entry keeps the file's original size.
    Expired,
    /// A cause this version does not recognise.
    Unknown(String),
}

impl From<String> for ReturnPathsFailureCause {
    fn from(cause: String) -> Self {
        match cause.as_str() {
            "over_cap" => Self::OverCap,
            "missing" => Self::Missing,
            "escape" => Self::Escape,
            "not_regular" => Self::NotRegular,
            "frame_limit" => Self::FrameLimit,
            "read_error" => Self::ReadError,
            "expired" => Self::Expired,
            _ => Self::Unknown(cause),
        }
    }
}

impl From<ReturnPathsFailureCause> for String {
    fn from(cause: ReturnPathsFailureCause) -> Self {
        match cause {
            ReturnPathsFailureCause::OverCap => "over_cap".into(),
            ReturnPathsFailureCause::Missing => "missing".into(),
            ReturnPathsFailureCause::Escape => "escape".into(),
            ReturnPathsFailureCause::NotRegular => "not_regular".into(),
            ReturnPathsFailureCause::FrameLimit => "frame_limit".into(),
            ReturnPathsFailureCause::ReadError => "read_error".into(),
            ReturnPathsFailureCause::Expired => "expired".into(),
            ReturnPathsFailureCause::Unknown(cause) => cause,
        }
    }
}

/// A failed attempt to collect the requested cwd-relative files.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[non_exhaustive]
pub struct ReturnPathsFailed {
    pub measured_bytes: u64,
    pub cap_bytes: u64,
    pub cause: ReturnPathsFailureCause,
}

impl ReturnPathsFailed {
    /// Describe a collection failure with its measured byte total, cap, and cause.
    pub fn new(measured_bytes: u64, cap_bytes: u64, cause: ReturnPathsFailureCause) -> Self {
        Self {
            measured_bytes,
            cap_bytes,
            cause,
        }
    }

    /// Read the measured byte total.
    pub fn measured_bytes(&self) -> u64 {
        self.measured_bytes
    }

    /// Read the effective total cap.
    pub fn cap_bytes(&self) -> u64 {
        self.cap_bytes
    }

    /// Read the open-ended collection failure cause.
    pub fn cause(&self) -> &ReturnPathsFailureCause {
        &self.cause
    }
}

/// Result of collecting requested files, emitted before the terminal record.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[non_exhaustive]
pub struct ReturnResult {
    pub job_id: Uuid,
    pub seq: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub returned_files: Option<Vec<ReturnedFile>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub return_paths_failed: Option<ReturnPathsFailed>,
}

#[derive(Deserialize)]
struct ReturnResultInput {
    job_id: Uuid,
    seq: u64,
    #[serde(default)]
    returned_files: Option<Vec<ReturnedFile>>,
    #[serde(default)]
    return_paths_failed: Option<ReturnPathsFailed>,
}

impl<'de> Deserialize<'de> for ReturnResult {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let input = ReturnResultInput::deserialize(deserializer)?;
        match (input.returned_files, input.return_paths_failed) {
            (Some(returned_files), None) => Ok(Self {
                job_id: input.job_id,
                seq: input.seq,
                returned_files: Some(returned_files),
                return_paths_failed: None,
            }),
            (None, Some(return_paths_failed)) => Ok(Self {
                job_id: input.job_id,
                seq: input.seq,
                returned_files: None,
                return_paths_failed: Some(return_paths_failed),
            }),
            _ => Err(serde::de::Error::custom(
                "return_result must contain exactly one of returned_files or return_paths_failed",
            )),
        }
    }
}

impl ReturnResult {
    /// A successful file collection, including an empty result list.
    pub fn with_files(job_id: Uuid, seq: u64, returned_files: Vec<ReturnedFile>) -> Self {
        Self {
            job_id,
            seq,
            returned_files: Some(returned_files),
            return_paths_failed: None,
        }
    }

    /// A failed file collection that leaves the command's exit outcome unchanged.
    pub fn failed(job_id: Uuid, seq: u64, failure: ReturnPathsFailed) -> Self {
        Self {
            job_id,
            seq,
            returned_files: None,
            return_paths_failed: Some(failure),
        }
    }

    /// Read the job identifier.
    pub fn job_id(&self) -> Uuid {
        self.job_id
    }

    /// Read the replay sequence number.
    pub fn seq(&self) -> u64 {
        self.seq
    }

    /// Read returned files when collection succeeded.
    pub fn returned_files(&self) -> Option<&[ReturnedFile]> {
        self.returned_files.as_deref()
    }

    /// Read the collection failure when collection did not succeed.
    pub fn return_paths_failed(&self) -> Option<&ReturnPathsFailed> {
        self.return_paths_failed.as_ref()
    }
}

/// A piece of one returned file, sent when the request set `return_chunked`.
///
/// Chunks come grouped by path in ascending `path_index`: a path's chunks are
/// never interleaved with another path's, and the stream never returns to an
/// earlier path. Each path's chunks are contiguous from offset 0. A zero-byte
/// file has no chunks. The bytes are not verified until the
/// [`ReturnManifest`] arrives; [`crate::ReturnAssembler`] applies these rules.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[non_exhaustive]
pub struct ReturnChunk {
    pub job_id: Uuid,
    /// Replay sequence number for this stream record.
    pub seq: u64,
    /// Position of the file in the request's `return_paths`, from 0.
    pub path_index: u32,
    /// Byte offset of `data` within the file.
    pub offset: u64,
    /// 1 to [`RETURN_CHUNK_MAX_BYTES`] file bytes, encoded as standard padded
    /// base64 on the wire.
    pub data: BytePayload,
}

impl ReturnChunk {
    /// A chunk of the file at `path_index`, starting at `offset`.
    pub fn new(job_id: Uuid, seq: u64, path_index: u32, offset: u64, data: BytePayload) -> Self {
        Self {
            job_id,
            seq,
            path_index,
            offset,
            data,
        }
    }

    /// Read the job identifier.
    pub fn job_id(&self) -> Uuid {
        self.job_id
    }

    /// Read the replay sequence number.
    pub fn seq(&self) -> u64 {
        self.seq
    }

    /// Read the index into the request's `return_paths`.
    pub fn path_index(&self) -> u32 {
        self.path_index
    }

    /// Read the byte offset within the file.
    pub fn offset(&self) -> u64 {
        self.offset
    }

    /// Read the decoded chunk bytes.
    pub fn data(&self) -> &[u8] {
        &self.data.0
    }
}

/// What happened to one requested path in a [`ReturnManifest`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ReturnManifestOutcome {
    /// The file was returned. Its received chunk bytes must total `size` and
    /// hash to `sha256` before the caller places the file.
    Returned {
        /// File size in bytes.
        size: u64,
        /// Lowercase hexadecimal SHA-256 of the file's bytes.
        sha256: String,
    },
    /// The file was not returned; any chunks received for it are discarded.
    Failed {
        cause: ReturnPathsFailureCause,
        /// The file's size when the runner knew it, for example for an
        /// over-cap or expired file.
        size: Option<u64>,
    },
}

/// One requested path's entry in a [`ReturnManifest`].
///
/// On the wire a returned entry is `{path, size, sha256, chunks?, executable?}`
/// and a failed entry is `{path, cause, size?, chunks?}`. Decoding refuses an
/// entry with both `sha256` and `cause`, with neither, with `sha256` but no
/// `size`, or with `cause` and an executable flag.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ReturnManifestEntry {
    /// The requested path, echoed exactly as the caller sent it.
    pub path: String,
    pub outcome: ReturnManifestOutcome,
    /// Number of chunks originally sent for this path, including any sent before
    /// a read failure. Preserved on expired replay; omitted by older producers.
    /// A producer that supplies a count must supply it on every manifest entry.
    pub chunks: Option<u32>,
    /// Whether any execute bit was set on the runner. Absent if unknown or failed.
    pub executable: Option<bool>,
}

#[derive(Serialize, Deserialize)]
struct ReturnManifestEntryWire {
    path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    size: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cause: Option<ReturnPathsFailureCause>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    chunks: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    executable: Option<bool>,
}

impl Serialize for ReturnManifestEntry {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let wire = match &self.outcome {
            ReturnManifestOutcome::Returned { size, sha256 } => ReturnManifestEntryWire {
                path: self.path.clone(),
                size: Some(*size),
                sha256: Some(sha256.clone()),
                cause: None,
                chunks: self.chunks,
                executable: self.executable,
            },
            ReturnManifestOutcome::Failed { cause, size } => ReturnManifestEntryWire {
                path: self.path.clone(),
                size: *size,
                sha256: None,
                cause: Some(cause.clone()),
                chunks: self.chunks,
                executable: None,
            },
        };
        wire.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for ReturnManifestEntry {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let wire = ReturnManifestEntryWire::deserialize(deserializer)?;
        let outcome = match (wire.sha256, wire.cause) {
            (Some(sha256), None) => {
                let Some(size) = wire.size else {
                    return Err(serde::de::Error::custom(
                        "a returned return_manifest entry must contain size with sha256",
                    ));
                };
                ReturnManifestOutcome::Returned { size, sha256 }
            }
            (None, Some(cause)) => {
                if wire.executable.is_some() {
                    return Err(serde::de::Error::custom(
                        "a failed return_manifest entry must not contain executable",
                    ));
                }
                ReturnManifestOutcome::Failed {
                    cause,
                    size: wire.size,
                }
            }
            _ => {
                return Err(serde::de::Error::custom(
                    "a return_manifest entry must contain exactly one of sha256 or cause",
                ))
            }
        };
        Ok(Self {
            path: wire.path,
            outcome,
            chunks: wire.chunks,
            executable: wire.executable,
        })
    }
}

impl ReturnManifestEntry {
    /// A returned file with its size and lowercase hexadecimal SHA-256.
    pub fn returned(path: impl Into<String>, size: u64, sha256: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            outcome: ReturnManifestOutcome::Returned {
                size,
                sha256: sha256.into(),
            },
            chunks: None,
            executable: None,
        }
    }

    /// A path that was not returned, with its size unknown.
    pub fn failed(path: impl Into<String>, cause: ReturnPathsFailureCause) -> Self {
        Self {
            path: path.into(),
            outcome: ReturnManifestOutcome::Failed { cause, size: None },
            chunks: None,
            executable: None,
        }
    }

    /// Set the file size: the returned size, or the known size of a failed
    /// file such as an over-cap or expired one.
    pub fn with_size(mut self, new_size: u64) -> Self {
        match &mut self.outcome {
            ReturnManifestOutcome::Returned { size, .. } => *size = new_size,
            ReturnManifestOutcome::Failed { size, .. } => *size = Some(new_size),
        }
        self
    }

    /// Set the number of chunks originally sent for this path. Set this on every
    /// entry, including zero for a path refused before its first byte.
    pub fn with_chunks(mut self, chunks: u32) -> Self {
        self.chunks = Some(chunks);
        self
    }

    /// Read the original chunk count, or `None` for an older producer.
    pub fn chunks(&self) -> Option<u32> {
        self.chunks
    }

    /// Record whether any execute bit was set on the runner, for a returned file only.
    pub fn with_executable(mut self, executable: bool) -> Self {
        if matches!(self.outcome, ReturnManifestOutcome::Returned { .. }) {
            self.executable = Some(executable);
        }
        self
    }

    /// Read the reported executable bit, or `None` if unknown or failed.
    pub fn executable(&self) -> Option<bool> {
        match self.outcome {
            ReturnManifestOutcome::Returned { .. } => self.executable,
            ReturnManifestOutcome::Failed { .. } => None,
        }
    }

    /// Read the requested path as echoed by the runner.
    pub fn path(&self) -> &str {
        &self.path
    }

    /// Read whether the path was returned or failed.
    pub fn outcome(&self) -> &ReturnManifestOutcome {
        &self.outcome
    }

    /// Read the file size: always present for a returned file, and present for
    /// a failed one only when the runner knew it.
    pub fn size(&self) -> Option<u64> {
        match &self.outcome {
            ReturnManifestOutcome::Returned { size, .. } => Some(*size),
            ReturnManifestOutcome::Failed { size, .. } => *size,
        }
    }

    /// Read the digest of a returned file, or `None` for a failed one.
    pub fn sha256(&self) -> Option<&str> {
        match &self.outcome {
            ReturnManifestOutcome::Returned { sha256, .. } => Some(sha256),
            ReturnManifestOutcome::Failed { .. } => None,
        }
    }

    /// Read the failure cause, or `None` for a returned file.
    pub fn cause(&self) -> Option<&ReturnPathsFailureCause> {
        match &self.outcome {
            ReturnManifestOutcome::Returned { .. } => None,
            ReturnManifestOutcome::Failed { cause, .. } => Some(cause),
        }
    }
}

/// The outcome of every requested path, sent once after the job's
/// `return_chunk` records and immediately before the terminal record when the
/// request set `return_chunked` with non-empty `return_paths`.
///
/// After the runner stops keeping the job's returned bytes, a replay sends no
/// chunks and this manifest at its original `seq`, with every returned entry
/// turned into a failed `expired` entry. A caller that set `return_chunked`
/// must then accept a gap in `seq` in exactly one place: between the last
/// record before the missing chunks and this manifest. Every other gap keeps
/// its usual meaning, and the resume cursor advances to this record's `seq`
/// as for any other record.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[non_exhaustive]
pub struct ReturnManifest {
    pub job_id: Uuid,
    /// Replay sequence number for this stream record.
    pub seq: u64,
    /// One entry per requested path, in request order.
    pub files: Vec<ReturnManifestEntry>,
    /// Sum of the returned entries' sizes.
    pub total_bytes: u64,
    /// The effective total byte cap.
    pub cap_bytes: u64,
}

impl ReturnManifest {
    /// A manifest with one entry per requested path, in request order.
    pub fn new(
        job_id: Uuid,
        seq: u64,
        files: Vec<ReturnManifestEntry>,
        total_bytes: u64,
        cap_bytes: u64,
    ) -> Self {
        Self {
            job_id,
            seq,
            files,
            total_bytes,
            cap_bytes,
        }
    }

    /// Read the job identifier.
    pub fn job_id(&self) -> Uuid {
        self.job_id
    }

    /// Read the replay sequence number.
    pub fn seq(&self) -> u64 {
        self.seq
    }

    /// Read the per-path entries, in request order.
    pub fn files(&self) -> &[ReturnManifestEntry] {
        &self.files
    }

    /// Read the sum of the returned entries' sizes.
    pub fn total_bytes(&self) -> u64 {
        self.total_bytes
    }

    /// Read the effective total byte cap.
    pub fn cap_bytes(&self) -> u64 {
        self.cap_bytes
    }
}

/// A mapping between caller paths and the paths used by a runner.
///
/// A runner that rewrites paths sends `host_prefix` in the caller's form (for
/// example, `/`) and `guest_prefix` (for example, `C:\m`). A caller path P
/// maps to `guest_prefix` + P with `/` turned into `\`. When a job starts,
/// any path that cannot be mapped is refused. In output, only paths inside the
/// mapped folder are translated back; anything else is passed through
/// unchanged.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[non_exhaustive]
pub struct PathMapping {
    pub host_prefix: String,
    pub guest_prefix: String,
}

impl PathMapping {
    /// Describe the caller and runner prefixes used to rewrite paths.
    pub fn new(host_prefix: impl Into<String>, guest_prefix: impl Into<String>) -> Self {
        Self {
            host_prefix: host_prefix.into(),
            guest_prefix: guest_prefix.into(),
        }
    }

    pub fn with_host_prefix(mut self, host_prefix: impl Into<String>) -> Self {
        self.host_prefix = host_prefix.into();
        self
    }

    pub fn with_guest_prefix(mut self, guest_prefix: impl Into<String>) -> Self {
        self.guest_prefix = guest_prefix.into();
        self
    }

    pub fn host_prefix(&self) -> &str {
        &self.host_prefix
    }

    pub fn guest_prefix(&self) -> &str {
        &self.guest_prefix
    }
}

/// The display-only phase currently being reported by the runner.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[non_exhaustive]
#[serde(from = "String", into = "String")]
pub enum ProgressPhase {
    /// Uploading inputs.
    Upload,
    /// Waiting for a host with room.
    PlacementWait,
    /// Connecting to the selected host.
    Connect,
    /// Waiting in the queue after acceptance. Never use this for retry, cancellation, or routing.
    QueueWait,
    /// An unrecognised phase. Show generic progress; this is display-only.
    Unknown(String),
}

impl From<String> for ProgressPhase {
    fn from(phase: String) -> Self {
        match phase.as_str() {
            "upload" => Self::Upload,
            "placement_wait" => Self::PlacementWait,
            "connect" => Self::Connect,
            "queue_wait" => Self::QueueWait,
            _ => Self::Unknown(phase),
        }
    }
}

impl From<ProgressPhase> for String {
    fn from(phase: ProgressPhase) -> Self {
        match phase {
            ProgressPhase::Upload => "upload".into(),
            ProgressPhase::PlacementWait => "placement_wait".into(),
            ProgressPhase::Connect => "connect".into(),
            ProgressPhase::QueueWait => "queue_wait".into(),
            ProgressPhase::Unknown(phase) => phase,
        }
    }
}

/// Display-only reason a job is waiting in the queue; never use it for retry,
/// cancellation, or routing. Ignore this value outside [`ProgressPhase::QueueWait`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[non_exhaustive]
#[serde(from = "String", into = "String")]
pub enum ProgressWaitingOn {
    /// The requested checkout is occupied.
    Checkout,
    /// A sibling checkout is occupied.
    SiblingCheckout,
    /// Runner capacity is unavailable.
    Capacity,
    /// Memory is unavailable.
    Memory,
    /// Checkout disk space is unavailable.
    CheckoutDisk,
    /// An unrecognised reason, retained for display as generic progress.
    Unknown(String),
}

impl From<String> for ProgressWaitingOn {
    fn from(reason: String) -> Self {
        match reason.as_str() {
            "checkout" => Self::Checkout,
            "sibling_checkout" => Self::SiblingCheckout,
            "capacity" => Self::Capacity,
            "memory" => Self::Memory,
            "checkout_disk" => Self::CheckoutDisk,
            _ => Self::Unknown(reason),
        }
    }
}

impl From<ProgressWaitingOn> for String {
    fn from(reason: ProgressWaitingOn) -> Self {
        match reason {
            ProgressWaitingOn::Checkout => "checkout".into(),
            ProgressWaitingOn::SiblingCheckout => "sibling_checkout".into(),
            ProgressWaitingOn::Capacity => "capacity".into(),
            ProgressWaitingOn::Memory => "memory".into(),
            ProgressWaitingOn::CheckoutDisk => "checkout_disk".into(),
            ProgressWaitingOn::Unknown(reason) => reason,
        }
    }
}

/// A progress detail exceeded 120 UTF-8 bytes or contained a control character
/// or line break.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ProgressDetailError;

impl std::fmt::Display for ProgressDetailError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(
            "progress detail must be at most 120 bytes with no control characters or line breaks",
        )
    }
}

impl std::error::Error for ProgressDetailError {}

/// Display-only progress, never terminal or replayed.
///
/// The runner sends it only for an opted-in request with [`PROGRESS_CAPABILITY`],
/// sending one record with the job ID immediately when it assigns the ID at
/// submit. That record is exempt from the usual timing rules: later records come
/// before acceptance at most once per 10 seconds and only after 2 seconds of
/// waiting, and keep the ID. After acceptance, queue-wait records are sent when
/// the blocker changes and at most once a minute while it stays unchanged.
/// It carries no sequence number and never advances a resume cursor. Callers
/// render detail as plain text and never start, extend or reset timers, retry, or
/// cancel because of progress content or timing. A caller that independently
/// decided to stop may use the ID to cancel before acceptance. Producers must
/// omit host names, network addresses, tenant or account identifiers, and job
/// contents from detail; the job ID is an identifier, not detail.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[non_exhaustive]
pub struct Progress {
    phase: ProgressPhase,
    phase_elapsed_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    job_id: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    waiting_on: Option<ProgressWaitingOn>,
    #[serde(skip_serializing_if = "Option::is_none")]
    blocker_job_id: Option<Uuid>,
    #[serde(skip_serializing_if = "Option::is_none")]
    jobs_ahead: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    inputs_captured_at_ms: Option<u64>,
}

#[derive(Deserialize)]
struct ProgressInput {
    phase: ProgressPhase,
    phase_elapsed_ms: u64,
    detail: Option<String>,
    #[serde(default)]
    job_id: Option<Uuid>,
    #[serde(default)]
    waiting_on: Option<ProgressWaitingOn>,
    #[serde(default)]
    blocker_job_id: Option<Uuid>,
    #[serde(default)]
    jobs_ahead: Option<u32>,
    #[serde(default)]
    inputs_captured_at_ms: Option<u64>,
}

impl<'de> Deserialize<'de> for Progress {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let input = ProgressInput::deserialize(deserializer)?;
        let mut progress = Self::new(input.phase, input.phase_elapsed_ms, input.detail)
            .map_err(serde::de::Error::custom)?;
        progress.job_id = input.job_id;
        progress.waiting_on = input.waiting_on;
        progress.blocker_job_id = input.blocker_job_id;
        progress.jobs_ahead = input.jobs_ahead;
        progress.inputs_captured_at_ms = input.inputs_captured_at_ms;
        Ok(progress)
    }
}

impl Progress {
    /// Report the current phase and milliseconds since that phase started.
    ///
    /// Returns an error if detail exceeds 120 UTF-8 bytes or contains a control
    /// character or line break. Detail is plain text and must not contain host
    /// names, network addresses, tenant or account identifiers, or job contents.
    pub fn new(
        phase: ProgressPhase,
        phase_elapsed_ms: u64,
        detail: Option<String>,
    ) -> Result<Self, ProgressDetailError> {
        if detail.as_ref().is_some_and(|detail| {
            detail.len() > 120
                || detail.chars().any(|character| {
                    character.is_control() || matches!(character, '\u{2028}' | '\u{2029}')
                })
        }) {
            return Err(ProgressDetailError);
        }
        Ok(Self {
            phase,
            phase_elapsed_ms,
            detail,
            job_id: None,
            waiting_on: None,
            blocker_job_id: None,
            jobs_ahead: None,
            inputs_captured_at_ms: None,
        })
    }

    /// Set the runner's job ID, assigned at submit and later carried by [`Accepted`].
    pub fn with_job_id(mut self, job_id: Uuid) -> Self {
        self.job_id = Some(job_id);
        self
    }

    /// The runner's job ID, or `None` when the runner has none to give.
    pub fn job_id(&self) -> Option<Uuid> {
        self.job_id
    }

    /// Set the display-only queue-wait reason. Producers include it only with
    /// `queue_wait`; readers ignore it on other phases. Never use it for retry,
    /// cancellation, or routing.
    pub fn with_waiting_on(mut self, waiting_on: ProgressWaitingOn) -> Self {
        self.waiting_on = Some(waiting_on);
        self
    }

    /// The display-only queue-wait reason. Ignore it on other phases; never use
    /// it for retry, cancellation, or routing.
    pub fn waiting_on(&self) -> Option<&ProgressWaitingOn> {
        self.waiting_on.as_ref()
    }

    /// Set the display-only ID of the job holding the checkout. Producers include
    /// it only with `queue_wait` and name only a job of the same account, never
    /// another account. Readers ignore it on other phases and never use it for
    /// retry, cancellation, or routing.
    pub fn with_blocker_job_id(mut self, blocker_job_id: Uuid) -> Self {
        self.blocker_job_id = Some(blocker_job_id);
        self
    }

    /// The display-only ID of the checkout holder, always of the same account,
    /// never another account. Ignore it on other phases; never use it for retry,
    /// cancellation, or routing.
    pub fn blocker_job_id(&self) -> Option<Uuid> {
        self.blocker_job_id
    }

    /// Set how many jobs the runner will start before this one, from the
    /// runner's own dispatch order. Producers include `jobs_ahead` only in
    /// `queue_wait` and only when reported; unknown is absent, never zero.
    /// Zero means this job starts next. Like `waiting_on` and `blocker_job_id`,
    /// it is display-only. Readers ignore it on other phases and never use it
    /// for retry, cancellation, routing, timers or ordering. Older readers
    /// ignore it, and older producers never send it.
    pub fn with_jobs_ahead(mut self, n: u32) -> Self {
        self.jobs_ahead = Some(n);
        self
    }

    /// How many jobs the runner will start before this one, from its own
    /// dispatch order. Present only in `queue_wait` when reported; absent means
    /// unknown, while zero means this job starts next. Display-only like
    /// `waiting_on` and `blocker_job_id`: readers ignore it on other phases and
    /// never use it for retry, cancellation, routing, timers or ordering. Older
    /// readers ignore it, and older producers never send it.
    pub fn jobs_ahead(&self) -> Option<u32> {
        self.jobs_ahead
    }

    /// Set when the producer finished copying the job's inputs, in Unix
    /// milliseconds. From then on the caller may edit the checkout and its
    /// declared siblings, and may remove the checkout if it is a linked Git
    /// worktree, without affecting this job. Allowed on every phase. Unknown is
    /// absent. Display-only: readers never use it for retry, cancellation,
    /// routing or timers. Older readers ignore it, and older producers never
    /// send it.
    pub fn with_inputs_captured_at_ms(mut self, at_ms: u64) -> Self {
        self.inputs_captured_at_ms = Some(at_ms);
        self
    }

    /// When the producer finished copying the job's inputs, in Unix
    /// milliseconds; see [`Self::with_inputs_captured_at_ms`] for what the
    /// caller may do from then on. Absent means not known, never "not copied
    /// yet" as a fact.
    pub fn inputs_captured_at_ms(&self) -> Option<u64> {
        self.inputs_captured_at_ms
    }

    /// The current phase; show unknown phases generically.
    pub fn phase(&self) -> &ProgressPhase {
        &self.phase
    }

    /// Milliseconds since the current phase started, not since submission.
    pub fn phase_elapsed_ms(&self) -> u64 {
        self.phase_elapsed_ms
    }

    /// Optional one-line plain-text detail of at most 120 UTF-8 bytes.
    pub fn detail(&self) -> Option<&str> {
        self.detail.as_deref()
    }
}

/// The job has taken runner capacity and begun running.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[non_exhaustive]
pub struct Started {
    /// Replay sequence number for this stream record.
    pub seq: u64,
    /// Time spent waiting for runner capacity, measured by the runner.
    pub queue_wait_ms: u64,
    /// Runner wall-clock Unix time in milliseconds; use for display only.
    pub started_at_ms: u64,
    /// Path prefixes used by the runner, absent when it does not rewrite paths.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path_mapping: Option<PathMapping>,
}

impl Started {
    /// Record the moment the job began running.
    pub fn new(seq: u64, queue_wait_ms: u64, started_at_ms: u64) -> Self {
        Self {
            seq,
            queue_wait_ms,
            started_at_ms,
            path_mapping: None,
        }
    }

    pub fn with_path_mapping(mut self, path_mapping: PathMapping) -> Self {
        self.path_mapping = Some(path_mapping);
        self
    }

    pub fn seq(&self) -> u64 {
        self.seq
    }

    pub fn queue_wait_ms(&self) -> u64 {
        self.queue_wait_ms
    }

    pub fn started_at_ms(&self) -> u64 {
        self.started_at_ms
    }

    pub fn path_mapping(&self) -> Option<&PathMapping> {
        self.path_mapping.as_ref()
    }
}

/// Display-only placement of a remote job. Never use placement as an input to
/// routing, retry or any decision.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[non_exhaustive]
pub struct Placement {
    /// Open provider string: `"first_party"` means the fleet's own servers and
    /// `"overflow"` means rented overflow capacity. Readers show unknown values
    /// verbatim.
    pub provider: String,
    /// Server's host name, absent when not reported. Overflow placements don't
    /// report a host name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
}

impl Placement {
    /// Report a display-only provider without a host name.
    pub fn new(provider: impl Into<String>) -> Self {
        Self {
            provider: provider.into(),
            host: None,
        }
    }

    /// Report the server's host name for display only.
    pub fn with_host(mut self, host: impl Into<String>) -> Self {
        self.host = Some(host.into());
        self
    }

    /// Read the open provider string for display only.
    pub fn provider(&self) -> &str {
        &self.provider
    }

    /// Read the server's host name for display only, if reported.
    pub fn host(&self) -> Option<&str> {
        self.host.as_deref()
    }
}

/// Durable acceptance of a run and its queue position.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[non_exhaustive]
pub struct Accepted {
    pub job_id: Uuid,
    pub queue_position: u32,
    /// Names of caller-supplied environment variables the runner did not
    /// forward to the command. Names only, never values. Absent when the runner
    /// reports nothing, including every runner older than this field, so an
    /// absent list means "not reported", not "everything was forwarded".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env_not_forwarded: Option<Vec<String>>,
    /// Network access the runner actually granted. `None` means the runner
    /// predates this field, so the caller cannot assume access. If a caller asked
    /// for [`Network::Outbound`] and this is not `Some(Network::Outbound)`, the
    /// job runs offline. It stays absent for a job that runs offline, also when
    /// the caller asked for [`Network::Offline`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network: Option<Network>,
    /// Execution platform the runner will use. Runners that understand the
    /// request must fill this with the platform they will actually use.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<Platform>,
    /// Display-only placement. Never use it as an input to routing, retry or
    /// any decision. `None` means the runner didn't report a placement, which
    /// includes every older runner.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placement: Option<Placement>,
    /// True when attaching to the existing job named by `job_id`, not starting
    /// another job. Omitted when false. Older runners never send this field, so
    /// absence means "started, or a runner that doesn't support keys". Rely on
    /// it only after checking [`SUBMISSION_KEY_CAPABILITY`].
    #[serde(default, skip_serializing_if = "is_false")]
    pub attached: bool,
}

impl Accepted {
    pub fn new(job_id: Uuid, queue_position: u32) -> Self {
        Self {
            job_id,
            queue_position,
            env_not_forwarded: None,
            network: None,
            platform: None,
            placement: None,
            attached: false,
        }
    }

    /// Report which caller environment variable names were not forwarded.
    pub fn with_env_not_forwarded(mut self, names: Vec<String>) -> Self {
        self.env_not_forwarded = Some(names);
        self
    }

    /// Report attachment to an existing keyed job rather than a new start.
    pub fn with_attached(mut self, attached: bool) -> Self {
        self.attached = attached;
        self
    }

    /// Whether this acceptance attaches to an existing keyed job. Only rely on
    /// the value after checking [`SUBMISSION_KEY_CAPABILITY`].
    pub fn attached(&self) -> bool {
        self.attached
    }

    /// Report the network access actually granted by the runner.
    pub fn with_network(mut self, network: Network) -> Self {
        self.network = Some(network);
        self
    }

    /// Network access actually granted, or `None` when not acknowledged.
    pub fn network(&self) -> Option<&Network> {
        self.network.as_ref()
    }

    /// Report the execution platform the runner will actually use.
    pub fn with_platform(mut self, platform: Platform) -> Self {
        self.platform = Some(platform);
        self
    }

    /// Execution platform the runner will use, or `None` when not acknowledged.
    pub fn platform(&self) -> Option<&Platform> {
        self.platform.as_ref()
    }

    /// Report display-only placement, never an input to routing, retry or any
    /// decision.
    pub fn with_placement(mut self, placement: Placement) -> Self {
        self.placement = Some(placement);
        self
    }

    /// Display-only placement, or `None` when the runner didn't report one,
    /// including every older runner. Never use it as an input to routing,
    /// retry or any decision.
    pub fn placement(&self) -> Option<&Placement> {
        self.placement.as_ref()
    }
}

/// `workspace.prepare`'s outcome, not a runner transfer-control frame.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum PrepareOutcome {
    Prepared,
    RefusedBeforeStart {
        reason: RefusalReason,
    },
    /// An unrecognised prepare outcome. Never treat the workspace as prepared,
    /// and do not run against it on that basis. Only the tag is retained;
    /// unknown fields are ignored.
    Unknown {
        kind: String,
    },
}

/// Decode known tags separately so malformed known replies cannot become unknown.
#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum KnownPrepareOutcome {
    Prepared,
    RefusedBeforeStart { reason: RefusalReason },
}

#[derive(Deserialize)]
struct PrepareOutcomeTag {
    #[serde(rename = "type")]
    kind: String,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum PrepareOutcomeInput {
    Known(KnownPrepareOutcome),
    Tag(PrepareOutcomeTag),
}

impl Serialize for PrepareOutcome {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let known = match self {
            Self::Prepared => KnownPrepareOutcome::Prepared,
            Self::RefusedBeforeStart { reason } => KnownPrepareOutcome::RefusedBeforeStart {
                reason: reason.clone(),
            },
            Self::Unknown { kind } => {
                use serde::ser::SerializeMap;
                let mut map = serializer.serialize_map(Some(1))?;
                map.serialize_entry("type", kind)?;
                return map.end();
            }
        };
        known.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for PrepareOutcome {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let known = match PrepareOutcomeInput::deserialize(deserializer)? {
            PrepareOutcomeInput::Known(known) => known,
            PrepareOutcomeInput::Tag(PrepareOutcomeTag { kind }) => {
                if matches!(kind.as_str(), "prepared" | "refused_before_start") {
                    return Err(serde::de::Error::custom(format!(
                        "malformed fields for known prepare outcome tag {kind}"
                    )));
                }
                return Ok(Self::Unknown { kind });
            }
        };
        Ok(match known {
            KnownPrepareOutcome::Prepared => Self::Prepared,
            KnownPrepareOutcome::RefusedBeforeStart { reason } => {
                Self::RefusedBeforeStart { reason }
            }
        })
    }
}

/// A `workspace.prepare` reply.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[non_exhaustive]
pub struct PrepareReply {
    pub transfer_id: Uuid,
    pub outcome: PrepareOutcome,
    /// Human-readable refusal explanation for quoting verbatim, never parsing.
    /// Producers must keep it within [`REFUSAL_DETAIL_MAX_BYTES`] UTF-8 bytes and
    /// exclude secrets, tokens and credential material. Decoders preserve longer
    /// received values. `None` means no detail was reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refusal_detail: Option<String>,
    /// Millisecond hint that a refusal is transient. Ignore this field unless
    /// `outcome` is [`PrepareOutcome::RefusedBeforeStart`]; wait at most the smaller
    /// of this hint and the caller's remaining budget before retrying. `None`
    /// means no hint was reported, not proof that a refusal is permanent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_after_ms: Option<u64>,
}

impl PrepareReply {
    pub fn new(transfer_id: Uuid, outcome: PrepareOutcome) -> Self {
        Self {
            transfer_id,
            outcome,
            refusal_detail: None,
            retry_after_ms: None,
        }
    }

    /// Set a verbatim refusal explanation. The producer must obey
    /// [`REFUSAL_DETAIL_MAX_BYTES`] and exclude secrets and credential material;
    /// this setter does not validate or truncate the detail.
    pub fn with_refusal_detail(mut self, refusal_detail: impl Into<String>) -> Self {
        self.refusal_detail = Some(refusal_detail.into());
        self
    }

    /// Read the verbatim refusal explanation, if reported.
    pub fn refusal_detail(&self) -> Option<&str> {
        self.refusal_detail.as_deref()
    }

    /// Set a transient-refusal retry hint in milliseconds. Callers must ignore
    /// it for other outcomes and cap their wait at their remaining budget.
    pub fn with_retry_after_ms(mut self, retry_after_ms: u64) -> Self {
        self.retry_after_ms = Some(retry_after_ms);
        self
    }

    /// Read the retry hint, if reported. This does not check the outcome or cap
    /// the hint to the caller's remaining budget.
    pub fn retry_after_ms(&self) -> Option<u64> {
        self.retry_after_ms
    }
}

/// A `workspace.drop` request.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[non_exhaustive]
pub struct DropRequest {
    pub workspace_key: String,
}

impl DropRequest {
    pub fn new(workspace_key: impl Into<String>) -> Self {
        Self {
            workspace_key: workspace_key.into(),
        }
    }
}

/// A `workspace.drop` reply.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[non_exhaustive]
pub struct DropReply {
    pub dropped: bool,
    pub cancelled_jobs: Vec<Uuid>,
}

impl DropReply {
    pub fn new(dropped: bool, cancelled_jobs: Vec<Uuid>) -> Self {
        Self {
            dropped,
            cancelled_jobs,
        }
    }
}

/// `exec.attach` parameters; replies are [`StreamRecord`] values.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[non_exhaustive]
pub struct AttachRequest {
    pub job_id: Uuid,
    /// Inclusive replay cursor; the reconnect cursor is last forwarded seq + 1.
    pub from_seq: u64,
}

impl AttachRequest {
    pub fn new(job_id: Uuid, from_seq: u64) -> Self {
        Self { job_id, from_seq }
    }
}

/// An idempotent `exec.cancel` request.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[non_exhaustive]
pub struct CancelRequest {
    pub job_id: Uuid,
}

impl CancelRequest {
    pub fn new(job_id: Uuid) -> Self {
        Self { job_id }
    }
}

/// Acknowledges that the idempotent cancel (including an unknown-ID tombstone)
/// is durable. The job's terminal record arrives on its run/attach stream.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[non_exhaustive]
pub struct CancelReply {
    pub job_id: Uuid,
}

impl CancelReply {
    pub fn new(job_id: Uuid) -> Self {
        Self { job_id }
    }
}

/// `exec.status` takes an empty arguments object.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[non_exhaustive]
pub struct StatusRequest {}

impl StatusRequest {
    pub fn new() -> Self {
        Self {}
    }
}

/// The state of a repository's latest base rebuild.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[non_exhaustive]
#[serde(from = "String", into = "String")]
pub enum RebuildResult {
    Building,
    Ok,
    Failed,
    /// An unrecognised rebuild result. This status is informational only.
    Unknown(String),
}

impl From<String> for RebuildResult {
    fn from(result: String) -> Self {
        match result.as_str() {
            "building" => Self::Building,
            "ok" => Self::Ok,
            "failed" => Self::Failed,
            _ => Self::Unknown(result),
        }
    }
}

impl From<RebuildResult> for String {
    fn from(result: RebuildResult) -> Self {
        match result {
            RebuildResult::Building => "building".into(),
            RebuildResult::Ok => "ok".into(),
            RebuildResult::Failed => "failed".into(),
            RebuildResult::Unknown(result) => result,
        }
    }
}

/// A running command or base rebuild in an `exec.status` reply.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[non_exhaustive]
pub struct RunningJob {
    pub job_id: Uuid,
    /// The job's workspace key. A base rebuild reports `base:` followed by the
    /// repository root instead of a workspace key.
    pub workspace_key: String,
    pub weight: u32,
}

impl RunningJob {
    pub fn new(job_id: Uuid, workspace_key: impl Into<String>, weight: u32) -> Self {
        Self {
            job_id,
            workspace_key: workspace_key.into(),
            weight,
        }
    }
}

/// Repository availability in an `exec.status` reply; nulls are not omitted.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[non_exhaustive]
pub struct RepositoryStatus {
    pub repository_root: String,
    /// Null until the first generation has been published.
    pub warm_target_age_s: Option<u64>,
    pub published_commit: Option<String>,
    /// Null if no rebuild has been attempted yet.
    pub last_rebuild_result: Option<RebuildResult>,
}

impl RepositoryStatus {
    /// A cold repository with no published generation or attempted rebuild.
    pub fn new(repository_root: impl Into<String>) -> Self {
        Self {
            repository_root: repository_root.into(),
            warm_target_age_s: None,
            published_commit: None,
            last_rebuild_result: None,
        }
    }

    pub fn with_warm_target_age_s(mut self, warm_target_age_s: u64) -> Self {
        self.warm_target_age_s = Some(warm_target_age_s);
        self
    }

    pub fn with_published_commit(mut self, published_commit: impl Into<String>) -> Self {
        self.published_commit = Some(published_commit.into());
        self
    }

    pub fn with_last_rebuild_result(mut self, last_rebuild_result: RebuildResult) -> Self {
        self.last_rebuild_result = Some(last_rebuild_result);
        self
    }
}

/// An `exec.status` reply.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[non_exhaustive]
pub struct StatusReply {
    pub queue_depth: u32,
    pub running_jobs: Vec<RunningJob>,
    pub server_reachable: bool,
    pub repositories: Vec<RepositoryStatus>,
    pub rustc_version: String,
}

impl StatusReply {
    pub fn new(
        queue_depth: u32,
        running_jobs: Vec<RunningJob>,
        server_reachable: bool,
        repositories: Vec<RepositoryStatus>,
        rustc_version: impl Into<String>,
    ) -> Self {
        Self {
            queue_depth,
            running_jobs,
            server_reachable,
            repositories,
            rustc_version: rustc_version.into(),
        }
    }
}

/// StreamData payloads exposed to `exec.run` and `exec.attach` callers, without
/// SSH heartbeats or transfer-control frames. Fields live inline beside `type`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
// Keep Terminal inline: boxing it would break existing public variant construction.
#[allow(clippy::large_enum_variant)]
pub enum StreamRecord {
    /// Opt-in display-only progress. Never terminal, carries
    /// no sequence number, and is never replayed by `exec.attach`.
    Progress(Progress),
    Accepted(Accepted),
    /// Emitted once after acceptance when the job takes runner capacity, before
    /// its first output or terminal record. A job refused before starting never
    /// has this record. The runner's command timeout runs from this moment, not
    /// from acceptance. A caller can use `Started` to report that the job is now
    /// running instead of waiting for capacity. It must not start a timeout of
    /// its own from it. Older runners may omit this record, so callers retain
    /// their existing behavior when it is absent. This is progress, never a
    /// terminal record.
    Started(Started),
    Output(Output),
    /// Returned-file collection requested by the caller, immediately before terminal.
    ReturnResult(ReturnResult),
    /// A piece of a returned file, sent only when the request set
    /// `return_chunked`. Nonterminal.
    ReturnChunk(ReturnChunk),
    /// The per-path outcome of chunked returned files, immediately before
    /// terminal. Nonterminal.
    ReturnManifest(ReturnManifest),
    Terminal(TerminalRecord),
    /// An unrecognised record. Skip it and keep reading, counting its sequence
    /// number toward the resume cursor when present. Never treat it as terminal.
    /// If the stream ends without a known terminal record, get the job's outcome
    /// from `exec.status` or `exec.attach` rather than waiting forever, and grade
    /// it outcome-unknown until one arrives. Only the tag and sequence number
    /// are retained; other unknown fields are ignored.
    Unknown {
        kind: String,
        seq: Option<u64>,
    },
}

/// Decode known tags separately so malformed known records cannot become unknown.
#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
// Mirror the public inline Terminal variant without an extra allocation on decode.
#[allow(clippy::large_enum_variant)]
enum KnownStreamRecord {
    Progress(Progress),
    Accepted(Accepted),
    Started(Started),
    Output(Output),
    ReturnResult(ReturnResult),
    ReturnChunk(ReturnChunk),
    ReturnManifest(ReturnManifest),
    Terminal(TerminalRecord),
}

#[derive(Deserialize)]
struct StreamRecordTag {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default, deserialize_with = "StreamRecordTag::deserialize_seq")]
    seq: Option<u64>,
}

impl StreamRecordTag {
    fn deserialize_seq<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<u64>, D::Error> {
        // An absent sequence is allowed, but a present one must be an integer,
        // not null, so callers can safely advance their replay cursor.
        u64::deserialize(deserializer).map(Some)
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
// The known-record arm mirrors the public inline Terminal variant.
#[allow(clippy::large_enum_variant)]
enum StreamRecordInput {
    Known(KnownStreamRecord),
    Tag(StreamRecordTag),
}

impl Serialize for StreamRecord {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let known = match self {
            Self::Progress(progress) => KnownStreamRecord::Progress(progress.clone()),
            Self::Accepted(accepted) => KnownStreamRecord::Accepted(accepted.clone()),
            Self::Started(started) => KnownStreamRecord::Started(started.clone()),
            Self::Output(output) => KnownStreamRecord::Output(output.clone()),
            Self::ReturnResult(result) => KnownStreamRecord::ReturnResult(result.clone()),
            Self::ReturnChunk(chunk) => KnownStreamRecord::ReturnChunk(chunk.clone()),
            Self::ReturnManifest(manifest) => KnownStreamRecord::ReturnManifest(manifest.clone()),
            Self::Terminal(terminal) => KnownStreamRecord::Terminal(terminal.clone()),
            Self::Unknown { kind, seq } => {
                use serde::ser::SerializeMap;
                let mut map = serializer.serialize_map(Some(1 + usize::from(seq.is_some())))?;
                map.serialize_entry("type", kind)?;
                if let Some(seq) = seq {
                    map.serialize_entry("seq", seq)?;
                }
                return map.end();
            }
        };
        known.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for StreamRecord {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let known = match StreamRecordInput::deserialize(deserializer)? {
            StreamRecordInput::Known(known) => known,
            StreamRecordInput::Tag(StreamRecordTag { kind, seq }) => {
                if matches!(
                    kind.as_str(),
                    "progress"
                        | "accepted"
                        | "started"
                        | "output"
                        | "return_result"
                        | "return_chunk"
                        | "return_manifest"
                        | "terminal"
                ) {
                    return Err(serde::de::Error::custom(format!(
                        "malformed fields for known stream record tag {kind}"
                    )));
                }
                return Ok(Self::Unknown { kind, seq });
            }
        };
        Ok(match known {
            KnownStreamRecord::Progress(progress) => Self::Progress(progress),
            KnownStreamRecord::Accepted(accepted) => Self::Accepted(accepted),
            KnownStreamRecord::Started(started) => Self::Started(started),
            KnownStreamRecord::Output(output) => Self::Output(output),
            KnownStreamRecord::ReturnResult(result) => Self::ReturnResult(result),
            KnownStreamRecord::ReturnChunk(chunk) => Self::ReturnChunk(chunk),
            KnownStreamRecord::ReturnManifest(manifest) => Self::ReturnManifest(manifest),
            KnownStreamRecord::Terminal(terminal) => Self::Terminal(terminal),
        })
    }
}
