# Changelog

## 0.5.13

- **A harness's own copy may forget messages that the sealed files keep** (SH5a), without a move. The border it leaves is stated as `sealed_through` and binds later cuts as after a move (SH5). Contract text only: no type and no wire value changed.

## 0.5.12

- **A view that waits goes out with a request that rewrites the cache anyway** (RD9). When a provider hands over a view just after a step's boundary and that step's request rides, a runner applies the view to this very request, unless the ride brings a newer one. Until now the prompt could be written to the provider's cache under the old view and, one request later, again under the new one. Contract text only: no type and no wire value changed.

## 0.5.11

- **A fork whose origin is gone isn't refused any more** (M2). When a runner can't name the session that a fork was split off from, it may treat the copied marker as the host's own summary: it names the newest message before it in `host_compacted_through`, and the provider writes the summaries anew (M3). Only for providers declaring `compaction-host-compacted/v1`. No change to any type.

## 0.5.10

- **A host that compacted by itself gets back to the provider's view** (M3). When a host's own summary stands in place of earlier messages, a runner names the newest of them in `host_compacted_through`, in Setup and in every notice, until a view applies again. The provider then writes the missing summaries at once and hands over a view whose cut reaches at least that far. A view that doesn't is refused as `cut_before_host_compaction`. Only for providers declaring `compaction-host-compacted/v1`; without it nothing changes.
- **A forked chat can keep its history** (M2, M4, M5). A runner names the origin and the last shared entry in Setup's `forked_from`, and the provider gives the fork a copy of its summaries and edits up to there. Only for providers declaring `compaction-forks/v1`; for others a runner still refuses to enroll a fork.
- **A person can leave compaction to the host** (S8). A runner whose host can compact by itself says `host_can_compact: true` in Setup, and the provider may answer `host_compacts` instead of `ready`: with `head: true` it only inserts messages at the start, with `head: false` it sends no view. A runner that doesn't say it never gets this answer.

## 0.5.9

- **For runners:** an absent `service_tier` and the provider's default by name are the same value, so another spelling is no `tier_change` (W3.1). The ride comes before the first request at the new tier, also in the middle of a turn and on the way back to the default.

## 0.5.8

- **A new chat's first request can already hold the provider's view** (S7). Setup's optional `view_in_setup: true` says that the runner applies a view it accepts before the answer `ready` in the first request it renders afterwards. Without the flag nothing changes: a provider answers `ready` at once, and its first view counts from a later request on.

## 0.5.7

- **When a runner has to leave out pictures itself, it chooses so that the model provider's cache survives** (RD7). If only a few pictures are wider than the provider allows beside so many others, those go, and no longer the oldest twenty one by one. Otherwise the oldest go in steps of a quarter of the limit, so that the next pictures fit without another change. No member changes.

## 0.5.6

- A move list of a chat of which nothing is sealed yet leaves `sealed_through` out and holds every entry (W5.9, rule 7; SH9). `MoveList::border` answers `None` for it, and `MoveList::without_border` builds one. A view with a cut in such a list is refused as `list_unreadable` (`CheckError::CutWithoutBorder`).

## 0.5.5

- Setup and notices can report the last entry served with sealed part ids.
  Add version 2 of the move list and checks for its mapping of entries and
  parts after the sealed border. Both use the runner's shared border type.
  The list names the two sessions, the destination's Setup settings and its newest entry.

- Contract text (MV8, W5.8): `harness_move.list_page` on the `compaction-runner` route serves a move list to the provider in byte pages, with a bare answer like every op on that route (W1.1), and the refusals `harness_move_list_gone` and `harness_move_served_by_destination`.
- Contract text (W4.5): a runner never adds `size`, `width` or `height` to an entry it has already served, because a carried edit that expects the part's digest cannot follow; a runner starts sending them from a per-session boundary.

## 0.5.4

- Require `cortexkit-role-llm-runner` 0.10.11, the first release with the `MediaLimit` type this crate re-exports; 0.5.3 allowed any 0.10, which compiled against an older pin only to fail in this crate.
- Contract text (PR8): a provider removes media so its views stay within the stated limits as far as removal allows; RD7 covers a request that is still over.

## 0.5.3

- Add capability-gated media limits and rides, and a shared renderer for media replacement notes.

## 0.5.2

