# Changelog

## 0.2.27

- Add `Network::Offline` (`"offline"`): one job stays off the internet although the
  caller's Remote Builds makes Linux jobs online by default. The caller's Remote
  Builds settles it before the job goes to a build server, so servers keep getting
  an absent field. A program that is older than this value reads
  `Network::Unknown("offline")` and refuses the job before it starts, so ask for it
  only when Remote Builds declares the new `NETWORK_OFFLINE_CAPABILITY`
  (`"exec-remote-offline/v1"`).
- The documentation of `RunRequest::network` said that an absent field means
  offline. That is so for a build server; from a caller it means the settings of
  its Remote Builds.

## 0.2.26

- Add optional display-only `Progress.inputs_captured_at_ms`: when the producer
  finished copying the job's inputs, so the caller may edit the checkout or
  remove a linked Git worktree while the job waits. Absent means unknown. Older
  readers ignore the field.

## 0.2.25

- Add optional display-only `Progress.jobs_ahead`, the runner's dispatch-order
  count of jobs starting before this job in `queue_wait`. Zero means next;
  absent means unknown. Older readers ignore the field.

## 0.2.24

- Add capability-gated `RunRequest.ignored_files`, shared count and byte caps,
  and refusal reasons for disabled or rejected named ignored files. Empty lists
  preserve existing request bytes.

## 0.2.23

- Add optional `executable` to plain returned files and successful chunked
  manifest entries. Constructors are unchanged. Absent flags preserve existing
  wire bytes and write behavior, and older readers ignore the new member.
- Add `returned_file_mode` to choose the Unix creation mode before the umask.
  It keeps `.git` paths (including ASCII case variants) non-executable. Windows
  producers omit the flag, and failed manifest entries must not carry it.
- Rollout: upgrade every client that writes returned files to 0.2.23 before
  the runner starts sending the flag, so those clients restore the mode.

## 0.2.22

- Add the display-only `queue_wait` progress phase after acceptance, with optional
  open `waiting_on` reason and same-account `blocker_job_id`. Emit on blocker
  changes and at most once a minute while unchanged; never use these for retry,
  cancellation or routing. Readers ignore the optional fields on other phases.
- Preserve unknown reasons and phases, existing bytes when fields are absent,
  and older readers' tolerance of the new fields. Add canonical progress vectors.

## 0.2.21

- Add optional `Accepted.placement` with `with_placement` and an accessor, plus
  `Placement` with an open `provider` string and optional server `host` name.
  Placement is display-only, never an input to routing, retry or any decision.
  Unknown providers are preserved verbatim; absent placement means not reported,
  including every older runner. Absent placement and host fields are omitted.
- Cover placement round-trips with both members, provider only and absent,
  older-runner decoding, and unknown provider preservation.

## 0.2.20

- Add optional `Progress.job_id` with `with_job_id` and an accessor, keeping
  `Progress::new` unchanged. The runner's ID is assigned at submit and matches
  the later `Accepted.job_id`. Omitted when absent; older readers ignore it.
- For opted-in progress, send one record with the ID immediately on assignment,
  exempt from the usual 2 s wait and 10 s interval; later records keep the ID
  and follow those timing rules. A caller that independently decided to stop
  may cancel with this ID before `Accepted`. If the command never started, the
  existing terminal shape is `Outcome::Cancelled` with `ran: Some(Ran::None)`.
- Add a canonical job-ID progress vector, optional-field round-trips and
  older-reader compatibility coverage without changing existing vector bytes.

## 0.2.19

- Add optional `TerminalRecord.last_seq` with `with_last_seq` and an accessor.
  It reports the highest sequence number emitted before terminal, across all
  sequenced record types, so readers can detect missing replayed records.
  Absent means unknown or the job never started, not that a running job had no
  output. Retention truncation remains distinct from a gap. Omitted when absent;
  older readers ignore it, and existing sequence numbering is unchanged.

