# exec-remote/v1 caller vectors

The `replies/` and `outcomes/` `.jcs`/`.sha256` pairs are the executor's own
golden cases for what a caller receives, copied byte for byte so both sides
pin the same bytes. The thirty-six `crate-local-*` cases documented below were
written in this crate rather than copied from the executor's vectors, to pin
caller-side cases the executor's set does not cover. The following encoding and shape rules
cover the caller corpus; executor-to-runner frames are not included.

## Encoding

The discriminator is `type`; fields live inline beside it. Unknown object fields
are ignored. `bytes` uses standard padded base64, including non-UTF-8 payloads.
`job_id` and `transfer_id` are UUIDv7 strings. The types validate UUID syntax;
mint-time/retention and UUID-version policy belong to the executor.

Each case has an RFC 8785 `.jcs` (no newline), and a lowercase 64-character
`.sha256` over its actual `.jcs` bytes (no newline). This corpus contains ASCII
strings and small integers only. The Rust golden test uses an independent RFC
8785 implementation, checks SHA-256, decodes every request/reply, and requires
re-encoding to preserve every declared field. The nested-unknown-fields input
re-encodes to the separately pinned `all` report, dropping only unknown fields.
Git must not convert line endings
in the canonical bytes or digests.

## Shapes

- `outcomes/`: `{request, stream}` with the caller's env and the complete reply
  stream. The 20 copied cases cover the original known outcomes/reasons, both kills,
  pipeline status, lost running and queued jobs, and pre-snapshot rejection. No
  `accepted` precedes the `runner_full` terminal. Exactly one terminal ends each
  stream.
- `replies/`: 14 caller-facing prepare, drop, cancel, and status values without a
  wire frame discriminator. Includes all seven prepare refusal reasons, absent
  workspaces, cold generations and an unreachable server.

The caller's `RunRequest` has optional queue wait and sibling canonical paths;
it cannot supply IDs, snapshots, hashes or bundles. The terminal's `outcome` is
an object discriminated by `type`; exit/signal carry `code`/`signal`, refusals
carry `reason`. `ran`, `tree_hash`, and `workspace_changes` are always emitted,
explicitly null where unavailable. `workspace_changes` is an array only for
`ran: remote`. `killed` and `pipestatus` are omitted when absent.
`outcome_unknown` can describe either a previously running or a queued job;
neither is a before-start proof.

`cancel_reply {job_id}` acknowledges durable idempotent cancellation, including
an unknown-ID tombstone; the terminal is replayed on run/attach, not this reply.
`drop` uses `workspace_key`; its reply has `dropped` and `cancelled_jobs`.
Status has `queue_depth`, `running_jobs: [{job_id, workspace_key, weight}]`
(including `base:` pseudo-keys), `server_reachable`, `repositories`, and
`rustc_version`. Repository entries have `repository_root`, nullable
`warm_target_age_s`, nullable `published_commit`, and nullable
`last_rebuild_result: building|ok|failed` (null before any rebuild).

## Crate-local additions

These thirty-four outcome cases (68 files: one `.jcs`/`.sha256` pair each) and
three reply cases (six files) extend the caller corpus described above. The
resulting corpus contains 54 outcome cases and 17 reply cases:

- `outcomes/crate-local-network-outbound`: a request with `network: "outbound"`
  and an `accepted` record acknowledging `network: "outbound"`. The runner must
  isolate internet access from the caller's machine and local network. Callers
  cannot assume outbound access without `Some(Network::Outbound)` in the
  acknowledgement, and must not automatically rerun after an unknown outcome
  because a network-enabled job may have had outside effects.
- `outcomes/crate-local-network-offline`: a caller's request with `network: "offline"`
  and an `accepted` record without `network`: the job runs without internet access.
  Callers send it to their own Remote Builds; a build server gets the request without
  the field.
- `outcomes/crate-local-unknown-network`: `network: "future_network"` retained as
  `Network::Unknown`, with `network_unsupported` refusal before start. A runner
  must refuse unrecognised network requests rather than downgrade or upgrade them.