- Under `signed_parts: bound`, parts with `seal: encrypted` are bound like
  signed parts (PR2, W4.3), with no allowance for leaving one out. The signed
  floor, `generated_under`, `new_signed: "strip"` and `signed_part_invalid`
  cover them too. Wire names are unchanged.
- The runner sets `signed_parts` from the model catalog's
  `capability.preserved_reasoning` fact; the view library's family defaults
  apply only when the catalog has no value (PR1, W3.3).

## 0.5.1

- Add `compaction-omitted-parts/v1`, the true-only `Part.omitted` fact in full
  and compact detail, and the `omitted_part` view refusal. Omitted parts are
  still served to readers but never rendered, numbered, counted or editable.
- Specify when an unrendered running tool may settle as omitted and be reported
  as a transcript change. Include wire examples of a born-omitted part, the
  settlement notice with recounted tags, and a refused edit.

## 0.5.0

- Use llm-runner 0.10. The public `rides` and `SpeaksFor` re-exports now use
  the llm-runner 0.10 types.

## 0.4.13

- `Entry.host_frames` lists every verified host frame of an entry, one item per
  text part, mirroring llm-runner 0.9.7 ([CONTRACT.md](CONTRACT.md), W4.1).
  Runners serve it only to providers declaring `compaction-host-frame/v2`. A
  v2 provider also reads 0.4.12's single `host_frame` as a one-item list. A
  runner sends at most one of the two, and a later release removes
  `host_frame` with v1.

## 0.4.12

- Add `Entry.host_frame` for a person's mid-turn words stored inside host text
  ([CONTRACT.md](CONTRACT.md), W4.1). Runners serve the fact only to providers declaring
  `compaction-host-frame/v1` at Setup. `HostFrame::words` verifies the text
  with llm-runner's host-frame verifier, without changing content or checksums.

## 0.4.11

- New ride cause `effort_change` (`RideCause::EffortChange`; CONTRACT.md
  W5.3, `compaction.ride`): the next request uses the same model with a
  different reasoning effort or thinking mode, and that change loses the
  cached prefix. A provider that predates it
  decodes it as an unknown cause, which already counts as a lost cache.

## 0.4.10

- Contract wording only (CONTRACT.md rule MV1, moving a session in): the first
  view after a move-in cuts through the entry just before the newest, so the
  newest entry stays in full, as providers already build it. The rule now says
  it applies only when a session moves onto a runner of a different kind; a move
  between computers on the same runner kind adopts the runner's applied view and
  builds no first view.

## 0.4.9

- Track llm-runner `0.9`.

## 0.4.8

- A provider's length refusal ends the run with llm-runner's `context_overflow`;
  `context_ceiling` is only the runner's own pre-send stop.
- When an undo removes an applied cut's message, require the runner to drop
  the view and its window, report `view_refused` with `unknown_message` and
  `transcript_changed` from the newest retained message, and wait for a new
  view. Moved-in sessions (MV2, MV6) and sessions past the host's compaction
  marker take no step and end `compaction_unavailable`; other sessions render
  unreduced.
  Keep filtering non-cut edits whose messages disappeared.
- Pin provider-facing notice vectors for an undo behind the cut and a stale
  window refused at a step boundary. No wire shapes or refusal codes change.

## 0.4.7

- Add the `edit_before_cut` view refusal for edits naming entries removed by
  the view's own cut, without a capability gate.

## 0.4.6

- Restrict pre-send `over_limit` rides and `context_ceiling` refusals to exact
  counts; estimates may trigger only the soft window-budget ride. After a model
  provider's length refusal, ride for a smaller view and resend the step once,
  including when the host runs the model loop.
- Define `request_tokens` as the provider's stated count after a length refusal
  or an exact pre-send count, never an estimate. No wire shapes change.

## 0.4.5

- Add provider capability `compaction-numbers-unknown/v1` and the true-only
  entry marker `numbers_unknown` for numbered-kind parts whose numbers the
  runner cannot establish. Reads returning them require the declaration.
- Define exact checkpoint-to-checkpoint stretch validation and durable,
  session-long unknown ranges. Adoption needs no notice: providers recognize
  unchanged role, notice and part digests despite tag-dependent entry digests.
- Add permanent `numbers_unknown` tag-read refusals and runner-owned
  `cut_before_numbers` view refusals, with round-trip, checksum and transition
  vectors. The marker is excluded from every checksum; absent tags are hashed
  as absent without changing W7's formula.

## 0.4.4