## 0.2.18

- Add optional `TerminalRecord.source_read_only` with `with_source_read_only`
  and an accessor: the runner's report on whether the files Git tracks in the
  job's source tree were read-only while the command ran. `true` means on,
  `false` means not on for this job, absent means not reported. A supporting
  runner sends it for every job that ran. Omitted when absent; older readers
  ignore it. The report gives context for a failed write, not proof of its
  cause.

## 0.2.17

- Add optional stated job memory with `with_memory_mib` and `MEMORY_CAPABILITY`
  (`exec-remote-memory/v1`). Decoding accepts whole GiB from 1 GiB to the
  256 GiB ceiling. Callers never send memory to a runner without the capability;
  absent memory leaves the runner's default of 2 GiB per vCPU unchanged.
- Add `check_memory_cap` and `MemoryCapRefusal` so runners refuse memory above
  their own limit before a job exists, with numeric `max_mib`, never clamping.
  Stated memory stays in the submission-key digest: changing it is a different
  job, unlike changing display-only progress or the replay cursor.
- Add optional terminal memory measurements and `OomKill` with an open cause
  string. Report stated or defaulted memory, peak working memory excluding file
  cache, seconds above stated memory on burst accounts, and memory kills caused
  by the job limit, host pressure, or host/VM kernel. Unknown causes are kept.
- Add checked request, refusal, terminal-memory, older-shape and memory-kill
  samples with checksums. Existing requests and results keep their wire bytes
  when the new fields are absent.

## 0.2.16

- Add `RETURN_LARGE_CAPABILITY` (`exec-remote-return/v3`) for explicit chunked
  return caps up to `RETURN_LARGE_MAX_BYTES_CAP` (128 MiB). Callers send more
  than 10 MiB only to a runner advertising v3, which also supports every v2
  request. Defaults stay 10 MiB chunked and 256 KiB otherwise; the maximum
  chunk payload stays 512 KiB and existing returned-file records are unchanged.
- Add pure `check_return_cap` and typed `ReturnCapRefusal` error detail. Runners
  refuse caps above their own limit or the ceiling before accepting the job,
  using `invalid_params` with numeric `detail.max_bytes`, never clamping. Older
  error details without a stated limit still decode. Terminal refusals and
  their human-readable details are unchanged.
- Add large-return cap, older-peer, unchanged-default and resumed-replay vectors
  with checksums. Large returns use the same retention and expired-replay rules;
  runners remain responsible for retaining records and reserving disk space.

## 0.2.15

- Add opt-in `RunRequest::with_progress(bool)` / `progress()` and
  `PROGRESS_CAPABILITY` (`exec-remote-progress/v1`). Only callers that check the
  runner's capability may request progress. False or absent is omitted, so
  request bytes without progress are unchanged. The executor's submission-key
  request digest must leave `progress` out, because it does not change what runs;
  this crate states that rule and does not compute the digest.
- Add nonterminal `StreamRecord::Progress`, which has no `seq` field. As runner
  rules the types can't check: progress comes only before `Accepted`, is never
  replayed by `exec.attach`, and is sent at most once per 10 s per run and only
  after 2 s of waiting. `Started` keeps covering the wait after acceptance.
- Add open `ProgressPhase` (`upload`, `placement_wait`, `connect`, or a preserved
  unknown string) and validated `Progress::new` with getters. `phase_elapsed_ms`
  is a `u64` count of milliseconds since the current phase started. Optional
  `detail` is one line of at most 120 UTF-8 bytes, with no control characters or
  line breaks; construction and decoding reject violations. Runners must not put
  host names, network addresses, tenant or account identifiers, or job contents in
  `detail`; the types don't check that.
  Callers render it as plain text, never start, extend or reset timers from
  progress, and never retry or cancel because of it.