- `outcomes/crate-local-network-unsupported`: an outbound request refused before
  start with the known, non-transient `RefusalReason::NetworkUnsupported`.
- `outcomes/crate-local-platform-linux`, `outcomes/crate-local-platform-windows`
  and `outcomes/crate-local-platform-macos`: explicit platform requests and
  acknowledgements. Runners report the platform
  they actually use; callers requesting a non-Linux platform must require an exact
  acknowledgement or cancel without trusting the result.
- `outcomes/crate-local-platform-unsupported`: a Windows request refused before
  start with `platform_unsupported` and the requested wire name in
  `refusal_detail`.
- `outcomes/crate-local-unknown-platform`: an unrecognised platform retained on
  the request and refused before start with its wire name in `refusal_detail`.
- `outcomes/crate-local-return-result-files`: two requested cwd-relative files
  with standard padded base64 data and their SHA-256 digests, returned directly
  before the terminal record.
- `outcomes/crate-local-return-result-executable`: a plain returned file with
  `executable: true`.
- `outcomes/crate-local-return-result-over-cap`, `-missing`, `-escape`,
  `-not-regular`, and `-frame-limit`: each known collection failure cause. The
  terminal exit remains successful because file collection does not change the
  command outcome.
- `outcomes/crate-local-return-result-unknown-cause`: an unrecognized cause
  retained as `ReturnPathsFailureCause::Unknown`.

Absent network fields preserve the existing `outcomes/exit` bytes. Tests also
decode the outbound request and accepted record with shapes mirroring 0.2.4 and
compare their re-encoding to those records in the existing `exit` vector. Older
decoders ignore the additive fields; an absent request remains offline, while an
absent acknowledgement means the runner predates the field, not access granted.

- `outcomes/crate-local-unknown-refusal`: `refused_before_start` with reason
  `future_refusal`, decoded as `RefusalReason::Unknown` while retaining the
  guarantee that the command did not start.
- `outcomes/crate-local-unknown-outcome`: type `future_outcome`, decoded as
  `Outcome::Unknown`. Callers grade it exactly like `outcome_unknown`: never
  assume the command did not run, and never re-run it locally.

- `outcomes/crate-local-unknown-stream-record`: type `future_record` with seq 7,
  decoded as `StreamRecord::Unknown { kind, seq }`, followed by a known terminal.
  Skip it and keep reading; count its seq toward the resume cursor
  (`AttachRequest::from_seq`); never treat it as terminal. If the stream ends
  without a known terminal record, get the job's outcome from `exec.status` or
  `exec.attach` rather than waiting forever, and grade it outcome-unknown until
  one arrives.
- `outcomes/crate-local-started`: an `accepted`, `started` (seq 7), and terminal
  sequence. `Started` is emitted when the queued job takes capacity; its queue
  wait is runner-measured and its start time is display-only. The runner's
  command timeout runs from this moment, not acceptance. Callers may report the
  job is running but must not start their own timeout from it. Older runners may
  omit the record; it is progress, never terminal. A 0.2.3-shaped decoder sees
  it as an unknown record and retains seq 7 for the resume cursor.
- `outcomes/crate-local-last-seq`: a terminal received on late attach reports
  `last_seq: 7` even when no sequenced records were replayed. A reader whose
  highest received seq is below 7 can detect missing records. Older terminal
  decoders ignore the additive field.
- `outcomes/crate-local-unknown-killed`: reason `future_kill`, decoded as
  `Killed::Unknown`. The command was killed for an unrecognised reason.
- `outcomes/crate-local-unknown-ran`: location `future_location`, decoded as
  `Ran::Unknown`. Never treat it as `Ran::None`: the command may have run. Grade
  it like `outcome_unknown` for re-run decisions; never re-run it locally.
- `outcomes/crate-local-unknown-output-stream`: label `future_stream`, decoded as
  `OutputStream::Unknown`. Deliver the chunk's bytes and seq despite the unknown
  stream label.
- `replies/crate-local-unknown-prepare-outcome`: type `future_prepare`, decoded as
  `PrepareOutcome::Unknown`. Never treat the workspace as prepared or run against
  it on that basis.
