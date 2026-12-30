# cortexkit-exec-remote-types

> [!WARNING]
> **Alpha.** cortexkit-exec-remote-types is in early development and is not yet released for general use.
> Breaking changes will happen between versions, including changes to its settings,
> stored data and interfaces. Pin an exact version if you depend on it.

Version **0.2.27**: the caller-facing JSON types for `exec-remote/v1`, shared by
routing clients and executors. This is a types-only crate: no transport, runtime,
execution policy, local fallback or `subc-protocol` dependency. Package metadata
allows publication like other commons primitives; no publication is needed for
sibling path-dependency consumers.

## Caller API

| Operation | Request | Reply |
|---|---|---|
| `exec.run` | `RunRequest` | a stream of `StreamRecord` |
| `exec.attach` | `AttachRequest` | the same `StreamRecord` replay stream |
| `exec.cancel` | `CancelRequest` | `CancelReply` |
| `exec.status` | `StatusRequest` (empty object) | `StatusReply` |
| `workspace.prepare` | `PrepareRequest` | `PrepareReply` |
| `workspace.drop` | `DropRequest` | `DropReply` |

`StreamRecord` is internally tagged by `type`: known records are `progress`, `accepted`,
`started`, `output`, `return_result`, `return_chunk`, `return_manifest`, or
`terminal`, with fields inline beside the discriminator.
`Started` is emitted once after acceptance when the job takes runner capacity,
before its first output or terminal; a job refused before start never has one.
The runner's command timeout runs from this moment, not from acceptance. A
caller can report that the job is now running instead of waiting for capacity,
but must not start a timeout of its own from `Started`. Older runners may omit
it, so callers keep their existing behavior when it is absent. It is progress,
never a terminal record. Its `seq` counts toward the attach resume cursor;
`queue_wait_ms` is measured by the runner and `started_at_ms` is for display only.

`Progress` covers the wait before `Accepted` and queue blockers after it;
`Started` still reports when an accepted job takes capacity. A runner sends
progress only when the request set `progress: true` and it advertises `PROGRESS_CAPABILITY`
(`exec-remote-progress/v1`). A caller uses `RunRequest::with_progress(true)` only
after checking that capability, and never expects progress otherwise.
`progress()` reads the opt-in. False or absent means no progress and is omitted
on serialization, preserving today's request bytes; older runners ignore the
unknown request field.

`Progress::with_job_id` sets the optional runner ID assigned at submit (read by
`job_id()`, omitted when absent, and matching the later `Accepted.job_id`), which
a caller that has independently decided to stop may use for `exec.cancel`
before acceptance.

`Progress::new(phase, phase_elapsed_ms, detail)` returns a `Result<Progress,
ProgressDetailError>`; `phase()`, `phase_elapsed_ms()` and `detail()` read its
validated fields. `ProgressPhase` is open: `Upload`, `PlacementWait`, `Connect`
and `QueueWait` encode as `upload`, `placement_wait`, `connect` and `queue_wait`;
unknown phase strings are
retained and displayed generically. `phase_elapsed_ms` is a `u64` count of
milliseconds since the **current phase started**, not since submission. Optional
`detail` is one line of at most 120 UTF-8 bytes, with no control characters or
line breaks, including Unicode line and paragraph separators. Both construction
and decoding reject violations. Runners must not put host names, network
addresses, tenant or account identifiers, or job contents in `detail`; the types
don't check that.

After `Accepted`, `queue_wait` is sent when the blocker changes and at most once
a minute while unchanged. `with_waiting_on` and `waiting_on()` set and read an
optional open `ProgressWaitingOn`: `checkout`, `sibling_checkout`, `capacity`,
`memory`, or `checkout_disk`; unknown strings are preserved. The optional
`blocker_job_id`, set and read with `with_blocker_job_id` and `blocker_job_id()`,
names only a checkout-holding job of the same account, never another account's.
Both fields appear only with `queue_wait`; readers ignore them on other phases.
The phase and both fields are display-only, never retry, cancel or routing inputs.