- Add the `transient` read refusal with an open `cause` and optional
  `retry_after_ms`, initially for `index_filling`. Callers retry after the
  suggested delay or at the next notice; no capability negotiation is needed.
- Require one content-free `compaction.notice` once a transiently refused read
  can be answered, using the next sequence number and current conditions and
  applied view while preserving the one-notice-at-a-time rule.
- Add refusal detail decoder tests and vectors with and without a retry delay,
  plus a wake notice vector.

## 0.4.3

- Pin W6.5/W6.6a `render_failed` report shapes to the fallback actually served:
  `mid` and `part` mean the view minus every replacement of that part;
  message-only and unlocated reports mean no view. Decide the first-step
  fallback before reporting, including when the one-skip candidate fails.
- Replace once-per-version reporting with once per served fallback state,
  at most twice: a later escalation from a one-part skip to no view sends
  exactly one more message-only or unlocated report. The durable state only
  moves forward and never returns from no view to a view. Reports remain
  gated by `compaction-render-failed/v1`; wire fields are unchanged.
- Add notice vectors for the one-part-skip, message-only no-view and unlocated
  no-view report shapes, and align the refusal and notice builder documentation.

## 0.4.2

- Add W6.5 `render_failed` on `view_refused` notices for host failures after a
  view passed validation. Optional `mid`, `part` and `field` identify an edit,
  a message mismatch, or no known location, without message text. Add refusal
  constructors, capability detection and a gated notice builder.
- Add `COMPACTION_RENDER_FAILED_PROVIDES` (`compaction-render-failed/v1`):
  deploy providers that understand the code before declaring support, then
  runners that send the notice only to declarers. The non-exhaustive refusal
  enum and unknown-code preservation keep this a patch-compatible wire addition.
- Specify a once-per-view-version, restart-stable rendering fallback: skip all
  replaces of the failed part, or use no view when no replaceable part is
  identified or the one-skip candidate still fails. Keep the accepted view
  intact and report the failure only once.
  Drops, cuts and inserts are not independently skippable; retain provider
  rules and move protections when choosing a fallback.
- Clarify atomic `output`/`attachments` replacement of a stored tool result:
  replace its first text item (or prepend text), remove other text items, and
  keep untouched attachments in their stored positions. Unknown attachment
  ids make the edit unrenderable.

## 0.4.1

- Add optional entry-level `host_parts: [{part, host_code?}]`, identifying
  host-written parts by stable id without changing `Part` or stored/model-bound
  bytes. Host text is neither the person's prompt nor the model's words; a
  host-only entry is not a user turn or a summary boundary.
- Add `read::HostPart`, its code builder and shape check, plus
  `Entry::check_host_parts` and capability-gated `Entry::with_host_parts`.
  Decoding and validation refuse unsupported roles, unknown or duplicate ids,
  ids out of stored part order, and malformed codes. The code vocabulary is open.
- Add `COMPACTION_HOST_PARTS_PROVIDES` (`compaction-host-parts/v1`) and
  `provides_host_parts`, captured from the provider's catalog at Setup and kept
  until the next Setup. Non-declaring providers receive no host-part facts.
- Host facts stay outside every W7 checksum and part digest. First serving a
  mark on stored history is not a transcript change and needs no notice.
  Add paired marked/legacy entry vectors with identical content digests.

## 0.4.0 (breaking)

Content is shared instead of copied, tool input is held as its JSON text, and
checksums are held as 32 bytes. The wire does not change: every message
serializes to the same bytes, decoders accept what 0.3.8 accepts, and every
checksum has the same value.

- Removed the deprecated `with_statement_seq` builders of `SetupRequest` and
  notice `Conditions`, as 0.3.8 announced. Use `with_statement_order(epoch,
  statement_seq, declared)`, which sets both members, or clears both when
  `declared` is false. Decoding a stamp without an epoch is unchanged.
- New `Text` (`text::Text`, also at the crate root): shared, immutable UTF-8.
  Cloning shares the buffer. Build it from `&str`, `String` or `Box<str>` (one
  copy) or from an `Arc<str>` (shared, no copy). It derefs to `str`, and compares,
  hashes and orders as `str`. It travels as a JSON string. It is a bare
  `Arc<str>` (16 bytes): a whole shared buffer, never a slice of one.
- New `Digest` (`digest::Digest`, also at the crate root): 64 lowercase hex
  digits are held as 32 bytes. Any other string is kept verbatim, so decoding
  stays as lenient as before; `is_canonical()` tells the two apart. It
  serializes exactly the string it was decoded from, orders as the wire strings
  do, and compares with `str` and `String` as string equality. `with_str` and
  `write_to` give the hex without allocating; `to_string()` via `Display`.
