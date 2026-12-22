# exec-remote/v1 caller contract

This crate defines caller-facing values for `exec-remote/v1`. It carries protocol
shapes; runners remain responsible for enforcing request limits, collecting files,
and emitting records in the required order.

## Paths and confinement

`workspace_key` identifies the checkout a job runs in, `repository_root` its
repository, `cwd` the command's working folder, and `siblings[]` further
repositories copied beside it. Their contents reach the remote command, which
can disclose them through its output or through files the caller asks to have
returned. These types don't validate these paths. An executor may check that
they are well formed, but it never decides whether its caller may use them. A
working folder recorded in the route's scope stamp is attribution, not
permission, and is distinct from `cwd`.

So confinement is the caller's duty. A caller submitting for a session must
refuse a request whose workspace, repository, `cwd` or any sibling its own
policy doesn't let that session read, and must refuse when it can't decide.
It checks while preparing the request and again just before handing it to
the executor, since grants can change in between. Which folders a session may
read is the caller's policy; this contract doesn't define it.

## Idempotent submission

`RunRequest.submission_key` is an optional, opaque, caller-chosen key of 16 to
128 bytes, each in printable ASCII 0x21 through 0x7e (no whitespace).
`RunRequest.resume_from_seq` is an optional `u64` and is malformed without a
`submission_key`. Decoding rejects an invalid key or a cursor without a key;
the executor reports malformed request syntax as `invalid_params`, identifying
the offending field. Both fields default to absent and are omitted when absent.

**Capability gate:** a caller sends either field only to an executor advertising
`SUBMISSION_KEY_CAPABILITY` (`exec-remote-submission-key/v1`). The types define no
capability handshake. Older executors ignore unknown fields and could start a
second job on resubmit, so sending keys without this check is unsafe.

### Scope and durability

The executor scopes keys to the attested caller principal (the module identity,
not the route). Two callers never share a key namespace. The executor must not
let a caller attach to another principal's job or read its stream.

The executor records the key durably **before** submitting the job to any runner,
and keeps the key record at least as long as the job record (24 hours today).
While that record exists, a resubmit must never start a second job under the key.
An executor that has forgotten a key cannot distinguish a resubmit from a fresh
request. A caller must therefore not resubmit an unresolved key after that
retention window: forgetting the key is not evidence that nothing ran.

### Same request only

A resubmit carries the same caller-supplied request as originally sent, except
for `resume_from_seq` and `progress`. The executor compares a digest of the request
with `resume_from_seq` and `progress` cleared, over a canonical encoding using
RFC 8785 JSON canonicalization (sorted keys and no insignificant whitespace). JSON field order
cannot cause a mismatch. The crate's vector tests use
`serde_json_canonicalizer` for RFC 8785 encoding; this crate does not compute
submission digests or add an execution-policy implementation.

`progress` is excluded because it changes only display, not what runs. A caller
may opt in or out on resubmission without changing the request digest.
`memory_mib` is not cleared: changing memory, including after a memory kill,
changes the job and requires a new submission key.

The digest covers every caller-supplied field that affects what runs. The
current set is `command`, `cwd`, `workspace_key`, `repository_root`, `siblings`,
`platform`, `weight_hint`, `memory_mib`, `network`, `timeout`, `queue_wait_limit_s`, `env`, and
the return options `return_paths`, `return_max_bytes`, and `return_chunked`.
The key identifies the record being compared and is unchanged on resubmit.
An executor may leave out environment entries it never forwards to the command.

The digest never covers anything the executor derives, such as a workspace
snapshot or bundle, job IDs, or placement. After a caller restart, a resubmit
may recapture a checkout whose content has moved on. It must still attach to
the existing job: that existing job, not the recaptured checkout, is what runs.

A mismatch is refused with `RefusalReason::RequestRejected` (`request_rejected`)
and `refusal_detail` `submission_key_mismatch`. The executor must never attach a
different command to an existing job. Such a refusal does not change the
existing job or imply that its earlier command did not run.

A terminal refusal of a keyed request carries a `job_id` of its own, never the
existing job's ID. A caller must not apply the refusal to any other `job_id`. In
particular, a mismatch refusal leaves the existing job's state unaffected; that
state is learned only from the existing job's own stream or an attach to it.