Progress has no `seq` field and never advances the resume cursor. It is never
terminal. As runner rules: it is never replayed by `exec.attach`, and before
acceptance it is sent at most once per 10 s per run, only after 2 s of waiting,
except that for an
opted-in request the runner sends one record with the job ID immediately on
assignment, exempt from both timing rules; later records keep carrying the ID.
Without the opt-in, no progress is sent. Content and timing are display only:
render `detail` as plain text; never start, extend or reset a timer from progress,
and never retry or cancel because of its content or timing. See
[`CONTRACT.md`](CONTRACT.md) for
the runner/caller obligations.

`return_result` carries returned files requested through `RunRequest.return_paths`
or a file-collection failure. It appears immediately before `terminal` and only
when the request supplied a non-empty path list. See [`CONTRACT.md`](CONTRACT.md)
for the cap, capability requirement, and outcome rules.

`Output` retains its `seq`, `stream`, raw `BytePayload(Vec<u8>)`, and optional
`truncated_before_seq`. Base64 is standard and padded. A chunk may split a UTF-8
character, so decoding never converts its payload to a string.

### Stated job memory

`RunRequest::with_memory_mib` / `memory_mib()` set/read optional stated job
memory in MiB. Send it only after checking `MEMORY_CAPABILITY`
(`exec-remote-memory/v1`). Decode requires whole GiB from 1,024 MiB through
`MEMORY_MAX_MIB` (262,144 MiB); absence leaves the runner's 2 GiB per vCPU
default to the runner. `check_memory_cap` checks explicit memory against a
runner's limit and the ceiling without clamping, returning the stated option
or a submit-call `MemoryCapRefusal` detail with `field: "memory_mib"` and
numeric `max_mib`. Memory stays in the submission-key digest, so changing it
requires a new key.

`TerminalRecord` has optional `memory_stated_mib`, `memory_peak_working_mib`
(excluding file cache), `memory_over_s` (burst accounts only), and `oom_kill`.
Each has a `with_*` setter and accessor; absent values are omitted. `OomKill`
keeps its open `cause` string, with constants `OOM_KILL_CAUSE_JOB_LIMIT`,
`OOM_KILL_CAUSE_HOST_PRESSURE`, and `OOM_KILL_CAUSE_HOST_OOM`. Unknown causes
are retained. These fields apply to any execution location, independently of
hosted billing, and leave `Outcome` and `Killed` unchanged. See
[`CONTRACT.md`](CONTRACT.md) for the limit-refusal and memory-kill rules.

### Idempotent submission

A caller may set `RunRequest::with_submission_key` only after the executor
advertises `SUBMISSION_KEY_CAPABILITY` (`exec-remote-submission-key/v1`). Older
executors ignore unknown fields, so sending a key without the capability check
could start a second job. Keys are opaque caller-chosen strings of 16..=128
bytes of ASCII 0x21..=0x7e (no whitespace). `submission_key()` reads the key.
`with_resume_from_seq` / `resume_from_seq()` set/read an exclusive replay cursor:
replay starts at the first record strictly after it, or from the beginning when
absent. A cursor requires a key and the same capability check. Invalid syntax is
rejected on decode. Both fields are omitted when absent.

`Accepted::with_attached` / `attached()` report attachment to the existing
`job_id`, not a new start. False is omitted; absence means "started, or a runner
that doesn't support keys". Rely on it only after checking the capability.
`RefusalReason::SubmissionNeverAccepted` (`submission_never_accepted`) is a final
refusal only for keyed requests: nothing ran under the key and a caller may
resubmit under a new key, unlike outcome-unknown.

The executor must scope keys to the attested caller principal, durably record
them before submitting to any runner, and retain them at least as long as the
job record (24 hours today). A caller must not resubmit an unresolved key after
that window: an executor that forgot it cannot distinguish a retry from new work.
Resubmissions must carry the same caller-supplied request except for the cursor
and `progress`; the executor clears both before comparing an RFC 8785 canonical
request digest, since progress does not change what runs. The digest never covers
a derived snapshot or bundle. A mismatch is `request_rejected` with `refusal_detail`
`submission_key_mismatch`. See [`CONTRACT.md`](CONTRACT.md) for the covered fields,
principal isolation, and unchanged expired-replay rules.

### Network access