- Add progress phase, absent detail, 120-byte detail, opted-in request and
  malformed-record vectors with checksums and byte-for-byte valid round-trips.
  Malformed known progress records remain decode errors, never `Unknown`.

## 0.2.14

- Add optional `RunRequest.submission_key` and `resume_from_seq`, with `with_*`
  setters and accessors. Decode rejects keys outside 16..=128 bytes of ASCII
  0x21..=0x7e and cursors without keys. A caller must check the executor's
  `SUBMISSION_KEY_CAPABILITY` (`exec-remote-submission-key/v1`) before sending
  either field; older executors ignore them and could otherwise start work twice.
- Add `Accepted.attached` (`with_attached`, `attached()`, omitted when false) and
  final `RefusalReason::SubmissionNeverAccepted` (`submission_never_accepted`).
  The latter is only for keyed requests, guarantees nothing ran under the key,
  and permits a caller to submit under a new key.
- The executor must scope keys to the attested caller principal, durably record
  them before submitting to any runner, and retain them at least as long as job
  records (24 hours today). A caller must not resubmit an unresolved key after
  that window. Resubmission compares an RFC 8785 canonical digest of the same
  caller-supplied request except `resume_from_seq`, never derived snapshots,
  bundles, job IDs or placement. Mismatch is `request_rejected` with detail
  `submission_key_mismatch`; an unchanged request attaches even if a recaptured
  checkout has moved on. Expired replay keeps its existing rules.
- Add keyed request, attached acceptance, never-accepted refusal and mismatch
  refusal vectors and checksums. Existing vector bytes and default wire shapes
  remain unchanged.

## 0.2.13

- Add `TerminalRecord.execution_ended`, with `with_execution_ended` and
  `execution_ended()`. True means the producer has proof that no process of the
  job remains: the unit was confirmed exited, or a real exit status was read.
  False is omitted on the wire and, like absence, means the job may still be
  running. The field says nothing about the exit code or success.
- Add three terminal vectors for true, absent, and explicit false values,
  preserving existing vector bytes and omitting false values on re-encoding.

## 0.2.12

- Add optional `ReturnManifestEntry.chunks`, with `with_chunks` and `chunks()`:
  the number of records originally sent for each path, preserved on expiry,
  including chunks sent before `read_error`. Absent counts stay omitted for
  compatibility; producers supply counts on every entry or none.
- `ReturnAssembler::finish` verifies per-path counts when supplied.
  `finish_expired_replay` verifies the missing sequence count against their sum
  without expecting expired chunks to arrive. Both refuse partial counts; new
  non-exhaustive `ReturnStreamError` variants identify count, replay-gap and
  unexpected replay-chunk problems.
- Add counted retained/expired replay and partial-read vectors, a chunk-count
  mismatch vector, and chunked `SHA256SUMS`. All existing vector bytes remain
  unchanged.

## 0.2.11

- Add `Platform::Macos`, wire `"macos"`, for runners that run jobs on macOS.
  Older decoders read `"macos"` as `Platform::Unknown("macos")`, so an older
  runner refuses such a request before start with `platform_unsupported`, as for
  any platform it doesn't recognise. New `crate-local-platform-macos` outcome
  vector.

## 0.2.10

- Add chunked returned files, so a runner can return up to 10 MiB of files when
  one `return_result` record would be too large. A caller opts in with
  `RunRequest.return_chunked` (`with_return_chunked`, omitted when false), and
  only for a runner advertising `RETURN_CHUNKED_CAPABILITY`
  (`"exec-remote-return/v2"`). The cap then defaults to
  `RETURN_CHUNKED_MAX_BYTES_CAP` (10,485,760 bytes); larger requests are refused
  as `invalid_params`. `RETURN_MAX_BYTES_CAP` and `return_result` are unchanged
  for requests without the flag.
- Add `StreamRecord::ReturnChunk` (`return_chunk`): up to
  `RETURN_CHUNK_MAX_BYTES` (524,288) bytes of one file, grouped by path and
  contiguous from offset 0.