- New `ToolInput` (`part::ToolInput`, also at the crate root): a tool call's
  input as the JSON text of exactly one value, kept as built. `from_text`
  refuses only text that is not one JSON value; any value is accepted, as
  before. `as_str()` and `as_text()` never parse; `is_object()`, `parse()` and
  `get(key)` read it. Built from a `Value`, `&Value` or `Map` by serializing it.
  It serializes the held text verbatim. `InvalidToolInput` names a refusal.
  `canonical_digest()` returns the SHA-256 of the value's JCS bytes (the
  value llm-runner's `content_digest` gives). It is computed on first use and
  kept with the input; clones carry it, and an input is immutable, so it never
  goes stale. Building or decoding an input checks its text but computes no
  digest. After the first computation, comparisons and lookups keyed on the
  digest reuse the kept bytes. Part and entry checksums don't use it; their formula and
  values are unchanged.
- Changed fields: `PartBody::Text.text` and `PartBody::Reasoning.text`,
  `ToolPart.output` and `Delivered.text` are `Text`. `ToolPart.input` is
  `ToolInput`. `Part.digest`, `Entry.digest`, `Cursor.digest`,
  `View.checksum`, `AppliedView.checksum` and `EditOp::Replace.expect` are
  `Digest`.
- Changed signatures: `ToolPart::new` takes `input: impl Into<ToolInput>` (a
  `Value` still works). `ToolPart::with_output` and `Delivered::new` take
  `impl Into<Text>`. `Cursor::new` and `AppliedView::new` take
  `impl Into<Digest>` (a `&str` or `String` still works). `part::body_digest`,
  `read::entry_digest` and `digest::checksum` return `Digest`.
  `digest::content_digest` (llm-runner's) still returns `String`.
- `ToolPart` keeps `attachments`, `approval` and `delivered` in one private
  box that exists only when one of them holds something, so a tool part (and
  every `PartBody`) is 160 bytes instead of 232. The three fields are no longer
  public. Read them with `attachments()` (a slice, empty when none),
  `approval()` and `delivered()` (both `Option`). Set them with the existing
  `with_attachments`, `with_approval` and `with_delivered`, or on a built part
  with `set_attachments`, `set_approval(Option)` and `set_delivered`. Setting a
  field to empty frees the box when nothing else is in it. `delivered_mut()`
  edits the delivered items in place (an empty slice when there are none); it
  can't add or remove items. The wire form is unchanged: a tool part encodes
  and decodes through a flat struct with the same fields, order and defaults.
- **Behaviour change:** tool-input equality, and with it `ToolPart`, `Part` and
  `Entry` equality, compares the canonical digests, that is the RFC 8785 (JCS)
  forms. Two inputs that differ only in whitespace, key order, escapes or number
  spelling are equal, and so are `1` and `1.0`. Part and entry checksums
  already matched for inputs that differ only in their JSON spelling.
- An input built from text is written as that text, also inside
  pretty-printed output, where a `Value` was re-indented. Decoding from a
  `Value`, as every decode path of this crate does, keeps the compact text, so
  re-encoded bytes are unchanged.
- serde_json is used with `raw_value` (input text is written verbatim) and
  `float_roundtrip` (a value's text parses back to the same value, so
  checksums computed from the text equal those computed from the value).
  `serde_jcs` 0.2 and `sha2` 0.10, which llm-runner already uses, are direct
  dependencies for the input's canonical digest.

## 0.3.8

- Add optional Setup and Conditions `statement_epoch`: 1 to 64 visible ASCII
  characters, minted fresh in memory at every Setup and never repeated within
  the session's life. Keep `compaction-statement-seq/v1`, now epoch plus stamp;
  providers may declare it only on 0.3.8 or later. None declared it under 0.3.6.
- Check epoch presence and value before stamps or notice numbers. Drop foreign
  epochs and stamps without an epoch whole, advancing nothing; answer dropped
  notices `setup_required` and refuse dropped rides `unknown_session` to trigger
  repair through Setup. Setup replaces both held values; a Setup with neither
  member clears both and preserves unstamped arrival order. Within one epoch,
  lower stamps give no runner state, including size readings, but still give
  entries and events.
- Add capability-gated `with_statement_order` builders and epoch validation on
  building, decoding and encoding. Encoding refuses a stamp without an epoch;
  decoding retains missing epochs so providers can request Setup. Deprecate
  `with_statement_seq` without changing its signature; remove it in the next
  breaking compaction release. Add regression tests and epoch wire vectors.
- Preserve declaration-order serialization, with epoch and stamp first when
  present and byte-identical 0.3.7 output when both are absent. Exhaustive field
  matching makes a forgotten serializer field a compile error.

## 0.3.7

- Add optional Setup `limits` with typed `Limits`, `PageLimits` and
  `WindowLimits` builders and W1.2 integer validation. The `after` page ceiling
  applies to every provider, continuing through the existing `next_after`.
- Add `COMPACTION_LIMITS_PROVIDES` (`compaction-limits/v1`), `provides_limits`,
  named-read `unanswered` continuation, the `select` / `too_many` refusal shape,
  Conditions `window_over_budget` and the matching ride cause. Deploy readers
  first; gate named-read caps, continuation, the flag and the cause on the
  provider declaration. Non-declaring providers keep full named reads. Budget
  rides do not imply cache loss and never refuse or end a step; ride once on
  first crossing and again only after another quarter of window growth.
- Clarify that the first notice after Setup is the same delta as later notices,
  not a transcript replay; providers already page for older entries. Neither
  this rule nor the page ceiling needs a capability. Allow only one Setup per
  notice pass, respecting the runner's existing backoff. Add wire vectors and
  decoding, boundary, refusal-shape and capability-projection tests.

## 0.3.6

- Add optional Setup and Conditions `statement_seq`, the
  `COMPACTION_STATEMENT_SEQ_PROVIDES` (`compaction-statement-seq/v1`) capability,
  its declaration helper and capability-gated builders. Runners MUST send the
  member only to declaring providers. Existing Setup and Conditions decoders
  ignore unknown members rather than refusing them; this does not remove the
  declaration requirement.
- Order runner state by a per-session stamp that never decreases across runner
  restarts; equal stamps describe the same state and are processed normally.
  Ignore runner state below the held stamp, independently of size-reading
  staleness. Setup authoritatively replaces the held stamp, even lower after a
  restore. Require Setup before restored-session notices and rides, with no
  subsequent sends built before the restore; document the bounded in-flight
  residual. Add wire vectors, integer-boundary and compatibility tests.

## 0.3.5

- Add optional notice Conditions `notes_tokens: {count, exact}` for pending plan
  and tool notes on the next request, not the last. Providers treat the notes as
  fixed prompt and add their growth since the last measured request when sizing.
- Add `COMPACTION_NOTES_TOKENS_PROVIDES` (`compaction-notes-tokens/v1`), its
  declaration helper and a capability-gated builder. Separate notes from
  `system_tokens` only for declaring providers; preserve legacy accounting for
  others. Keep counts out of rides and checksums; add wire and rejection tests.

## 0.3.4

- Add optional `signed_floor: {through}` to Setup and Conditions, with the
  `SignedFloor` type, constructors and capability-gated builders. Both request
  types are already non-exhaustive; existing constructors and wire messages stay
  compatible. Require runner 0.8.35 for its tool-set-change rule.
- Add `COMPACTION_SIGNED_FLOOR_PROVIDES` (`compaction-signed-floor/v1`) and a
  declaration helper. Only declaring providers receive the member; they treat
  covered signed parts as already gone for counting, holding and planning.
- Make the runner's render-time floor authoritative even for views retaining
  covered signed parts. Such views are not refused for retaining them. Keep
  the floor outside views and all view checksums.

## 0.3.3

- Add optional `Entry.speaks_for` with agent identity and an optional display-only
  registry name. Agent words stay attributed to that agent in summaries and
  context maps; attribution alone is not a notice or automatically swept.
- Gate projection on provider manifest `compaction-entry-speaks-for/v1`, read
  from the catalog at every Setup and retained until the next Setup. Providers
  deploy first and cannot withdraw the capability mid-session without restarting.
  Add the capability constant, declaration helper and gated entry builder.
- Exclude attribution from every checksum; stored marks can be backfilled with
  no digest or view rewrite. Wire vectors cover marked entries with and without
  notice, provider-declaration omission and digest preservation.
- Patch bump: `Entry` and the shared `SpeaksFor` are non-exhaustive with
  constructors. Require runner 0.8.34 for its optional name; no existing
  constructor or checksum shape changes. The operator approved the carried-agent
  attribution contract for release.
- Readers first: Magic Context deploys reading `Entry.speaks_for` and declares
  `compaction-entry-speaks-for/v1` before any runner sends the member. Core sends
  `notice` with `speaks_for` only to runners declaring `notice_with_speaks_for`.

## 0.3.2

- Add MV7: every accepted view of a moved-in session must cut through the
  entry the move's cut goes through or a later entry on the active path.
  Runners check handed-over views, `compaction.ride` answers and step
  boundaries, keep the view already in force on refusal, and report
  `view_refused` at a step boundary.
- Add `ViewRefusal::CutBeforeMove` (`cut_before_move`) with `moved_through`,
  the `mid` the move's cut goes through, for a missing or earlier cut.
  This is additive: `ViewRefusal` is non-exhaustive, and its `open_tagged!`
  decoder preserves unrecognized codes and their fields as `Unknown`, so
  older readers keep the new code and payload without interpreting them.

## 0.3.1

- Add optional `Conditions.last_prompt_view` to notices and rides to attribute
  `last_prompt_tokens` to the applied view used when the runner built the request.
  Positive versions name a view, `0` means no view, and absence means unknown.
  Send it only with `last_prompt_tokens`; providers ignore it without that reading.
  Explain how providers avoid compacting from stale readings after a newer view
  is applied; over-limit rides still act on their own estimate.
- No Setup opt-in is needed: `Conditions` has no `deny_unknown_fields`, so older
  providers ignore the new field, and the field enters no checksum defined in
  CONTRACT.md W7. Existing vectors and their checksums are unchanged.

## 0.3.0

- Add the `turn_system_cleared` ride form for confirmed clearing routes and
  define omission on other routes. `RideForm` is now `#[non_exhaustive]`, a
  breaking source change: downstream matches must add a wildcard arm. Unknown
  form strings still decode by skipping them, falling back to `ToolResult`
  when no known form remains. Ride token-count semantics are unchanged.
- Require llm-runner 0.8.29 for the coordinated delivery contract.

## 0.2.12

- Align the runner dependency with 0.8.28.
- Add runner-sent Setup opt-in `view_anchor`. Providers include `built_through`
  and `new_signed` in views and their checksums only for opted-in runners; without it,
  preserve the pre-anchor sealed shape byte for byte. Future checksummed view
  fields also require an individual Setup opt-in.

## 0.2.11

- Add `NoticeOrigin.keep`: default false, omitted when false, and included in
  the entry digest only when true. Existing vectors and entry digests stay
  unchanged. The owner marks notices carrying the person's own words; providers
  never drop them automatically, but an agent's explicit drop still may.
- Clarify RD3's one cache clock per session: a serving-model change invalidates
  earlier touches, even after a switch away and back, and expiry remains unknown
  until a touch on the model now serving.
- Roll out runners and providers that decode `keep` before core sends it; core
  sends it only to runners declaring `notice_keep`.

## 0.2.10

- Define compaction-item refreshes: accept adding one, refuse removing one
  with `plan.compaction_item`, and allow refusing or applying provider, preset
  and params changes. Applied changes trigger Setup; the last view stays in
  force until its replacement, never exposing the whole history at once.
- Add optional `AppliedViewAnswer.applied_by`, recorded from the attested
  applying route, so providers replace foreign views without adopting their
  cuts or edits. Add optional `SetupRequest.child_harness` for child sessions
  when the parent's host cannot create them.
- Add checksummed optional `View.built_through` and open-string `new_signed`.
  Define `strip` as permission to drop invalidated signed parts strictly after
  an active-path message anchor, preserving PR5 and PR6. Document captured
  Anthropic evidence and the absence of Gemini evidence; encrypted reasoning
  is unaffected. Include wire and checksum compatibility coverage.
- Roll out providers that decode the new members before runners send them.

## 0.2.9

- Pin PR6's protection through trailing system entries: the newest entry with
  parts still keeps its final parts; when its role is `system`, the newest
  non-system entry with parts keeps its final parts too. Role, not `notice`,
  selects the entries, so a trailing user notice changes nothing. This strictly
  extends the original protections; every accepted view passes the old rule.
  Roll out the provider first, then runners: a runner checking the new rule
  would refuse views that a provider still on the old rule builds. Violations
  keep the existing `final_turn_removed` refusal and its zero-based edit index;
  no wire change.

## 0.2.8

- Clarify RD3 and the matching restart and `cache_expired` text: proven expiry
  requires every cache touch since the runner's own start, warms included,
  and the newest touch plus its reported lifetime to have passed. Expiry is
  unknown after start until a touch arrives; implicit caches never count as
  expired. Stopping warming leaves expiry at the last touch plus its lifetime.
  This is a text-only clarification with no wire change.

## 0.2.7

- Add provider rule PR6: a view never removes the turn the request ends on,
  the newest entry that has parts. Its last tool part stays (its output may
  be replaced), or at least one of its parts, and no cut reaches it. Runners
  refuse a view that breaks it with the new `rule` refusal
  `RuleBreak::FinalTurnRemoved` (`{"rule": "final_turn_removed", "index"}`),
  keeping the view in force, and report `view_refused` at a step boundary.
  `RuleBreak` is non-exhaustive, so older readers decode it as an unknown
  rule. New vector `view-rule-final-turn.json`.

## 0.2.6

- Add optional `Delivered.send_id`, ordered rendering `forms` and ride-text
  `tokens`, with builders and compatibility vectors. Absent members preserve
  existing bytes; unknown forms fall back safely. Counts follow the existing
  tokenizer-family rules and never enter part or entry checksums.
- Pin rides following their output through views and the runner's 24-hour
  post-cut retention condition. Eligible discarded rides leave the read
  projection with refreshed digests, no history rewrite and no notice;
  readers recognize that narrow exception. Served items never gain send ids
  or forms. Re-export llm-runner's dependency-free `rides` rendering helpers
  for shared string and content-list placement.

## 0.2.5

- `cache_expired` now means proven expiry only: the runner's own clock shows
  its last request for the session, keep-warm requests included, is older
  than the cache lifetime it requested. A runner that cannot tell, including
  after its own restart without a durable record of its last request, sends
  no `cache_expired` (RD3, F3). Providers treat the cause as a rebuild that
  costs nothing extra, so an unproven report could prompt needless provider
  work, including a new view, depending on the provider's policy.
- RD3 names what proof needs: the lifetime the runner asked the model
  provider for, the last request's time on the same clock, kept durably to
  survive a restart. RD5 says how a provider reads a missing cause, and the
  ride deadline's note no longer suggests a cold cache.
- A runner lists `cache_expired` in `detects` only for routes where it keeps
  that clock (RD5). The wire is unchanged.

## 0.2.4

- Add optional runner token counts on text, tool and file parts, assistant
  reasoning, and notice system text and tool definitions. Pages and notices
  name their opaque `token_family` and may identify whether it uses the model's
  own tokenizer with `token_family_exact`; absent counts still mean estimate.
- Define full-content coverage, part-count stability within a family, family
  adoption, measured-reasoning operands and freezing within an entry and family,
  and next-request notice-only surface counts. Drop entry counts first to fit
  the serialized compact entries-array budget; condition counts stay.
  Count metadata updates alone do not change entries or trigger notices;
  updates that also include a notice trigger send the notice normally.
  Count and family metadata enter no checksum, including on unknown part kinds.
- Add counted page and notice vectors, checksum-invariance and numeric-boundary
  tests, and stable canonical pretty-printed fixture-byte checks, plus typed
  round-trips for existing wire samples.

## 0.2.3

- The contract now says who may call the runner (W2.5). A runner admits a
  `compaction-runner/v1` route only when the daemon-attested caller is the
  session's selected provider, `compaction_item.provider` of the plan applied
  to the session, for every op on that role, reads included. Otherwise it
  refuses `compaction_not_permitted` at bind, and it may also refuse single
  calls. `detail.reason` is an open string; `provider_mismatch`,
  `no_compaction_item` and `session_not_held` are defined. Before, the
  contract did not specify this check.
- When a change takes effect that leaves a caller without that authority (a
  different provider, no compaction item, or the runner no longer holding the
  session), the runner closes that caller's routes or refuses every later call
  on them. A runner may instead refuse a refresh that changes the provider.
- On `compaction_not_permitted`, or when the runner closes such a route, the
  provider suspends work for that session, keeps its state and resumes only
  after a later Setup from the same runner for the same session answers
  `ready`. A runner calls Setup on the new provider when
  an applied plan changes provider (S1).
- Add `codes::COMPACTION_NOT_PERMITTED`, the `not_permitted_reasons`
  constants and `Refusal::compaction_not_permitted`, with the
  `refusal-compaction-not-permitted.json` vector. The crate supplies the wire
  form only; runners implement the check.

## 0.2.2

- The contract now requires a runner whose Setup is refused (any code) or
  unanswered, with no view applied, to end the current run `error` with
  `provider_code: compaction_unavailable` before any model call, and to call
  Setup again before the next send (W1.3a, S1). Before, a refused Setup left
  such a session running without compaction. A runner with an applied view
  keeps using it and calls Setup again at its next S1 trigger.
- Add optional `Entry::completed_at` and `with_completed_at` for the host's
  completion timestamp in epoch milliseconds, under the same integer rules as
  `written_at`. Missing fields decode as absent and are omitted on the wire.
- Specify which host stamp each runner returns, and that the field is absent
  while an entry is unfinished. Time markers use `completed_at`, or
  `written_at` when it is absent; moved or imported history keeps the clock
  skew caveat (U3).
- Specify that a stored entry may gain a previously absent `completed_at`
  without a transcript change: it enters none of the W7 checksums, and adding
  it alone needs no notice (P5, N1, W4.9, W5.2).
- Add optional-timestamp round-trip and integer-boundary tests, plus a vector
  and tests showing unchanged entry digests. Existing vectors are unchanged.

## 0.2.1

- Depend on llm-runner 0.8 (the one-based entry contract).
- Add inserted-image wire types: PNG images on user-role inserted messages,
  rendered after their texts without tag numbers. Images count toward the
  view's size and checksum; empty image arrays are omitted and hash as absent.
  Specify the runner's required `unsupported_edit` (with the insert's edit
  index) for images on other roles, non-PNG media types and invalid standard
  padded base64. Wire decoding validates neither; the view library adds the
  checks.