For example, these two requests are the same request for digest comparison:
only JSON field order, the replay cursor and the display-only progress opt-in differ.

```json
{"workspace_key":"example-task","repository_root":"/example/repo","cwd":"/example/repo","command":"printf hello","env":{},"siblings":[],"submission_key":"example:task-0001"}
```

```json
{"resume_from_seq":7,"progress":true,"submission_key":"example:task-0001","siblings":[],"env":{},"command":"printf hello","cwd":"/example/repo","repository_root":"/example/repo","workspace_key":"example-task"}
```

### Replies and replay

For a keyed request, exactly one admission outcome applies:

- Started: `Accepted.attached` is absent or false.
- Attached: `Accepted.attached` is true and its existing `job_id` names the job
  to which the request attaches, rather than a new job.
- `RefusalReason::SubmissionNeverAccepted` (`submission_never_accepted`): a final
  refusal, sent only to a caller that supplied a key. No runner ever accepted
  this key's earlier submission, this resubmit was refused too, and nothing ran
  under the key. The caller may resubmit under a **new** key. This is not an
  outcome-unknown reply. Older decoders preserve the tag as `Unknown`, whose
  existing meaning is still "did not start".
- Any existing refusal, retaining its existing meaning for this request.

Every terminal refusal of a keyed request, including `submission_key_mismatch`,
`submission_never_accepted`, and any other refusal of a resubmit, carries a
`job_id` of its own. Submit-call `invalid_params` errors happen before acceptance
and have no job ID. A terminal refusal must never name the existing job, and a
caller must not apply the refusal to any other `job_id`. A mismatch refusal does
not affect the existing job's state; learn that state only from the existing
job's own stream or an attach to it.

Here "started" distinguishes a new admission from attachment; `Accepted` still
does not prove the command has begun execution (`Started` reports that).
`attached` defaults to false and is omitted when false. A runner predating the
field never sends it, so absence means "started, or a runner that doesn't support
keys". A caller relies on it only after the capability check above.

When the key's job exists, replay begins with the first record whose `seq` is
**strictly greater** than `resume_from_seq`. An absent cursor replays from the
beginning. This exclusive cursor does not change the existing inclusive
`AttachRequest.from_seq` contract. If records after the cursor have expired, the
existing expired-replay and outcome rules apply unchanged, including
`ReturnAssembler::finish_expired_replay` for expired returned bytes (see Replay
below). There is no new gap mechanism. Expired job history is not a refusal and
must never cause a caller to start the command again.

## Placement display

`Accepted.placement` is optional, display-only placement. Never use it as an
input to routing, retry or any decision. `None` means the runner didn't report
a placement, which includes every older runner. The field is omitted when absent.