A caller asks for `RunRequest::with_network(Network::Outbound)` or
`RunRequest::with_network(Network::Offline)`. Without either, the settings of the
caller's Remote Builds decide, and they can make Linux jobs online by default. A
build server that gets a request without the field runs the job offline.
`Network::Outbound` serializes as `"outbound"` and means the job may open outbound
connections to the internet, for example to install packages. It never grants
access to the caller's machine or local network; the runner must enforce that
isolation. `Network::Offline` serializes as `"offline"`: no internet access for this
job, whatever the settings say, and never upgraded. The caller's Remote Builds
settles it and sends the job on without the field; `Accepted.network` stays absent.
This crate only carries the request and acknowledgement.

The runner reports the access actually granted through `Accepted::with_network`.
If a caller asked for `Outbound` and `Accepted.network` is not `Some(Outbound)`,
the job runs offline. `None` means the runner predates the field, not that access
was granted. Both fields are omitted when absent, preserving existing bytes.

Future strings round-trip as `Network::Unknown(String)`. A runner receiving an
unrecognised request must refuse before start with the non-transient
`RefusalReason::NetworkUnsupported` (`"network_unsupported"`), never downgrade or
upgrade access. A job granted outbound access may have had outside effects, so
the caller must not automatically start it again after an unknown outcome.
Capability-gated resubmission under the same retained key attaches to the
existing job instead of rerunning it.

### Execution platform

`RunRequest::with_platform` requests `Platform::Linux` (`"linux"`),
`Platform::Windows` (`"windows"`) or `Platform::Macos` (`"macos"`). An absent
platform means Linux and is omitted
from the request, preserving bytes for existing callers. Unknown platform strings
round-trip as `Platform::Unknown`.

A runner that understands this field always acknowledges the platform it will
actually use in `Accepted.platform`. An older runner may ignore the request field
and omit the acknowledgement. If a caller requested a non-Linux platform, it
must cancel the job and must not trust its result unless `Accepted.platform`
exactly matches the request. Unknown or unavailable platforms are refused before
start with `RefusalReason::PlatformUnsupported` (`"platform_unsupported"`); the
requested platform's wire name is reported in `refusal_detail`.

### Placement display

`Accepted.placement` is optional, display-only placement. Never use it as an
input to routing, retry or any decision. `None` means the runner didn't report
a placement, which includes every older runner. The field is omitted when absent.
Use `Accepted::with_placement(Placement::new(provider).with_host(host))` to report
both members, or omit `with_host` when the host is not reported;
`Accepted::placement` returns the optional report.