- `replies/crate-local-unknown-rebuild-result`: status `future_result`, decoded as
  `RebuildResult::Unknown`. Informational only.

Six outcome cases in `outcomes/` (named `crate-local-server-reports-*`) pin optional terminal reports
of server state that is not copied back:

- `all`: changed commit, ref, index tree and stash count; two new untracked
  paths; a total of 25 ignored writes with a two-path sample.
- `older-runner`: all three reports absent, each decoding as `None` (not
  reported, never proof that nothing changed).
- `unknown-fields`: the same known data as `all`, with `future_extension`
  inside each new report struct. Unknown fields are tolerated and dropped on
  serialization; the expected canonical output is the independently pinned
  `all` vector, not a re-encoding used as its own oracle.
- `detached-head`: explicit null before/after refs and an unavailable index
  tree before execution, while commit IDs still differ.
- `truncated-untracked`: two sampled paths with `truncated: true`, representing
  a producer choosing a smaller cap than the recommended 100 entries.
- `unchanged`: equal Git before/after values, an empty untracked list with
  `truncated: false`, and zero ignored writes with an empty sample. A reporting
  runner emits these reports even when nothing changed.

`GitStateChange` carries nullable `head_before`/`head_after`,
`ref_before`/`ref_after`, and `index_tree_before`/`index_tree_after`, plus u32
`stash_count_before`/`stash_count_after`. `UntrackedFiles` carries `paths` and
`truncated`. `IgnoredWrites` carries the u64 total `count` and `sample_paths`.
Producers should cap untracked paths at 100 and ignored-write samples at 20;
ignored writes exclude `target/`, `node_modules/`, and `dist/`. These types only
carry the data; the runner enforces caps and exclusions.

Four vector pairs (each a `.jcs` canonical record and its `.sha256`) fix the exact bytes of the optional refusal fields and of the two newly recognised refusal reasons:

- `outcomes/crate-local-refusal-hints`: the existing `runner_full` terminal record (a refused-before-start outcome) with
  a verbatim `refusal_detail` and `retry_after_ms: 250`.
- `replies/crate-local-prepare-refusal-hints`: the existing `prepare-unreachable`
  reply with a verbatim `refusal_detail` and `retry_after_ms: 500`.
- `outcomes/crate-local-runner-draining` and `outcomes/crate-local-runner-disk-full`:
  `runner_draining` and `runner_disk_full`, each decoded to its known variant and
  round-tripped through the public string conversions.

Three more outcome pairs pin additive refusal reasons:

- `outcomes/crate-local-lost-to-restart`: `lost_to_restart`, an admission lost
  during runner recovery before it started. The before-start guarantee comes
  from `refused_before_start`, not from the reason tag alone.
- `outcomes/crate-local-request-rejected`: `request_rejected`, with the specific
  human-only detail code `direct_timeout_refused`.
- `outcomes/crate-local-runner-authentication-failed`:
  `runner_authentication_failed`, with the safe human-only fault code
  `credentials_unavailable`, never credential material.

All three decode to known variants and round-trip their wire strings. A reader
with only the older refusal match arms keeps these strings as `Unknown`.
Existing vector pairs are unchanged.

Removing both metadata fields from the hint vectors produces the unchanged
`outcomes/runner_full` and `replies/prepare-unreachable` bytes. Tests also decode
the hint vectors with structs mirroring the 0.2.2 container shapes and compare
their output to those older vectors. Optional fields are ignored by old decoders.
Producers must keep detail within `REFUSAL_DETAIL_MAX_BYTES` (1024 UTF-8 bytes)
without secrets or credentials; decoders retain longer values. Callers may quote
detail but must never parse it. Only for `refused_before_start`, callers may use
the retry hint, waiting at most the smaller of the hint and their remaining budget.

Every enum a caller receives decodes unknown tags into a catch-all with a stated
grading. Each catch-all round-trips its raw tag; unknown stream records also
retain and round-trip `seq` when present. A present non-`u64` seq (including null)
is a decode error. Other unknown fields are ignored. Known tags with malformed or
missing required fields still fail, and string enums still reject non-string
wire shapes.