- Add optional `accepts_images` to Setup and conditions: absent means unknown,
  and a provider inserts images only when the runner reports `true`.
- Specify that a message id is never given to a different message within a
  session, even after a revert or branch switch, and that providers key durable
  part state on both the message id and the part id (P6).
- Note that `step-transform-provider/v2`'s `pre_user` hook carries an optional
  `at_ms` taken on the runner's machine, so gaps against write times from that
  machine have no clock skew; without it the provider uses its own clock (U3).
- Add image-insert, image-capability Setup and image-refusal vectors (assistant
  role, non-PNG); existing vector bytes are unchanged. Add tests for image
  checksums, empty-image normalization and absent/true/false capability.
- Vector regeneration skips writing a file whose bytes already match.

## 0.2.0

- **Breaking:** a notice's `newest` is now optional and absent only for an
  empty transcript, including after a revert. Construct notices with
  `NoticeRequest::new(seq, conditions)` and add a cursor with `with_newest`.
- Allow signed parts to be omitted as an oldest run, a newest run, or both,
  while still refusing a gap between kept signed parts (PR2).
- Specify that empty tool `attachments` and `delivered` and notice `events`
  and `entries` may be omitted, decode as empty, and are omitted for checksums
  (W1.6). Add an entry checksum vector with both attachment forms.