`Placement.provider` is an open string: the defined values are `"first_party"`
(the fleet's own servers) and `"overflow"` (rented overflow capacity); readers
show unknown values verbatim. `Placement.host` is the server's host name,
absent and omitted when not reported (overflow placements don't report one).

## Progress

These types define the progress record's shape and check its `detail` syntax.
Everything else in this section is a rule for the runner or the caller that the
types cannot check: when progress may be sent, its order and rate, and what
`detail` may say.

`RunRequest.progress` defaults to false and is serialized only when true, so
requests without progress keep their existing bytes. A caller sets it only for
a runner advertising `PROGRESS_CAPABILITY` (`exec-remote-progress/v1`). Older
runners ignore unknown request fields. The caller never expects progress without
the opt-in and capability advertisement; a runner must never send it otherwise.

`StreamRecord::Progress` is a known, nonterminal `progress` record. Before
`Accepted` it reports submission progress; after acceptance `queue_wait` reports
queue blockers. `Started` still reports when an accepted job takes runner
capacity; progress does not replace it. The progress record has no `seq` field:
a runner never sends one, and a caller never advances the resume cursor from
progress. An executor never replays progress on `exec.attach`. Before acceptance,
for each run, the runner sends progress at most once per 10 s, and only after
2 s of waiting, with one exception: for an
opted-in request to a runner advertising the progress capability, a runner that
assigns a job ID sends one progress record carrying it at once, when it assigns
the ID. That record is exempt from both the 2 s wait and the 10 s interval.
Later records follow the usual timing rules and keep carrying the ID. Without
the opt-in and capability advertisement, no progress is sent.

```json
{"type":"progress","phase":"placement_wait","phase_elapsed_ms":61200,"detail":"waiting for a host with 16 free vCPUs","job_id":"00000000-0000-4000-8000-000000000001"}
```

`phase` is an open `ProgressPhase`: `upload`, `placement_wait`, `connect`, or
`queue_wait`. After `Accepted`, the runner sends `queue_wait` whenever the
job's blocker changes and at most once a minute while it stays unchanged.
Unknown phases retain their raw string and are shown generically, as display-only
progress. `phase_elapsed_ms` is a `u64`, which the runner sets to the milliseconds since the
**current phase started**, not since it received `exec.run`.

`waiting_on` is an optional, open queue-wait reason: `checkout`,
`sibling_checkout`, `capacity`, `memory`, or `checkout_disk`; unknown strings are
preserved and shown generically. `blocker_job_id` is the optional UUID of the
job holding the checkout. The server names only a job of the same account, never
another account's job. Both fields are present only with `queue_wait`; readers
ignore them on other phases. The phase and these fields are display-only, never
inputs to retry, cancellation, or routing. Older readers ignore the new members.

`jobs_ahead` is an optional `u32` with wire name `jobs_ahead`: how many jobs the
runner will start before this one, taken from the runner's own dispatch order.
It is present only in the `queue_wait` phase, and only when the runner reported
the count. It is absent in every other phase and whenever the count is unknown.
It is never sent as 0 in place of unknown: 0 means this job starts next. Like
`waiting_on` and `blocker_job_id`, it is display-only. Readers ignore it on other
phases and never use it for retry, cancellation, routing, timers or ordering.
Older readers ignore it, and older producers never send it.

`inputs_captured_at_ms` is an optional `u64`, Unix time in milliseconds: when
the producer finished copying the job's inputs. From then on, the caller may
edit the checkout and its declared siblings, and may remove the checkout if it
is a linked Git worktree, without affecting this job. It may appear on every
phase. Absent means not known, never "not copied yet" as a fact. It is
display-only: readers never use it for retry, cancellation, routing or timers.
Older readers ignore it, and older producers never send it.

`job_id` is optional: it is the runner's ID for this job, assigned at submit,
and the same ID that `Accepted` later carries. When the runner has one, it is
present on every progress record. Absent means the runner has none to give;
the field is omitted on serialization. Older readers ignore this unknown
member. It is an identifier, not detail, so the detail privacy rule below does
not cover it.

`detail` is optional plain text. When present it is one line of at most 120 UTF-8
bytes, with no control characters or line breaks (including Unicode line and
paragraph separators). Both decoding and `Progress::new` reject violations.
Detail must never carry host names, network addresses, tenant or account
identifiers, or job contents. The runner is responsible for those privacy rules.

Progress content and timing are display only: a caller renders `detail` as plain
text, never starts, extends or resets a timer from progress, and never retries or
cancels because of its content or timing. A caller that has already decided to
stop the job (for example, because the person stopped it) may send `exec.cancel`
with the `job_id` from progress before `Accepted`. A progress record is never
terminal, even for an unknown phase. Timing, ordering, capability and privacy
requirements are runner/caller obligations; these types enforce only the record's
shape and detail syntax.

## Cancellation

`exec.cancel` takes a `CancelRequest` carrying `job_id`. Cancellation is
idempotent: `CancelReply { job_id }` acknowledges that the cancel is durable,
including when the ID is unknown. The job's terminal record arrives separately
on its `exec.run` or `exec.attach` stream.

A cancel may arrive before `Accepted` when the caller obtained the job ID from
progress. The caller receives the same `CancelReply` acknowledgement and a
`TerminalRecord` with `outcome: Outcome::Cancelled` (wire tag `cancelled`) and
`ran: Some(Ran::None)` (wire value `"none"`) when the command never started.
No command runs in that case; cancellation must not turn into execution merely
because placement was still pending.

## Stated job memory

`RunRequest.memory_mib` is optional stated memory in MiB, omitted when absent.
Decoding rejects values that are not whole GiB (`memory_mib % 1024 == 0`), below
1,024 MiB, or above `MEMORY_MAX_MIB` (262,144 MiB, 256 GiB), with an error naming
`memory_mib`. The runner reports malformed requests as `invalid_params`.

**Capability gate:** a caller never sends `memory_mib` to a runner without
`MEMORY_CAPABILITY` (`exec-remote-memory/v1`). Older runners ignore unknown
fields. When memory is absent, the runner applies its default of 2 GiB per vCPU;
this crate neither computes nor inserts that default. Jobs exceeding their
memory cap may be stopped; burst accounts may temporarily exceed stated memory.

A runner may serve less than the ceiling. `check_memory_cap(request, runner_max)`
checks explicit memory against the smaller of its limit and the ceiling, returning
the unchanged `Option<u64>` or `MemoryCapRefusal`. Syntax is checked on decode;
the helper leaves absent memory for the runner to default. Above-limit requests
are refused, never clamped, on the submit call before any job exists, with
`invalid_params` and JSON `detail` `{"field":"memory_mib","max_mib":16384}`.
`max_mib` is the runner's accepted maximum in MiB, capped at the contract ceiling.
The typed detail mirrors `ReturnCapRefusal`: it ignores unknown members and
accepts absent `max_mib` as an unstated limit. The error has no job ID and says
nothing about a previously submitted job's outcome. Unlike `progress` and
`resume_from_seq`, `memory_mib` stays in the submission-key digest.

`TerminalRecord` reports optional memory metadata for any execution location:

- `memory_stated_mib`: memory the job ran with, either the stated value or the
  runner's default, in MiB.
- `memory_peak_working_mib`: peak working memory in MiB, excluding file cache.
- `memory_over_s`: seconds above stated memory, possible only on burst accounts.
- `oom_kill: {"cause":"job_limit"}`: present only when the job was killed for
  memory. It supplements, rather than replaces, the actual exit `outcome`.

All four fields default to absent and are omitted when absent; absence means
not reported, not zero usage or proof that no memory kill occurred. Older
readers ignore them. `OomKill.cause` is an open string retained verbatim,
including unknown values. The named causes and their constants are:

- `job_limit` (`OOM_KILL_CAUSE_JOB_LIMIT`): the job's own cap, its stated memory
  or a burst account's burst cap.
- `host_pressure` (`OOM_KILL_CAUSE_HOST_PRESSURE`): the machine ran short and
  stopped the job furthest over its stated memory.
- `host_oom` (`OOM_KILL_CAUSE_HOST_OOM`): the host or VM kernel killed the job
  outside the runner's cap.

## Source-write-protection report

`TerminalRecord.source_read_only` is the runner's optional report on whether it
made the files Git tracks in the job's source tree read-only while the command
ran. Untracked and ignored files are not covered.

- `true`: protection was on for this job.
- `false`: protection was not on for this job, for example because the runner
  has none on that platform.
- absent: not reported. Absence never means `false`.

A runner that supports the report sends it for every job that ran, `false`
included. Refused-before-start records and expired history omit it. The field
is omitted when absent and needs no capability; older readers ignore it. The
runner, not this crate, applies and verifies the protection. The report gives a
caller context for a failed write, such as "Operation not permitted", without
proving that write's cause. Remote changes are never copied back either way.

## Hosted placement and billing

A hosted runner may add `TerminalRecord.hosted` with its placement identifier, such
as `ovh-1` or `boat:<sandbox_id>`. `billed_vcpu_ms: null` or an absent field means
billing is pending. Build-server jobs do not report `hosted`; absence is not an
indication of failed execution.

## Returning requested files

`RunRequest.return_paths` lists paths relative to the request's `cwd`. It is omitted
when empty. An empty list disables returned-file collection, and the runner must
not emit a `return_result` record for that request. A runner sends `return_result`
only when the request contains a non-empty `return_paths` and does not set
`return_chunked` (see "Returning files in chunks"); it sends the record
immediately before the terminal record. This request-field gate keeps the new
record out of streams for callers that cannot request returned files. The
exec-remote/v1 types define no capability handshake; a caller must send non-empty
`return_paths` only to a runner that advertises support. The executor advertises
this support through its own `Hello` capability.

`return_max_bytes` caps the total bytes in the returned files. Without
`return_chunked`, an absent value selects `RETURN_MAX_BYTES_CAP` (262,144 bytes),
and requests above that cap must be rejected with `invalid_params` identifying
`return_max_bytes`. Decoding does not enforce return caps; runners use
`check_return_cap` before acceptance. The submission-field syntax checks above
run on decode.

A successful `return_result` contains `returned_files`, possibly an empty list.
Each file's `path` is cwd-relative, `sha256` is the lowercase digest of the
contents, and `data` is standard padded base64 on the wire. A failed collection
contains `return_paths_failed` with measured and cap byte totals plus a cause.
Exactly one of `returned_files` and `return_paths_failed` must be present; callers
reject a record with both or neither. Known causes are `over_cap`, `missing`,
`escape`, `not_regular`, and `frame_limit`. The cause is open-ended: callers
preserve unrecognized strings rather than failing to decode the record.

The optional `executable` flag applies to both plain returned files and returned
entries in a chunked manifest. A supporting producer sets it on every returned
file: `true` if any execute bit was set on the runner and `false` otherwise. It
never sets the flag on a failed entry. Windows producers omit it. An absent
flag means unknown and leaves the receiver's existing write behavior unchanged.

When the flag is present, a Unix receiver creates the file with mode `0777` for
`true` or `0666` for `false`, both masked by the umask. If any component of the
relative path is `.git` or an ASCII case variant, the receiver uses `0666`
regardless of the flag so a job cannot plant an executable Git hook. The
`returned_file_mode` helper chooses the mode before applying the umask. It does
not validate where the path resolves.

A collection failure never changes the job's exit outcome. The runner must still
send the terminal record describing the command's actual outcome; callers must
not interpret a `return_paths_failed` cause as a process failure.

The `return_result` record is a known tag to this version of the types. Older
callers treat it as an unknown stream record, skip it, and retain its `seq` for
resume-cursor advancement. It is nonterminal, so only `terminal` ends the job
stream.

## Returning files in chunks

One `return_result` record carries at most 262,144 bytes of files. Chunked
return defaults to 10 MiB, with explicit caps up to 128 MiB on a runner that
advertises large-return support, split across records small enough for its
record size limit. Everything in this section is additive: `return_result`
keeps its exact shape and meaning, and a request without `return_chunked`
behaves as before.

### Opting in

`RunRequest.return_chunked` (default false, omitted from the wire when false)
asks for chunked return. A caller sets it only for a runner that advertises the
capability `RETURN_CHUNKED_CAPABILITY` (`exec-remote-return/v2`). The executor
advertises it in its `Hello`, as it does for `return_result` support.

With `return_chunked` set and `return_paths` non-empty, the runner sends zero or
more `return_chunk` records, then exactly one `return_manifest`, immediately
before the terminal record. It never sends `return_result` for that request.
With `return_paths` empty, `return_chunked` has no effect and no returned-file
record is sent.

With `return_chunked`, an absent `return_max_bytes` selects
`RETURN_CHUNKED_MAX_BYTES_CAP` (10,485,760 bytes). On a v2-only runner, a value
above it is rejected with `invalid_params` naming `return_max_bytes`.

**Capability gate:** a caller sends an explicit cap above 10 MiB only with
`return_chunked` and only to a runner advertising `RETURN_LARGE_CAPABILITY`
(`exec-remote-return/v3`). Advertising v3 implies v2: the runner accepts every
v2 request unchanged. V3 allows an explicit cap up to the runner's own limit,
never above `RETURN_LARGE_MAX_BYTES_CAP` (134,217,728 bytes, 128 MiB). An older
runner refuses an above-limit request rather than clamping it. V3 never raises
a default: an absent cap still means 10 MiB chunked or 256 KiB legacy. Chunk
sizes, `return_chunk`, `return_manifest`, and the meaning of manifest `cap_bytes`
are unchanged.

A request above the runner's limit or the contract ceiling is refused on the
submit call, before job acceptance or execution. The executor sends an
`invalid_params` error with JSON `detail` of exactly this form:
`{"field":"return_max_bytes","max_bytes":10485760}`. `max_bytes` is a number:
the largest value the runner accepts for the requested return mode, 10,485,760
on a v2-only runner in chunked mode, or the v3 runner's own limit (at most
134,217,728). Without chunked return the maximum remains 262,144. A runner may
serve less than the ceiling, but must never clamp a request to fit. Advertising
v3 still commits it to accepting v2 requests.

`ReturnCapRefusal` represents this error `detail`, not a terminal record's
human-readable `refusal_detail`. A caller reads `max_bytes` when present. Older
error details may omit it; when it is absent the limit is unstated, so assume
the v2 cap of 10,485,760 for chunked return unless the runner advertises v3. Decoding
accepts an absent `max_bytes` and ignores unknown members for future additions.
The error has no job ID: no job was accepted and nothing started. Existing
resubmit and outcome rules are unchanged; a submit-call refusal does not say
anything about a previously submitted job's outcome, just as a
`submission_key_mismatch` refusal does not change the existing job.

Runners share `check_return_cap(request: &RunRequest, runner_max: u64) ->
Result<u64, ReturnCapRefusal>` to obtain the effective cap or the error detail.
A v2-only runner passes `RETURN_CHUNKED_MAX_BYTES_CAP`; a v3 runner passes its
own limit. The helper enforces the hard ceiling even if given a higher runner
limit. It preserves defaults, refusing rather than clamping if a runner limit
is too small even for the default. Capability negotiation and sending the
submit-call error remain the runner's responsibility.

### `return_chunk`

`{type: "return_chunk", job_id, seq, path_index, offset, data}`. `path_index` is
the file's position in `return_paths`, from 0. `offset` is the position of
`data` in the file. `data` is standard padded base64 of 1 to
`RETURN_CHUNK_MAX_BYTES` (524,288) bytes. Chunks may be smaller than the maximum.

- Chunks come grouped by path, in ascending `path_index`. The runner never
  interleaves two paths' chunks and never returns to an earlier path.
- Each path's chunks are contiguous from offset 0: every chunk starts where the
  previous chunk for that path ended.
- A zero-byte file has no chunks.

### `return_manifest`

`{type: "return_manifest", job_id, seq, files, total_bytes, cap_bytes}`.
`files` has one entry per requested path, in request order. Each entry echoes
its requested path exactly as the caller sent it. An entry is either:

- returned: `{path, size, sha256, chunks?, executable?}`, where `sha256` is the
  lowercase hexadecimal SHA-256 of the file's bytes and `executable` follows the
  rule above; or
- failed: `{path, cause, size?, chunks?}`, where `size` is the file's size when the
  runner knew it, for example for an over-cap or expired file.

Exactly one of `sha256` and `cause` is present. Decoding refuses an entry with
both or neither, a `sha256` without `size`, or a `cause` with an `executable`
flag. `total_bytes` is the sum of the returned entries' sizes. `cap_bytes` is
the effective cap.

`chunks`, when present, is a `u32` count of the `return_chunk` records originally
sent for that path, regardless of their sizes. A producer that sets it sets it
on every entry. It is 0 for an empty file or a path refused before its first
byte, the full count for a returned file, and the count sent before failure for
`read_error`. Expired replay preserves every entry's original count. Older
producers omit `chunks`; it is not serialized as null when absent. A manifest
with counts on only some entries is malformed.

Per-path failures use `ReturnPathsFailureCause`. In chunked mode the causes
mean:

- `missing`: no such path.
- `not_regular`: the path is not a regular file.
- `escape`: the path, or a symlink it resolves through, leads outside the job
  root.
- `over_cap`: the file would take the total past the cap. This is decided
  before any of its bytes are sent.
- `read_error`: reading failed, or the file's bytes changed while it was read.
- `expired`: a replay after the runner stopped keeping the job's returned bytes
  (see Replay).
- `frame_limit` does not occur in chunked mode.

Unrecognised causes still decode as `Unknown`, keeping the raw string.

### Runner rules

These rules bind the runner; apart from the shared cap check, the types do not
enforce runner policy.

- The runner decides the cap for each file before sending any of its bytes and
  reads at most the size it admitted. The total bytes sent never exceed the cap.
- A file whose bytes change while it is read, ending up with fewer or more bytes
  than admitted, ends `read_error`. Chunks may already have been sent for it.
  `read_error` is the only cause that may follow chunks for its path.

### Caller rules

A caller places a returned file only after the manifest verifies it: the bytes
received for the path must match the entry's `size` and `sha256`. For example,
the caller writes chunks to a temporary file and renames it into place after
verification. The bytes received for a failed path are discarded. A failed entry
whose cause this version does not recognise also discards its chunks without
an error, because a newer runner may define a cause that can follow chunks.

`ReturnAssembler` applies these rules without doing IO, so a caller and a
producer's tests check streams the same way. `ReturnAssembler::new(return_paths,
cap_bytes)` starts a check. `accept_chunk` checks each chunk's `path_index`
range, the grouping, contiguity, the 1 to 524,288 byte chunk size and the
running total against the cap, hashes the bytes, and returns them for the caller
to write. `finish` checks the manifest's entry count, that each entry echoes
its path exactly, each entry's `chunks` against the received record count when
present (including `read_error`), each returned entry's size and SHA-256,
`total_bytes`, and that only `read_error` or an unrecognised cause follows chunks. It returns one
`VerifiedReturn` per requested path. On any `ReturnStreamError`, which names
the path index and, for a chunk, its offset, the caller discards every byte
received for the job's returned files.

### Replay

While the runner keeps the job's returned bytes (the executor keeps them for one
hour), a replay through `exec.attach` re-sends the same `return_chunk` records
and `return_manifest` at the same `seq` values.

Chunk records are part of the job's replayable record stream, including large
returns under v3. A keyed reattach with `resume_from_seq` replays those records
strictly after the cursor, including the manifest. Retention and disk
reservation are the runner's own concern. When returned bytes expire, the
expired replay below applies equally to large returns: the manifest marks each
returned file failed `expired`, and the job's outcome is unchanged. When the
job's history itself expires, reattach gets the `history_expired` outcome
(`Outcome::HistoryExpired`); it is not proof that the command never ran and
must not trigger a fresh execution.

After the returned bytes expire, a replay sends no `return_chunk` records. It
sends the manifest at its original `seq`, with every returned entry replaced by a failed `expired`
entry carrying its original `size`. Failed entries keep their causes, and
`total_bytes` is 0. Retention is all or nothing per job, never part of a path's
chunks.

Because the chunks are no longer sent, the replay has a gap in `seq` where they
were: between the last record before the chunks and the `return_manifest`. A
caller that set `return_chunked` must accept a gap in exactly that place, so a
strict gap check cannot stall the replay. The gap can only be where
`return_chunk` records were, before the manifest; every other gap keeps its
existing meaning. The resume cursor advances to the manifest's `seq` as for any
other record.

When every entry carries `chunks`, the number of missing sequence numbers
between the job's last output record and the replayed manifest must equal the
sum of `chunks` over **all** entries, whatever the chunk sizes. In other words,
`manifest.seq - last_output_seq - 1 == sum(chunks)`, including chunks from paths
that ended `read_error`. This distinguishes expired chunks from lost output.
Without counts, the older rule still assigns that gap to return chunks, but
the gap is unverified.

Use `ReturnAssembler::finish_expired_replay(manifest, last_output_seq)` for this
replay instead of `finish`. It refuses any received chunks, requires counts on
all entries or none, and checks the gap against their sum when present, returning
`ReplayGapMismatch` on a mismatch. It still checks paths, outcomes and totals,
but does not compare historical per-path counts to the replay's zero received
chunks. Use normal `finish` for live streams and retained replay; it refuses
`ChunkCountMismatch` for any entry whose count differs from the chunks received.

### Compatibility

`return_chunk` and `return_manifest` are known tags to this version of the
types. Older callers never request them, and would treat them as unknown stream
records, skip them, and retain their `seq`. Both records are nonterminal.