## Chunked returned files

`return-chunked/` holds 26 crate-local cases for `RunRequest.return_chunked`,
in the same `.jcs`/`.sha256` format. Each case is an object with:

- `return_paths` and `cap_bytes`: the requested paths and the effective cap,
  the arguments to `ReturnAssembler::new`.
- Optional `last_output_seq`: selects `finish_expired_replay` instead of
  `finish`, supplying the job's last output sequence for gap verification.
- `records`: the stream records in order, ending with `terminal`. Every record
  round-trips byte for byte through `StreamRecord`.
- `expect`: the assembler's result. Either `{files: [...]}`, one entry per
  requested path with its `path_index` and `path`, plus `size`, `sha256` and the
  base64 `data` the caller writes for a returned file, or `cause` and optional
  `size` for a failed one. Or `{error: {code, path_index, offset?}}`, where
  `code` is `ReturnStreamError::code()` for the first error the stream raises;
  `offset` is present for errors raised by a chunk.

All records use `job_id` `0192a64a-1234-7000-8000-000000000001`. Chunks are
smaller than the 524,288-byte maximum except in `refuse-chunk-too-large`.
`return-chunked/SHA256SUMS` lists each `.jcs` and `.sha256` file's digest with
paths relative to that directory; tests check its exact inventory and hashes.

Accepted streams:

- `two-files-one-empty`: two returned files; the zero-byte one has no chunks.
- `two-files-executable-and-non-executable`: two returned files whose manifest
  entries report `executable: true` and `executable: false`, respectively.
- `three-chunks-short-last`: one file in chunks of 4, 4 and 2 bytes.
- `failed-missing`, `failed-not-regular`, `failed-escape`, `failed-over-cap`:
  one returned file and one failed path per cause. The over-cap entry carries
  its size and has no chunks.
- `read-error-after-chunks`: a path ends `read_error` after two chunks, whose
  bytes are discarded, followed by a returned path.
- `replay-retained` and `replay-expired`: the same job replayed while its bytes
  are kept and after they expired. Both show `started` at seq 1 and `output` at
  seq 2. The retained replay has chunks at seqs 3-5 and the manifest at 6. The
  expired replay has no chunks, so its seq jumps from 2 to the manifest at 6;
  the returned entry becomes `expired` with its original size, the `missing`
  entry keeps its cause, and `total_bytes` is 0.
- `unknown-cause-discards-chunks`: chunks followed by a failed entry with the
  unrecognised cause `future_cause`, discarded without an error.
- `replay-retained-counted` and `replay-expired-counted`: copies of the legacy
  replay cases with `chunks` 3 and 0 on their entries. The expired replay keeps
  those original counts; the seq gap from output 2 to manifest 6 skips exactly
  three records, even though the original chunks were only 4, 4 and 2 bytes.
- `read-error-after-chunks-counted`: the partial-read case with counts 2 for
  the failed path and 1 for the returned path. Legacy vectors remain unchanged.

Refusals, each by its error code:

- `refuse-offset-gap` and `refuse-offset-overlap`: `non_contiguous`.
- `refuse-interleaved-paths`: `path_out_of_order`.
- `refuse-chunk-too-large`: `chunk_too_large` (524,289 zero bytes).
- `refuse-empty-chunk`: `empty_chunk`.
- `refuse-path-index-out-of-range`: `path_index_out_of_range`.
- `refuse-digest-mismatch`: `digest_mismatch`.
- `refuse-size-mismatch`: `size_mismatch`.
- `refuse-path-not-echoed`: `path_not_echoed` (`./dist/app.bin` for
  `dist/app.bin`).
- `refuse-chunks-before-over-cap`: `chunks_for_failed_path`.
- `refuse-total-over-cap`: `over_cap`, raised by the chunk that passes the cap.
- `refuse-chunk-count-mismatch`: `chunk_count_mismatch`, because the manifest
  declares 3 chunks but only 2 arrived (with the correct bytes and digest).

## Stated job memory