- Add `StreamRecord::ReturnManifest` (`return_manifest`), sent once before
  `terminal`, with one `ReturnManifestEntry` per requested path: returned (size
  and SHA-256) or failed (cause and optional size), exposed as
  `ReturnManifestOutcome`. Decoding refuses an entry with both or neither of
  `sha256` and `cause`, or `sha256` without `size`.
- Add `ReturnPathsFailureCause::ReadError` (`read_error`) and `Expired`
  (`expired`). After the runner's retention window, a replay sends the manifest
  at its original seq with returned entries turned into `expired`, and no
  chunks; a chunked caller must accept the seq gap this leaves before the
  manifest.
- Add `ReturnAssembler`, a pure checker shared by callers and producers'
  tests. It checks chunk order, contiguity, size and the cap, then the
  manifest's paths, sizes, digests and total, and returns `VerifiedReturn`
  values or a `ReturnStreamError`. A chunk error names the path index and
  the chunk's offset, a manifest error names the path index, and
  `TotalMismatch` concerns no single path.
- `sha2` becomes a normal dependency (it was a dev-dependency).
- Add 21 vectors under `test-vectors/exec-remote-v1/return-chunked/`. Existing
  vectors are unchanged.
## 0.2.9

- Add optional `TerminalRecord.hosted` placement and billed virtual-CPU
  milliseconds for hosted jobs; pending billing and build-server jobs omit it.
- Add `RunRequest.return_paths` and `return_max_bytes`, plus the 262,144-byte
  `RETURN_MAX_BYTES_CAP`. Runners must refuse an excessive cap as `invalid_params`
  naming `return_max_bytes`; non-empty paths gate the new result record.
- Add `StreamRecord::ReturnResult` and returned-file/failure types. Returned bytes
  decode from base64, failure causes remain open-ended, and exactly one result
  payload is required. A collection failure does not change the terminal outcome.
- Add vectors for two returned files and each known and unknown failure cause;
  older stream decoders keep `return_result` as an unknown sequenced record.

## 0.2.8

- Add `RefusalReason::LostToRestart` (`"lost_to_restart"`) for an admission that
  had not started and was lost during runner recovery. The caller may resubmit
  fresh under its own time budget; only the refused-before-start contract, not
  the tag alone, guarantees that the job never started.
- Add `RefusalReason::RequestRejected` (`"request_rejected"`) for an operation or
  parameters that are not permitted. Correct or avoid the request rather than
  retry it unchanged. `refusal_detail` carries the specific human-only code,
  such as `prepare_unsupported` or `direct_timeout_refused`.
- Add `RefusalReason::RunnerAuthenticationFailed`
  (`"runner_authentication_failed"`) when the executor cannot authenticate the
  job to its runner. The job's caller cannot fix this, and a retry is not expected
  to help. `refusal_detail` carries a safe human-only fault code, never credential
  material.
- Existing variants, constructors, wire bytes and `Unknown(String)` round-trips
  are unchanged. Older readers retain all three tags as unknown strings. Three
  appended golden vectors pin the new refusals without changing existing vectors;
  the types describe the reasons but do not enforce retry policy.

## 0.2.7

- `Outcome::WindowsExit` carries the full unsigned Windows process exit code.
  NTSTATUS failure codes identify crashes and should be displayed in hexadecimal;
  callers that do not recognize the tag must grade it as `outcome_unknown`, not
  as proof the command did not run.