`Placement.provider` is an open string: the defined values are `"first_party"`
(the fleet's own servers) and `"overflow"` (rented overflow capacity); readers
show unknown values verbatim. `Placement.host` is the server's host name,
absent and omitted when not reported (overflow placements don't report one).

### Returned files

`RunRequest::with_return_paths` requests files relative to `cwd`; the empty list
is omitted and disables `return_result`. The optional `return_max_bytes` cap
defaults to `RETURN_MAX_BYTES_CAP` (262,144 bytes). Without `return_chunked`, a
larger request must be rejected as `invalid_params` naming that field. See
[`CONTRACT.md`](CONTRACT.md) for
the capability check required before sending paths, the stream ordering, and
the outcome rules.

#### Chunked returned files

For more than 262,144 bytes, a caller sets `RunRequest::with_return_chunked(true)`,
but only for a runner that advertises `RETURN_CHUNKED_CAPABILITY`
(`"exec-remote-return/v2"`). The cap then defaults to
`RETURN_CHUNKED_MAX_BYTES_CAP` (10 MiB). Instead of one `return_result`, the
runner sends the files' bytes as `ReturnChunk` records of at most
`RETURN_CHUNK_MAX_BYTES` (524,288) bytes each, grouped by path and contiguous,
followed by one `ReturnManifest` immediately before `terminal`. The manifest
has one `ReturnManifestEntry` per requested path: returned with its size and
SHA-256, or failed with a `ReturnPathsFailureCause` (now including `read_error`
and `expired`).

**Capability gate:** send an explicit `return_max_bytes` above 10 MiB only with
`return_chunked` to a runner advertising `RETURN_LARGE_CAPABILITY`
(`"exec-remote-return/v3"`). V3 implies v2 and accepts every v2 request unchanged.
It permits explicit caps up to the runner's own limit, at most
`RETURN_LARGE_MAX_BYTES_CAP` (134,217,728 bytes, 128 MiB). Older runners refuse
rather than clamp. Defaults remain 10 MiB chunked and 256 KiB legacy even on v3;
the maximum chunk payload remains 512 KiB and returned-file record shapes are
unchanged.

Runners call `check_return_cap(&RunRequest, runner_max: u64) -> Result<u64,
ReturnCapRefusal>` before accepting or starting a job. A v2-only runner passes
10,485,760; a v3 runner passes its own limit. The helper returns the effective
cap or typed JSON detail for the submit call's `invalid_params` error, for
example `{"field":"return_max_bytes","max_bytes":10485760}`. Such a refusal
has no job ID and proves the request never started; it is not a terminal
refusal and does not change any earlier job's outcome. `max_bytes()` is `None`
for older error details that omit the limit; callers then assume the v2
chunked cap unless the runner advertises v3. Unknown detail fields are ignored.

Since 0.2.12, optional `ReturnManifestEntry::with_chunks` / `chunks()` counts
the records originally sent per path; producers supply it on every entry or none.

`ReturnAssembler` is a pure checker for this stream. Feed it each chunk with
`accept_chunk`, which returns the bytes to write, then the manifest with
`finish`, which returns a `VerifiedReturn` per path. Place a file only when
`finish` reports it returned; on a `ReturnStreamError`, discard every received
byte. A replay after the runner's retention window carries no chunks, but keeps
the original counts. Use `finish_expired_replay(manifest, last_output_seq)` to
verify that its `seq` gap equals their sum; older manifests without counts keep
the unverified gap rule. Normal `finish` checks each supplied count against the
received chunks, including paths that ended `read_error`. Mixed manifests are
refused by either method. See [`CONTRACT.md`](CONTRACT.md) for the full rules.

Large returns are retained and replayed in the same job record stream, including
reattachment with `resume_from_seq`. After the returned bytes expire, replay marks
each file failed `expired`; after the job's history expires, reattach gets the
`history_expired` outcome. Neither is permission to rerun the command. Disk
reservation and retention remain the runner's responsibility.

### Recovery and request refusals

- `RefusalReason::LostToRestart` (`"lost_to_restart"`): an admission that had not
  started was lost during runner recovery. The caller may resubmit fresh under
  its own time budget. The tag alone does not prove the job never started; that
  guarantee comes only from the existing refused-before-start contract.
- `RefusalReason::RequestRejected` (`"request_rejected"`): the operation or its
  parameters are not permitted. Correct or avoid the request rather than retry
  it unchanged. `refusal_detail` carries the specific code, for example
  `prepare_unsupported` or `direct_timeout_refused`.
- `RefusalReason::RunnerAuthenticationFailed`
  (`"runner_authentication_failed"`): the executor could not authenticate the
  job to its runner because credentials were unavailable, a grant was refused,
  the agent or signing failed, or SSH configuration was invalid. The job's caller
  cannot fix this, and a retry is not expected to help. `refusal_detail` carries
  a safe fault code, never credential material.

These descriptions do not add retry policy to the types. Refusal detail remains
human-only: callers may quote it verbatim but must never parse it for decisions.
Older readers retain these tags as `RefusalReason::Unknown(String)`, preserving
the raw strings on serialization; all existing tags and wire shapes are unchanged.

### Terminal reports

`TerminalRecord.last_seq: Option<u64>` (`with_last_seq` and an accessor) is
omitted when absent. It reports the highest `seq` of any sequenced record the
job emitted on its stream before terminal: `started`, `output`, `return_result`,
`return_chunk`, `return_manifest`, and any unknown or future record carrying
`seq`. No numbering base is promised.

A producer that reports `last_seq` sets it on every terminal of a job
that emitted at least one sequenced record. It omits the field only when
it does not know, or the job emitted none (the job never started and the
terminal carries `ran: none`). `None` means unknown, or never started,
never "ran with no output".

With `Some(n)`, a reader that received every record with seq up to `n`
has the whole stream. Records below an output chunk's
`truncated_before_seq` were dropped by retention: known truncation, not
a gap. Apart from that known truncation, a reader whose highest received
seq is below `n` has missed records.

The terminal's `ran`, `tree_hash`, and `workspace_changes` are explicit `Option`s
and always serialize, including as JSON null. `Some(Ran::None)` encodes the
string `"none"`, not null. Null workspace changes mean unavailable information;
an empty array means known absence of changes. `killed`, `pipestatus`, and request
scheduling overrides are omitted when absent. Repository status availability
fields likewise emit explicit nulls.

The terminal also carries three optional reports of state **on the server, not
copied back**:

- `git_state_changed: Option<GitStateChange>`: before/after commit IDs, symbolic
  refs (null when detached), index tree IDs, and stash counts. Commit and index
  IDs are nullable when unavailable. `GitStateChange::changed()` compares all
  four before/after pairs, including availability differences.
- `untracked_files: Option<UntrackedFiles>`: new untracked, non-ignored `paths`
  and an explicit `truncated` flag. Producers should cap the list at 100 paths.
- `ignored_writes: Option<IgnoredWrites>`: total `count` and capped `sample_paths`
  for ignored writes outside `target/`, `node_modules/`, and `dist/`. Producers
  should cap the sample at 20 paths, not the total count.

Absent reports decode as `None` and are omitted on serialization. `None` means
**not reported**, never "nothing changed". A reporting runner must send all three
fields, even with equal before/after Git values, an empty untracked list with
`truncated: false`, or a zero ignored-write count and empty sample. The runner,
not these types, enforces caps and exclusions. Consumers must not assume that
remote commits, staged changes, or generated files are present locally.

`TerminalRecord.source_read_only` (`with_source_read_only` and an accessor) is
the runner's source-write-protection report: `true` if the files Git tracks in
the job's source tree were read-only while it ran, `false` if not, absent if not
reported. A supporting runner sends it for every job that ran. See the
contract's source-write-protection section.

Hosted execution may additionally report `TerminalRecord.hosted` with its
placement and billed virtual-CPU milliseconds. Billing is absent while pending;
build-server jobs omit this field.

Public named structs and enums are `#[non_exhaustive]`. Construct structs with
`new`, then use `with_*` setters for optional fields, or deserialize them. Fields
generally remain public for inspection and mutation; `Progress` keeps its fields
private so construction and decoding always validate detail. `Uuid` is re-exported
from uuid major version 1, with only serde support enabled: syntax is validated on decode, while
UUID generation, version and retention policy belong to the executor.

## Additive decoding and outcome safety

Unknown object fields are ignored. **Every enum a caller receives decodes unknown
tags into a catch-all with a stated grading:**

| Enum | Catch-all | Caller grading |
|---|---|---|
| `RefusalReason` | `Unknown(String)` | Inside `refused_before_start`, the command still did not start. |
| `Network` | `Unknown(String)` | Never assume outbound access from an unknown acknowledgement. Runners must refuse unknown requests before start. |
| `Platform` | `Unknown(String)` | Runners must refuse unknown requests before start. Callers requesting non-Linux platforms must require an exact acknowledgement or cancel without trusting the result. |
| `ProgressPhase` | `Unknown(String)` | Display only; show unknown phases generically. Never change timers or retry/cancel decisions. |
| `Outcome` | `Unknown { kind: String }` | Grade like `outcome_unknown`: never assume the command did not run, and never re-run it locally. |
| `StreamRecord` | `Unknown { kind: String, seq: Option<u64> }` | Skip and keep reading; count its seq toward the resume cursor; never treat it as terminal. |
| `Killed` | `Unknown(String)` | The command was killed for a reason this version does not recognise. |
| `Ran` | `Unknown(String)` | Never treat as `Ran::None`: the command may have run. Grade like `outcome_unknown` for re-run decisions; never re-run it locally. |
| `OutputStream` | `Unknown(String)` | Deliver the chunk's bytes and seq; only the stream label is unknown. |
| `ReturnPathsFailureCause` | `Unknown(String)` | Preserve an unrecognized cause; the returned-file failure remains readable. |
| `PrepareOutcome` | `Unknown { kind: String }` | Never treat the workspace as prepared or run against it on that basis. |
| `RebuildResult` | `Unknown(String)` | Informational only. |

For an unknown stream record, **skip it and keep reading; count its seq toward
the resume cursor (`AttachRequest::from_seq`); never treat it as terminal**. If
the stream ends without a known terminal record, get the job's outcome from
`exec.status` or `exec.attach` rather than waiting forever, and grade it
outcome-unknown until one arrives. Advancing past a skipped sequence prevents
reattach from replaying from before it forever or reporting a false gap. A
present `seq` must be a `u64`; a non-`u64` value, including null, is a decode error.
An expired history is also not a refusal and must never trigger resubmission.

Each catch-all re-serializes the same raw tag. Unknown stream records also
re-serialize `seq` when present; other unknown fields are ignored, not retained.
Only an unrecognised tag enters a catch-all: known tags with missing or malformed
required fields remain errors, as does invalid base64. String enums still
require strings, not objects or arrays carrying a tag. Non-exhaustiveness is a
Rust API compatibility rule, not permission to treat malformed known records as
future variants. The string-owning catch-alls mean `Killed`, `Ran`, `OutputStream`,
and `RebuildResult` implement `Clone`, not `Copy`.

These are the caller-side shapes of the executor's protocol. The executor's own
codec rejects unknown enum tags; the catch-alls above deliberately extend
decoding for callers while preserving every known wire shape. The executor's
runner frames (`Run`, `Prepare`, `Frame`, bundle manifests,
repository candidates, sibling snapshots, wire `Refusal`, withdrawal outcomes,
heartbeats and `prepare_accepted`) are not part of this crate. `StatusRequest`
makes the no-arguments caller operation explicit; the runner codec represents it
as the unit `Frame::Status` variant instead.

## Golden vectors

`test-vectors/exec-remote-v1/` holds the golden cases a caller decodes: each is
a canonical JSON `.jcs` file with a `.sha256` of its bytes. They are copied byte
for byte from the executor's own test corpus, so caller and executor pin the
same bytes:

- **20 outcomes**: complete `{request, stream}` cases covering every known
  original outcome/refusal reason, both kills, pipeline status, lost running/queued jobs,
  and pre-snapshot rejection.
- **14 replies**: prepare (success plus seven refusal reasons), drop, cancel,
  and status, including absent workspaces, cold generations and an unreachable
  server.

Thirty-six **crate-local additions** were written in this crate, rather than copied byte for byte from the executor's own test vectors described above. They cover the cases below:

- `outcomes/crate-local-network-outbound`: an outbound request and acknowledged
  grant; 0.2.4-shaped request and accepted decoders ignore the additive fields.
- `outcomes/crate-local-unknown-network`: a future network string retained as
  `Unknown`, with a before-start refusal rather than an offline downgrade.
- `outcomes/crate-local-network-unsupported`: the known `network_unsupported`
  refusal reason for a runner that cannot grant the requested access.
- `outcomes/crate-local-platform-linux`, `outcomes/crate-local-platform-windows`
  and `outcomes/crate-local-platform-macos`: explicit platform requests and
  acknowledgements.
- `outcomes/crate-local-platform-unsupported`: a Windows request refused before
  start, with its wire name in `refusal_detail`.
- `outcomes/crate-local-unknown-platform`: an unrecognised platform retained on
  the request and refused before start with its wire name in `refusal_detail`.

- `outcomes/crate-local-unknown-refusal`: a before-start refusal carrying the raw
  `future_refusal` reason tag.
- `outcomes/crate-local-unknown-outcome`: the raw `future_outcome` terminal kind,
  without claiming a before-start guarantee.
- `outcomes/crate-local-unknown-stream-record`: `future_record` with seq 7,
  skipped while advancing the resume cursor, followed by a known terminal.
- `outcomes/crate-local-return-result-files`: a successful `return_result` with
  two base64 files immediately before terminal.
- `outcomes/crate-local-return-result-over-cap`, `-missing`, `-escape`,
  `-not-regular`, and `-frame-limit`: each known file-collection failure cause,
  while the command's terminal outcome remains successful.
- `outcomes/crate-local-return-result-unknown-cause`: an open-ended failure cause
  retained as `Unknown`.
- `outcomes/crate-local-unknown-killed`: a killed command with the unknown
  `future_kill` reason.
- `outcomes/crate-local-unknown-ran`: the `future_location` execution location,
  never a guarantee that the command did not run.
- `outcomes/crate-local-unknown-output-stream`: `future_stream`, retaining the
  chunk's raw bytes and seq.
- `replies/crate-local-unknown-prepare-outcome`: `future_prepare`, never proof
  that the workspace is prepared.
- `replies/crate-local-unknown-rebuild-result`: the informational `future_result`
  rebuild status.
- Six `outcomes/crate-local-server-reports-*` cases: `all`, `older-runner`,
  `unknown-fields` (inside each new struct), `detached-head`,
  `truncated-untracked`, and `unchanged` (all reports present with no changes).

- `outcomes/crate-local-refusal-hints` and
  `replies/crate-local-prepare-refusal-hints`: optional refusal detail and retry
  hints on the terminal and prepare containers, accepted by 0.2.2 decoders.
- `outcomes/crate-local-runner-draining` and `outcomes/crate-local-runner-disk-full`:
  the newly recognised transient refusal reasons.
- `outcomes/crate-local-lost-to-restart`, `outcomes/crate-local-request-rejected`,
  and `outcomes/crate-local-runner-authentication-failed`: the recovery, request
  rejection, and runner authentication refusals, with human-only detail codes
  where reported. An older reader retains their reason strings as `Unknown`.

Totals: **54 outcome pairs and 17 reply pairs**. Runner `frames/` and pretty
`.json` copies are intentionally excluded. The vector README documents their
encoding. Tests enumerate the entire corpus, hash each `.jcs` file's actual
bytes, and round-trip every case through typed values to the same independent
RFC 8785 canonical bytes. The nested-unknown-fields input re-encodes to the
separately pinned `all` case, dropping only unknown fields. The vectors and tests
are included in the package.

`test-vectors/exec-remote-v1/return-chunked/` holds 25 more crate-local cases
for chunked returned files, in the same `.jcs`/`.sha256` format. Each is a
record sequence with the requested paths, the cap, and the result
`ReturnAssembler` must reach: thirteen accepted streams and twelve refusals,
each checked by its own test. `SHA256SUMS` pins the chunked `.jcs` files as well
as their individual `.sha256` companions. The vector README lists them.

`test-vectors/exec-remote-v1/submission-key/` adds four invented-value cases:
`request-resume`, `attached`, `submission-never-accepted`, and
`submission-key-mismatch`. Each has a `.jcs` request/stream object and a
`.sha256` companion; the directory's `SHA256SUMS` pins both. Tests check the
inventory, hashes and typed canonical round-trips without changing older vectors.

`test-vectors/exec-remote-v1/progress/` adds thirteen crate-local cases: each known
phase, an unknown phase, an unknown queue-wait reason, no detail, an optional job
ID, exactly 120 bytes of detail, an opted-in
request, and three malformed records (121-byte detail, newline detail, non-`u64`
phase time). Each has a `.sha256` companion and is pinned by the folder's
`SHA256SUMS`. Valid requests and records round-trip byte for byte; malformed
known progress records must fail decoding rather than becoming `Unknown`.

`test-vectors/exec-remote-v1/memory/` adds eleven stated-memory cases: an exact
request, three syntax refusals, a numeric runner-limit refusal, terminal memory
measurements, each named memory-kill cause, an unknown cause, and an older terminal
shape. Each `.jcs` has a `.sha256` companion and both are pinned by `SHA256SUMS`.
Tests preserve unknown causes and old wire bytes and keep memory in the
submission-key digest.

`test-vectors/exec-remote-v1/return-large/` adds cap admission cases for v2-only
and v3 runners, an older error without a stated limit, unchanged defaults, and
retained and expired replays after `resume_from_seq`. Each `.jcs` has a `.sha256`
companion and both are pinned by `SHA256SUMS`. Tests read every case, compare cap
decisions and numeric error detail, and verify replay with `ReturnAssembler`.

## Verification

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo publish -p cortexkit-exec-remote-types --dry-run --locked
```