`memory/` holds eleven crate-local cases with invented paths and job IDs. Each
RFC 8785 `.jcs` has no trailing newline and a `.sha256` companion;
`memory/SHA256SUMS` pins both. Typed tests check the complete inventory, hashes,
canonical bytes, admission decisions, and terminal round-trips.

- `request-memory`: a request stating 8,192 MiB (8 GiB). The sample holds only
  the request; a caller sends one only after checking that the runner
  advertises `exec-remote-memory/v1` (CONTRACT.md). Tests also pin its exact
  ordinary JSON bytes.
- `refuse-not-whole-gib`, `refuse-below-minimum`, `refuse-over-ceiling`: request
  decode refusals for 1,025, 0, and 263,168 MiB. Each envelope carries the raw
  `request` and an expected `invalid_params` error naming `memory_mib`.
- `refuse-runner-limit`: the return-cap sample layout (`capabilities`,
  `runner_max`, `request`, `expect`) with 32,768 MiB requested against a
  16,384 MiB runner limit. The submit-call `invalid_params` detail is exactly
  `{"field":"memory_mib","max_mib":16384}`, with no job ID.
- `terminal-memory`: stated memory 8,192 MiB, peak working memory 9,000 MiB
  excluding file cache, and three seconds above stated memory on a burst account.
- `oom-job-limit`, `oom-host-pressure`, `oom-host-oom`, `oom-unknown-cause`:
  terminal records with `oom_kill.cause` set to each named cause or
  `future_memory_cause`. The unknown string is retained unchanged.
- `terminal-older-shape`: a terminal record without any memory fields, which
  decodes with all four absent and re-encodes without adding them.

Absence of request memory leaves the 2 GiB per vCPU default to the runner.
The submission-key tests separately show that memory changes the request digest,
while display-only progress and the replay cursor do not.

## Large returned files

`return-large/` holds 14 crate-local cases for `exec-remote-return/v3`, using
invented paths and job IDs. Each `.jcs` has a `.sha256` companion;
`return-large/SHA256SUMS` pins both. Tests read every case, compare cap decisions
with the independently pinned expectation, and round-trip typed canonical bytes.

Cap cases contain `capabilities`, the runner's `runner_max`, a `request`, and
`expect`: either `{cap_bytes}` or `{error: {code: "invalid_params", detail:
{field: "return_max_bytes", max_bytes?}}}`. These errors are submit-call
refusals before job acceptance, not terminal records, and have no job ID.

- `older-refuse-over-cap`: a pre-0.2.16 v2-only peer refuses 10,485,761 bytes
  without stating `max_bytes`; decoding reads its limit as not stated.
- `v2-refuse-over-cap`: a new v2-only runner refuses the same request with
  numeric `detail.max_bytes` 10,485,760, never clamping.
- `v3-accept-40-mib`: a macOS request with an explicit 41,943,040-byte cap.
- `v3-accept-ceiling` and `v3-refuse-over-ceiling`: exactly 134,217,728 is
  accepted; 134,217,729 is refused with `max_bytes` 134,217,728.
- `v3-accept-runner-limit` and `v3-refuse-runner-limit`: a runner with its own
  67,108,864-byte limit accepts exactly that cap and refuses one byte more,
  stating its own number.
- `v3-default-chunked` and `v3-default-legacy`: an absent cap still selects
  10,485,760 or 262,144 bytes, even on a v3 runner.
- `v3-refuse-large-legacy`: a 40 MiB cap without `return_chunked` is refused
  with the unchanged 262,144-byte legacy limit.
- `v2-default-chunked` and `v2-accept-explicit-limit`: the v2 default and explicit
  10 MiB requests remain accepted unchanged.

Replay cases also carry original `records`, the `replay`, and `expect` with
base64 `data` and an `expired` flag. Both use a 40 MiB effective cap but only
five payload bytes, keeping the vectors small. The last output has seq 4 and
the request reattaches with `resume_from_seq: 4` under the same submission key.

- `replay-resume`: attachment to the existing job replays chunks at seqs 5 and 6
  and the manifest at seq 7 unchanged; `ReturnAssembler::finish` verifies them.