- `Started` gains an optional `PathMapping`, omitted when absent to preserve
  existing wire bytes. A runner that rewrites paths reports the caller-side
  `host_prefix` and runner-side `guest_prefix`; caller paths map by appending the
  path with `/` changed to `\`. Jobs are refused if a path cannot be mapped;
  output paths inside the mapped folder are translated back and other paths pass
  through unchanged.

## 0.2.6

- `RunRequest` gains optional `platform: Option<Platform>` with a
  `with_platform` setter and getter. Absent means Linux and is omitted during
  serialization, preserving existing request bytes. `Platform::Linux` and
  `Platform::Windows` use the wire strings `"linux"` and `"windows"`; unrecognised
  strings round-trip as `Platform::Unknown`.
- `Accepted` gains optional `platform: Option<Platform>` with a `with_platform`
  setter and getter. A runner that understands platform requests always reports
  the platform it will actually use. Callers who requested a non-Linux platform
  must cancel without trusting the result if acceptance does not acknowledge the
  exact requested platform, including when an older runner omits the field.
- A runner must refuse an unavailable or unrecognised requested platform before
  start with `RefusalReason::PlatformUnsupported` (`"platform_unsupported"`),
  reporting the requested platform wire name in `refusal_detail`. Golden vectors
  pin Linux and Windows acknowledgements, unsupported and unknown refusals. Tests pin absent-platform bytes.

## 0.2.5

- `RunRequest` gains optional `network: Option<Network>`, with a `with_network`
  setter and getter. Absent requests remain offline and serialize to the same
  bytes as 0.2.4. Callers can request `Network::Outbound` (`"outbound"`) for
  internet access, for example to install packages. The runner, not these types,
  must enforce isolation: outbound access never grants access to the caller's
  machine or local network.
- `Accepted` gains optional `network: Option<Network>`, with a `with_network`
  setter and getter, for the access the runner actually granted. `None` means
  the runner predates the field, so callers cannot assume access. If a caller
  asked for `Outbound` and the acknowledgement is not `Some(Outbound)`, the job
  runs offline. Callers must not automatically rerun a job granted outbound
  access after an unknown outcome because it may have had outside effects.
- `Network` is a non-exhaustive string enum retaining future strings as
  `Unknown(String)`. Runners receiving an unrecognised network request must
  refuse before start, not downgrade or upgrade access. The new non-transient
  `RefusalReason::NetworkUnsupported` (`"network_unsupported"`) reports this
  refusal. Callers matching `Unknown("network_unsupported")` must switch to the
  known variant.
- Crate-local golden vectors cover outbound requests and grants, unknown network
  strings, the new refusal reason, unchanged offline bytes, and request/accepted
  decoders mirroring 0.2.4 that ignore the additive network fields.

## 0.2.4

- `StreamRecord::Started` reports the sequence number, runner-measured queue
  wait, and runner wall-clock start time when a queued job takes capacity. It
  follows `Accepted` and precedes output or the terminal; a refusal before start
  has no `Started` record. The runner's command timeout runs from this moment,
  not acceptance. Callers can report that the job is now running, but must not
  start their own timeout from this event. Older runners may omit it, so callers
  keep their existing behavior when it is absent. `Started` is progress, never a
  terminal record.
- A present `Started` sequence advances the attach resume cursor like every
  other sequenced stream record. Golden vectors cover its canonical wire shape,
  malformed known-tag rejection, and decoding as an unknown sequenced record by
  the 0.2.3 caller shape.

## 0.2.3

- `TerminalRecord` and `PrepareReply` gain optional `refusal_detail:
  Option<String>` and `retry_after_ms: Option<u64>`, with `with_*` setters and
  getters. Existing constructors are unchanged; absent fields decode as `None`
  and are omitted on serialization, preserving existing record bytes. The
  `RefusedBeforeStart { reason }` outcome variants are unchanged, and old decoders
  ignore the additive container fields.
- Callers may quote `refusal_detail` verbatim to explain a refusal, but must never
  parse it for decisions. Producers must send at most `REFUSAL_DETAIL_MAX_BYTES`
  (1024 UTF-8 bytes) and must never include secrets, tokens or credential material.
  The limit is a producer obligation: decoders retain longer received values
  without truncation or rejection.
- `retry_after_ms` hints that a refusal is transient. Callers must ignore it unless
  the outcome is `RefusedBeforeStart`; they may retry after waiting at most
  `min(retry_after_ms, their own remaining budget)` milliseconds. An absent hint
  means not reported, not necessarily permanent. The types do not enforce retry
  policy or cap the hint to a caller's budget.
- `RefusalReason::RunnerDraining` (`runner_draining`) and
  `RefusalReason::RunnerDiskFull` (`runner_disk_full`) are now known transient
  reasons. Callers who matched `Unknown("runner_draining")` or
  `Unknown("runner_disk_full")` must switch to the new variants.
- Crate-local golden vectors cover both container fields, unchanged older
  records, decoding by the 0.2.2 container shapes, and the two new reason strings.

## 0.2.2

- Producers: `TerminalRecord` gains optional `git_state_changed:
  Option<GitStateChange>`, `untracked_files: Option<UntrackedFiles>`, and
  `ignored_writes: Option<IgnoredWrites>` reports for server state that is not
  copied back. Use the matching `with_*` setters without changing existing
  constructor calls. Reporting runners send all three reports, including equal
  Git before/after values, empty untracked paths, or a zero ignored-write count.
- Consumers: absent fields decode as `None`, meaning **not reported**, never
  "nothing changed". Unknown fields inside the new reports are tolerated. Use
  `GitStateChange::changed()` to detect differences in commit IDs, symbolic refs,
  index trees, or stash counts; unavailable IDs and detached refs remain nullable.
  A remote commit, staged change, or generated file is not evidence it exists
  locally.
- Producers should cap `UntrackedFiles.paths` at 100 entries and mark omitted
  paths with `truncated`; cap `IgnoredWrites.sample_paths` at 20 entries while
  retaining the total `count`. Ignored writes exclude `target/`, `node_modules/`,
  and `dist/`. These data-only types do not enforce caps or exclusions.
- Six crate-local canonical vector pairs cover all reports, an older runner,
  nested unknown fields, detached HEAD, truncated untracked paths, and unchanged
  reports. Existing vectors and public constructors retain their wire shapes.

## 0.2.1

- `Accepted`, the first record of an `exec.run` stream, gains an optional
  `env_not_forwarded` list: the names, never the values, of caller-supplied
  environment variables the runner did not forward. Set it with
  `Accepted::with_env_not_forwarded`. It is omitted when absent, and replies from
  older runners decode as absent, which means "not reported".

## 0.2.0

- Every enum in a caller reply or stream record now preserves unrecognised tags
  in a documented catch-all: `StreamRecord`, `Killed`, `Ran`, `OutputStream`,
  `PrepareOutcome`, and `RebuildResult` join `RefusalReason` and `Outcome`.
- Unknown stream records retain an optional `u64` sequence number for advancing
  the caller's resume cursor. A present, non-`u64` sequence remains a decode error.
  Callers skip these records, never treat them as terminal, and seek the outcome
  through status or attach if the stream ends without a known terminal record.
- Known tags with malformed or missing required fields remain decode errors;
  known wire shapes are unchanged. Six new crate-local vector pairs pin unknown
  tags and their canonical round-trips.
- Breaking: `Killed`, `Ran`, `OutputStream`, and `RebuildResult` are still
  `Clone`, but no longer `Copy`, because their catch-alls own a `String`. Code
  that copied these values must clone them. 0.1.0 is yanked: it decoded these
  six enums strictly, so a new server-side value would fail a caller's decode.

## 0.1.0

- Initial caller-facing `exec-remote/v1` request, reply, and stream types, with
  raw-byte output, explicit nullable availability fields, and non-exhaustive
  public records and enums.
- Catch-alls for refusal reasons and terminal outcomes, with conservative
  caller grading and strict validation of malformed known outcomes.
- Packaged canonical JSON and SHA-256 golden vectors with contract tests.