- Restrict the contract's own integer fields to 0 through 9007199254740991
  for exact JavaScript round trips, with named `invalid_params` refusals;
  opaque JSON payloads keep their numbers unchanged (W1.2).
- Refuse a read's `limit: 0`; a supplied limit must be at least 1 (W5.4).
- Qualify byte-identical reply rendering: cleaning must change nothing else,
  including surrounding whitespace (T7).
- Explain that a view may hide the newest number and the runner replaces a
  lower number the model then writes with the assigned one (W6.4).
- Adopt step-transform-provider/v2: answer `role.describe` and
  `transform.declare` on any route of that role, and refuse an unbound
  `transform.hook` per call with `route_unbound`, without changing compaction
  route requirements (W2.1, W2.4). Retire the transitional rule for
  step-transform v1 hook routes, along with the `session_mismatch` refusal
  code, its constructor and its vector.
- Add vectors for an empty-transcript notice, accepted and refused integer
  boundaries, and a refused zero read limit; refresh vector checksums.

## 0.1.0

- Introduce the `compaction-provider/v2` and `compaction-runner/v1` wire contract.
- Provide forward-compatible wire enums, extensible construction APIs, and
  JSON vectors for requests, answers and refusals, round-trip tested, with a
  SHA256SUMS manifest.
- Use the published runner contract's canonical content digest and existing
  `session.send` / `run.result` protocol.