- `replay-expired-resume`: after returned bytes expire, no chunks replay. The
  manifest at seq 7 keeps its size and chunk count, reports `expired`, and has
  `total_bytes: 0`. `finish_expired_replay` verifies the gap. The terminal job
  outcome is unchanged.

Callers send caps above 10 MiB only after seeing v3; older peers refuse rather
than clamp. V3 implies v2. Retention and disk reservation remain the runner's
responsibility, with the `history_expired` outcome after the job's history expires.

## Idempotent submission

`submission-key/` contains four invented-value request/stream cases in the same
`.jcs`/`.sha256` format:

- `request-resume`: a request with `submission_key` and `resume_from_seq`.
- `attached`: an `accepted` record with `attached: true` naming an existing job.
- `submission-never-accepted`: a final `submission_never_accepted` refusal for a
  keyed request, guaranteeing nothing ran under the key.
- `submission-key-mismatch`: `request_rejected` with `refusal_detail`
  `submission_key_mismatch`, because a resubmit changed the command.

The directory's `SHA256SUMS` covers each `.jcs` and `.sha256` file with relative
paths. Tests pin its inventory, hashes and typed RFC 8785 round-trips. The
contract's field-order example also has a test: clearing `resume_from_seq` and
`progress` makes the two requests canonically identical, while changing the
command does not. A separate test checks equal request digests when only the
display-only progress opt-in differs.

## Progress

`progress/` contains fifteen invented-value cases, each with canonical JSON in
`.jcs` and its SHA-256 digest in `.sha256`.
`request-progress` is a `RunRequest`; all other files are individual stream
records, not whole streams:

- `upload`, `placement-wait`, `connect`: one `progress` record per known phase.
- `unknown-phase`: `future_phase` round-trips as `ProgressPhase::Unknown` and is
  shown generically, as display-only progress.
- `no-detail`: optional detail omitted.
- `with-job-id`: the runner's optional submit-time ID, matching the later
  `Accepted.job_id` and usable for an independently decided cancellation.
- `queue-wait`: a checkout blocker and same-account job ID after acceptance.
- `queue-wait-unknown-reason`: an unknown queue-wait reason is preserved.
- `queue-wait-jobs-ahead-zero` and `queue-wait-jobs-ahead-positive`: reported
  dispatch-order counts of zero and seven jobs ahead, respectively.
- `placement-wait-inputs-captured`: the time at which the job's inputs were copied.
- `detail-120-bytes`: valid detail at exactly the 120-byte UTF-8 limit.
- `request-progress`: an opt-in request with `progress: true`.
- `malformed-detail-too-long`: 121-byte detail, refused on decode.
- `malformed-detail-newline`: a line break in detail, refused on decode.
- `malformed-phase-elapsed-ms`: a string instead of a `u64`, refused on decode.

The runner sets `phase_elapsed_ms` to the milliseconds since the current phase
started, not since submission. Detail is at most 120 bytes, one line, with no
control characters or line breaks; decoding refuses anything else. Runners must
not put host names, network addresses, tenant or account identifiers, or job
contents in it. A caller renders it as plain text and never starts, extends or
resets timers or retries/cancels because of progress content or timing. A progress
record has no `seq` field and is never terminal. The rest are runner rules these
individual records can't show: progress needs the request opt-in and
`PROGRESS_CAPABILITY`, is never replayed by `exec.attach`, and before acceptance
is sent at most once per 10 s per run, only after 2 s of
waiting, except for one immediate record carrying the job ID when assigned.
That record is exempt from both timing rules; later records keep the ID.
After acceptance, `queue_wait` is sent when the blocker changes and at most once
a minute while unchanged. The optional reason and blocker ID are display-only,
ignored on other phases, and never used for retry, cancellation or routing. A
blocker ID names a job of the same account, never another account. Without the
opt-in and capability advertisement, no progress is sent.

The directory's `SHA256SUMS` covers every `.jcs` and `.sha256` file. Tests check
the exact inventory and hashes, round-trip all ten valid cases through typed
values byte for byte, and require the three malformed known records to fail
decoding rather than becoming `Unknown`.
