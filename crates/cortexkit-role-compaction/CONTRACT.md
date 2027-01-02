# The runner and compaction-provider contract

Protocol: `compaction-provider/v2` and `compaction-runner/v1`.

This contract is what a runner and a compaction provider implement. Part A states the behaviour each side owes the other. Part B is the wire reference: every op, every field, every refusal code. Both parts are normative. Where they disagree, that is a defect in this document.

The request, answer and refusal examples in `test-vectors/compaction-v2` round-trip through this crate’s wire types in `wire_vectors_round_trip`; validation examples assert the expected decoding refusal, and checksum examples assert equality after normalization (W1.6). Image-refusal examples pair a request with the runner's required answer; the wire tests round-trip both, not perform edit validation. The unit tests cover part round-trips, compact forms, canonical checksums, and parameter error paths; they do not implement runner behaviour.

**Who owns what.** This crate publishes the wire types in Part B. A separate view library, the `cortexkit-compaction-view` crate, provides applying a view, the provider-rule check, the render plan (W6.3), the reply cleaning (W4.6), the model-to-rules defaults (W3.3), their WebAssembly build for runners written in JavaScript, and JSON test vectors. The library is published on crates.io with a versioned API and depends on this contract crate.

# Part A: behaviour

## A1. Roles, capabilities and routes

| Id | Rule |
|---|---|
| R1 | The runner holds the transcript, renders every request, and knows nothing about how history should be edited. The provider decides every edit. |
| R1a | An op's prefix names the side that serves it: `compaction.*` is served by the compaction provider; `session.*` and `run.*` by the runner. |
| R2 | Capabilities pair by side. The provider declares `compaction-provider/v2` and serves `compaction.setup`, `compaction.notice`, `compaction.ride`. The runner declares `compaction-runner/v1` and serves `session.entries`, `session.apply_view` and `session.applied_view`. A capability's version counts per name, so the new name starts at v1. |
| R3 | The provider also uses llm-runner's `session.send` and `run.result`, as published in `llm-runner/v1`. This contract does not change llm-runner. |
| R4 | All of these are calls over routes. A bus is not used. |
| R5 | A session's preset is a name only. The provider decides what each preset enables; the runner never sends feature flags. |
| R6 | A session's provider also serves its tools (`tool-provider/v1`: `tool.catalog`, `tool.call`) and the `pre_user` hook (`step-transform-provider/v2`, defined by the `cortexkit-role-step-transform-provider` crate from 0.5.0: `transform.declare`, `transform.hook`). This contract does not redefine them. |
| R7 | Every compaction call and every `transform.hook` is about the session its route is bound to. Each side opens one route per session and per role to the other (W2); step-transform discovery and declaration may also use a route without a session (W2.1). No request body names a runner, a session or a project. |
| R8 | Identity comes only from the daemon: the caller is the module the daemon attests for the route, the session is the route's bind identity, and the project is the daemon's scope stamp on the route. Refusals: W2.4; who may call the runner: W2.5. |


## A2. The neutral part model

| Id | Rule |
|---|---|
| P1 | An entry is every record of the host's transcript, on the active path, that the model sees or that holds part of what it sees, in host order. Marker records are never entries. One rule for every host; which storage records it means per host is W4.2. An entry may have no parts, and then renders nothing. |
| P2 | The part model covers every content type of the AI SDK's provider prompt (LanguageModelV4), so every model provider's history maps to it (W4.2 to W4.5, W4.10). |
| P3 | A tool part is one item at the call's position, holding both call and result even when the host stores them apart. Dropping it removes both. |
| P4 | Compact detail keeps what the provider plans with and leaves out the bulk (W4.8). Checksums use the full-detail projections defined in W7, minus the metadata W7 lists. |
| P5 | A stored entry changes only when a tool call in it gets its result (even when the host stores that result in a later message) or a send is delivered with one of its results (W4.9). It may also gain a previously absent `completed_at`, stored `speaks_for` attribution, `host_parts` facts or `host_frames` facts, none of which is a transcript change (W4.9, W7). Count metadata updates alone (W4.11) are not entry changes; an update that also includes a notice trigger still sends the notice normally. Any other change is a transcript change. Adopting unknown-number stretches is also not a transcript change (T9–T10, W7). A running tool part that settles as omitted is not an entry update: it loses its number, so the numbers after it move, and the runner serves it as a transcript change (W4.12 O5). |
| P6 | Within a session, a message id is never given to a different message, even after a revert or branch switch; the same message keeps its id if it returns to the active path. A part's id is unique within its message, so within the session's state a provider identifies a part by `(mid, part id)` and keys durable part state on both. |

## A3. Tag numbers

| Id | Rule |
|---|---|
| T1 | Only the runner counts. A part's number is the checkpoint of the session's latest compaction marker on the active path, plus the part's position (counting from 1) among the numbered parts from the marker's first kept entry on. Hosts append markers at the tail and point at the first kept entry, so the count starts there, not where the marker sits. Which parts are numbered: W4.7. T9–T10 govern stretches whose numbers the runner cannot establish. |
| T2 | The checkpoint a runner writes on a marker is the highest number before the marker's first kept entry. The first numbered part from there then gets checkpoint + 1, which is the number it already had, so a cut never changes a number. With no marker on the active path the checkpoint is 0; for a session moved in, it is the number handed over at the move (A13). T9–T10 govern stretches whose numbers the runner cannot establish. |
| T3 | The runner stores the checkpoint durably together with its marker: in OpenCode 2's compaction row metadata, in OpenCode 1's marker compaction part (or the runner's own store keyed by the marker's message id, written before the marker is reported), in Pi's compaction entry under `details.cortexkit_checkpoint`, in a host’s own marker record. If a revert removes the latest marker, the previous one applies again, and recounting gives the same numbers as before. T9–T10 govern stretches whose numbers the runner cannot establish. |
| T4 | Numbers are contiguous on the active path. After a revert or a branch switch, counting continues from what remains, so a removed number is given to the next new part. In a `numbers_unknown` stretch (T9–T10), the numbers still exist and stay contiguous, but the runner cannot serve them and never gives them to other parts. |
| T5 | The provider never computes a number. It keys its state by part identity, and refuses a context-management tool call (`ctx_*`) whose own message is no longer in the transcript, so a reused number never reaches another part. |
| T6 | The runner renders the prefix (W4.7) in front of every numbered part's text. Neutral text never carries it. Bytes from a `replace` edit are final and get no prefix. |
| T7 | A model reply's text is cleaned of tag notation (W4.6) when the runner maps it to neutral text and when it renders it. Whether the runner also cleans what it stores is its own choice. If the model's leading prefix named exactly the number the runner assigns and the reply holds no other tag notation, and cleaning changes nothing else, the reply renders byte for byte as the model wrote it. |
| T8 | The numbering rules of this contract apply to a session from a marker on. A session that ran under other rules switches only at a new marker whose checkpoint is the highest number its model has seen, which the move (A13) writes. The marker records only the checkpoint; ordinals need nothing from it (MV4). |
| T9 | Numbers are defined per stretch between two stored checkpoints; bounds are a stored marker checkpoint, the session start (0), a move's checkpoint (A13), or the window's base. A stretch keeps its numbers only when counting its numbered parts up from the checkpoint below lands exactly on the checkpoint above. Otherwise the whole stretch is `numbers_unknown`: part of it was counted differently when its requests were sent, and nothing identifies which part. Stretches that land exactly keep their numbers, including those below a failing stretch. |
| T10 | Before serving its first read after the start that adopts unknown-number stretches, the runner fixes the unknown range durably. It serves those entries the same way for the session's life: the range never shrinks or grows, so every entry's digest is the same on every subsequent read. Adoption is not a transcript change and needs no notice, even when entry digests change; W7 defines provider recognition of previously numbered entries. |
| T11 | Every view the runner accepts carries a `cut` through the last `numbers_unknown` entry or a later entry on the active path, so no such entry renders numbered text without its prefix (T6). The runner checks this wherever it checks a view (`session.apply_view`, a ride's answer, and each step boundary), refusing a view with no cut or an earlier cut as `cut_before_numbers` (W6.5). It keeps the view already in force; at a step boundary it reports `view_refused`. Like MV7, this is a runner-owned check, not a view-library check. |

## A4. Setup

| Id | Rule |
|---|---|
| S1 | The runner calls `compaction.setup` (W5.1) when it starts serving a session whose preset has a compaction provider, when a compaction item is first applied or the applied item's provider, preset or params changed (to the current provider, W2.5), after its own restart, before the next send after a Setup that failed with no view applied (W1.3a), and when a notice answers `setup_required` or a ride is refused `unknown_session`. |
| S2 | Setup either answers `ready` or fails with a refusal (W1.3) naming why. It never carries content, and the provider never reads the transcript inside it. |
| S3 | A second Setup for a session the provider already holds keeps the provider's state, except that it replaces the held statement epoch and stamp (W3.5); both sides restart the notice count (W5.2 `seq`). |
| S4 | If the applied view differs from the one the provider holds (version or checksum), the provider reads the runner's with `session.applied_view` and adopts it unless it is foreign (W5.6). |
| S5 | The provider sets no ceiling or percentage on the runner. |
| S6 | A runner that has asked for Setup during a notice pass does not ask again in that pass; it waits out its existing backoff. This is runner-side scheduling, not a new provider obligation. |
| S7 | `view_in_setup: true` (W5.1) says something about this one Setup: before the runner renders the first request after it, it takes the newest view that it accepted before the answer `ready`, and applies it under the usual boundary rules. So a view can still be refused there, and a newer one can replace it. The flag holds only when the session had no view in force, and never for a retry whose bytes are frozen. A provider that has a first view in time sends it with `session.apply_view`, waits for `accepted`, and only then answers `ready`, all within the time the runner gives a Setup. It never holds `ready` back for a view that isn't ready: it answers, and the view comes later like any other. A view accepted after `ready` may miss that request. Without the flag, a provider doesn't delay `ready` for a view. |
| S8 | A person can leave compaction to the host. The provider then answers Setup with `host_compacts` instead of `ready`, but only to a runner that said `host_can_compact: true` in that Setup (W5.1); to any other runner it answers as if the person had not. From this answer on until the next Setup the host compacts by itself, and the runner neither switches that off nor writes a marker for this provider. With `head: true` the provider sends views that only insert messages at the start: no cut, no drop, no replacement. The runner refuses any other edit as `unsupported_edit`. With `head: false` it sends no view at all. When the host's own summary takes the place of the first messages, inserted messages stay in front of it. `host_compacted_through` (M3) isn't sent, because no view waits for it. Notices go on as always, so that the provider can still search and recall the transcript. When a Setup changes from `ready` to `host_compacts`, the runner drops the applied view; the host's next request holds what the host itself loads. |

## A5. Notices

| Id | Rule |
|---|---|
| N1 | After every durable change to the transcript (W5.2 "When"), the runner calls `compaction.notice` with the new and changed entries in compact form. An entry only gaining `completed_at`, stored `speaks_for` attribution, `host_parts` facts or `host_frames` facts does not require a notice; neither do count metadata updates alone (W4.9, W4.11). An update that also includes a notice trigger still sends the notice normally. The only notice allowed without a change is one wake notice for a session whose read was refused `transient`, once the runner can answer it: the next `seq`, current conditions and applied view, and no entries or events (W5.2). N3 still applies. Adopting unknown-number stretches requires no notice (T9–T10, W7). |
| N2 | The provider answers at once and does the work afterwards. The runner never waits on that work. |
| N3 | The runner sends a session's notices one at a time: the next only after the previous one was answered. Changes made while a notice is unanswered go into the next notice, so a slow provider never builds a queue. Before a ride, the runner sends any change not yet noticed. |
| N4 | A notice is a convenience, not the source of truth. On every notice, the provider keeps its own position and reads any gap with `session.entries`. A conforming provider therefore needs nothing new to handle a content-free wake notice (N1). |
| N5 | Check the statement epoch first (W3.5). A dropped foreign-epoch notice advances nothing, including the held notice `seq`. Of notices that pass that check, one whose `seq` is not greater than the last one handled since the latest Setup is ignored. |
| N6 | The first notice after Setup carries only entries newer than the entry Setup named in `newest`, plus entries changed since that Setup, subject to the ordinary notice budget (W4.11). Like every later notice, it is a delta, not a replay. The provider pages with `session.entries` for older entries (N4); providers were already required to do so. No capability is needed. |

## A6. Reads

| Id | Rule |
|---|---|
| D1 | `session.entries` (W5.4) returns entries by ordinal, message id or tag number, in compact or full detail, paged by size. It reaches the whole active path, including entries a cut leaves out. |
| D2 | Full detail is for readers of exact content (the summarizer, `ctx_expand`); compact is for catching up. |
| D3 | The runner does not have to serve reads before Setup completes. |

## A7. Views

| Id | Rule |
|---|---|
| V1 | A view (W6) is a version, a checksum, and edits over the transcript addressed by message and part id. Everything not named is rendered unchanged. |
| V2 | Views are cumulative: each one carries every edit of the previous view, unchanged or changed in place (a changed edit takes the new version as its `since`, W6.2), plus new ones. Never both an old and a new replace of the same field. An edit leaves only when a revert removes the message it names, except that a provider replaces a foreign view whole (W5.6). |
| V3 | Edits: drop, replace, insert, cut (W6.2). |
| V4 | The provider hands over a view with `session.apply_view` (W5.5), or inline in a ride's answer. The runner checks it (W6.5), answers in the same call, stores an accepted view durably, and applies it from the next step boundary, never in the middle of a step, except when the step's own request rides first (RD9). How the runner stores views is its own choice; storing each one as the edits new since the previous one is fine. |
| V5 | A view is always sent whole, in one call. A provider refuses by name (`view_too_large`, logged on its side) to send a view over 3 MiB of JSON. There is no fetch-by-version op. |
| V6 | A refused view changes nothing: the runner keeps applying its previous view, except when W6.6 requires dropping an applied view whose cut's message left the active path. The provider does not send a refused view again. |
| V7 | After a revert removes the message an applied view's cut runs through, the runner drops that view and its window, reports `view_refused` with `unknown_message` and `transcript_changed`, and follows W6.6's no-view rules until the provider sends a new view. Otherwise it renders with the edits whose messages still exist (W6.6). |
| V8 | Between two views, while the transcript only grows, the runner sends exactly what it sent before plus what is new, so every such request extends the previous one byte for byte; a revert, branch switch or host edit can break that before a newer view arrives (W6.6). Whether the model provider's cache still holds it depends on the cache's lifetime and on the rest of the request staying the same (A9). |
| V9 | Runners render from the render plan (W6.3) that the view library computes, applied to their own host messages, so kept parts go out byte-identical (signatures, encrypted reasoning, item ids, cache markers). The provider uses the same library to know what the model sees, so the two cannot drift. |

## A8. Provider rules

| Id | Rule |
|---|---|
| PR1 | The runner declares the session's rules (W3.3) on Setup and in every notice and ride. Only it knows the route and the account. It sets `signed_parts` from the model catalog's `capability.preserved_reasoning` fact for the serving model: `true` gives `bound`, `false` gives `none`. When the catalog has no value, the view library's defaults by model family apply, so runners keep no table of their own. |
| PR2 | Under `signed_parts: bound`, a kept bound part (`seal: signed` or `seal: encrypted`, W4.3) is valid only while everything rendered before it, apart from parts left out as allowed here, renders as it did when the part was generated. Among the session's signed parts, those left out may form only an oldest run, a newest run, or both. An encrypted part has no such allowance: leaving one out is an edit before every later bound part generated while it was present. A kept encrypted part is also invalidated by any bound part, signed or encrypted, left out before it that was present when it was generated. Any other edit before a kept bound part invalidates it. The provider writes the companion drops this requires into the view; the runner refuses a view that breaks it, except for the explicitly authorized stripping of newer bound parts in W6.1. |
| PR3 | A tool call is never separated from its result. |
| PR4 | `history_edit_cost: full_resend` changes nothing in the runner. It tells the provider that any edit to history already sent costs a full resend. A runner that cannot tell whether requests are chained (for example where an auth plugin chains) declares `suffix`. |
| PR5 | A sealed part (signed or encrypted) can be dropped but never replaced; neither can a provider-executed tool part (the host replays it by reference). |
| PR6 | A view never removes the final parts of the transcript's newest entry that has parts. Entries with no parts (a step the runner has opened but not filled, or a message whose tool results ride inside the calls) render nothing and never count. When the newest entry with parts has role `system`, the newest entry with parts whose role is not `system` is also protected: skip any run of trailing system entries to find it. Select by role, never by the optional `notice` mark. A trailing user-role notice changes nothing: the request already ends on a user message, which every provider accepts. For each protected entry, when it holds a tool part (a call and its result as one item), its last tool part stays, though its output may be replaced; otherwise at least one of its parts stays; and no cut reaches it. Without this the request can end on the model's own reply, including before standalone system deliveries, which providers refuse. These protections are a strict superset of the original newest-entry rule: every view accepted by this rule also passes the original rule. Roll out the provider first, then runners: a runner that checks this rule refuses views that a provider still on the original rule may build. The provider builds views that keep the protected parts. The runner checks the rule wherever it checks a view (`session.apply_view`, a ride's answer, and each step boundary) and refuses a view that breaks it with the existing `rule` refusal `final_turn_removed` (W6.5), whose `index` is the zero-based edit after which protected parts are gone, keeping the view already in force; at a step boundary it reports `view_refused`. |
| PR7 | For a provider declaring `compaction-media-limits/v1`, the runner adds `media` (W3.3) to the session's rules: the media limits of the serving model at its serving provider, taken from that model's catalog row, plus any limit the runner applies by its own policy where the catalog has no value. Each limit is stated or absent on its own; absent means unknown, never unlimited. The runner resolves the limits when it admits the serving model and states them again whenever the serving model or provider changes. |
| PR8 | A provider declaring `compaction-media-limits/v1` removes media parts by its own policy (W6.2), so that its views stay within the stated `media` limits as far as removal allows. It never removes the parts PR6 protects, and RD7 covers a request that is still over. |

In PR2 and PR6, a part means a part that is not omitted (W4.12). An omitted
part is never rendered, so it is never before or after anything in a request,
and an entry whose parts are all omitted counts as an entry with no parts.

Under `signed_parts: bound`, every rule this contract states for signed parts
covers both bound seals, `signed` and `encrypted`: the signed floor (W3.5),
`generated_under`, the `new_signed: "strip"` permission (W6.1) and the
`signed_part_invalid` refusal. Only PR2's allowance for leaving parts out
differs between them. The wire names `signed_parts`, `signed_floor`,
`new_signed` and `signed_part_invalid` stay as they are.

## A9. Rides

| Id | Rule |
|---|---|
| RD1 | Before a model request that rewrites the model provider's cache anyway, or that would not fit, the runner calls `compaction.ride` (W5.3) with every cause that applies, and waits up to its deadline. For providers declaring `compaction-limits/v1`, it also rides on the soft window-budget schedule in W3.5; that cause does not imply a lost cache. |
| RD2 | The answer is a view or nothing. A late or missing answer means the request goes out with the view the runner has, or with one that waits (RD9). |
| RD3 | Cache expiry is the runner's knowledge (W5.3), and `cache_expired` means proven expiry. A runner may report it only when it holds every cache touch for the session since its own start, warms included, and its own clock shows that the newest touch plus that touch's reported lifetime has passed. After a runner start, expiry is unknown until a touch arrives; an older durable request record alone is not proof. A cache touch proves nothing about another model's cache: the runner keeps one cache clock per session, touches recorded before the serving model changed do not count (even when switching away and back after a content-filter fallback), and after a change it reports no `cache_expired` until it records a touch on the model now serving. An `implicit` cache is never reported expired. When warming stops, expiry follows at the last touch plus its lifetime, not at the time warming stopped. A runner missing any touch or its reported lifetime, including behind a host that warms without reporting touches, sends no `cache_expired`: the cache may still be warm, and a compaction provider treats `cache_expired` as a rebuild that costs nothing extra. |
| RD4 | The runner's hard model-request limit is its own usable window (W3.4). It rides with `over_limit` only on an exact count above that window before sending, or after the model provider refuses a request for length. After a length refusal the ride carries the provider's count, and the runner applies the answer and resends the step once; a second length refusal or an unanswered ride ends the run `error` with `provider_code: context_overflow` and the provider's numbers. An estimate may trigger the soft window-budget ride (W3.5), never a refusal, an `over_limit` ride, or a pre-send `context_ceiling`. |
| RD5 | Setup lists the causes the runner can detect (`detects`). A cause the runner cannot detect is unknown to the provider, never "did not happen". A runner lists `cache_expired` only for routes where it can meet RD3; a route that cannot leaves it out. If `cache_expired` is absent from `detects`, the provider treats expiry as unknown. If it is listed but absent from a ride's causes, expiry was not proven for that ride; that does not certify the cache is warm. |
| RD6 | A one-step fallback is not a model change: a resend to another model after a refusal, or a model provider's own server-side fallback. The session's model stays as it was in the conditions, and no ride happens. |
| RD7 | Before sending, a runner that states `media` checks the request against those limits. When it breaks one, the runner rides with `media_over_limit` (W5.3), naming each broken limit in `media_over`, and applies the answer. When the answer is `nothing`, or the request still breaks a limit, the runner's last resort (W4.5a) replaces media items with a note, in the order below the table, and sends. It never replaces media in a person's message that the model has not yet answered: when that alone breaks a limit, the send is refused `media_too_large` (`llm-runner/v1` §9.12). Outside this rule a runner never removes or replaces media in a request on its own. A media item that can't be sent at all (an unsupported type, or one item over the model provider's per-item limit) is not a stated limit: removing other items can't help it, so the runner replaces that item with the note (W4.5a) without a ride. |
| RD8 | When the model provider refuses a request for its media (too many items, a request too large), the runner rides with `media_over_limit`, applies the answer, uses its last resort if needed, and resends the step once. A second media refusal ends the run `error` with `provider_code: media_limit_exceeded`. A runner whose host runs the model loop rides at once after the refusal; it meets the resend rule when the host's next request for the step, its own retry or the next run, carries the applied view and notes. If the host makes no further request, the run ends `error` with `provider_code: media_limit_exceeded`. A media refusal is never `context_overflow`, and its ride never carries `over_limit`. |
| RD9 | A provider can hand over a view just after a step's boundary and before its request. If that step rides and the ride brings no view that the runner can apply (the answer is `nothing`, late, missing or a refusal, or its view is refused), the runner applies the accepted view that waits to this very request, checked as at a step boundary. The cache is rewritten anyway, and otherwise the next request would rewrite it once more. A view that the ride brings goes first; the waiting one counts only without it. If the waiting view is refused, the request goes out under the view in force, and the next notice carries `view_refused`. After a length refusal, an applied waiting view counts as the ride's answer (RD4). For a ride with `window_over_budget` alone, the runner may leave the view to the next boundary. |

**The order of RD7's last resort.** The choice follows from the transcript under
the applied view alone, so a runner needs to remember nothing, and a restart
changes nothing. The steps below keep it the same from request to request, so
that the model provider's cache survives. A runner may also keep out what it has
once replaced, until a view removes the item, and choose only among the rest.

1. **Wide images first.** When `long_edge_above` is the only limit still broken,
   counted after the items that can't be sent at all are gone, the runner looks
   at the images with a side over `px`. If they are at most a quarter of `above`
   (rounded down) and none of them must stay, it replaces exactly those, all of
   them. One wide screenshot then doesn't push out a new old image with every
   image that arrives. With several broken rules, each is held against its own
   `above`; if one of them has more wide images, step 2 applies to all. An image
   whose size can't be read doesn't count as wide.
2. **Otherwise oldest first, in steps.** The runner replaces the oldest items, and
   the number it replaces is the number by which the request is over the limit,
   rounded up to a multiple of a quarter of the limit (rounded down, at least
   one). For `request_bytes` the same goes for the bytes. At a limit of 100
   images, the 101st makes the oldest 25 go, and the next change comes with the
   126th. Replacing only what is over would move the border, and lose the cache
   behind it, with every new image. When several limits are broken, the one that
   needs the most decides.

A media item in a person's message that the model hasn't answered yet always
stays, also when that leaves a step incomplete, as long as the request fits. A
wide image in such a message therefore makes step 2 apply for that one request.

## A10. A person's message (`pre_user`)

| Id | Rule |
|---|---|
| U1 | Before storing a message a person wrote, the runner runs the `pre_user` hook of `step-transform-provider/v2` and stores the message with the provider's prepend and append operations. |
| U2 | The provider declares the hook for presets that use it with a budget of 1,500 ms and `on_unavailable: pass`: on a timeout or an error the message is stored unchanged. |
| U3 | For a time marker, the provider takes the previous message's `completed_at`, or its `written_at` when it has none (W4.1), and compares it with the new message's time: the `pre_user` hook's optional `at_ms`, taken on the runner's machine (`step-transform-provider/v2`), or the provider's own clock when `at_ms` is absent. Times from the same machine carry no clock skew. Gaps against moved or imported history, or between different clocks, are estimates. |

## A11. Messages and runs the provider asks for

| Id | Rule |
|---|---|
| SR1 | The provider queues text for the session's model with llm-runner's `session.send` (W5.7), as a template send with a delivery order: `["tool_result"]` for routine text, `["steer"]` only for text the model must act on. |
| SR2 | `tool_result` text is rendered with the next tool result, the first time that result is sent, and never starts a model step. The runner presents it in the tool part's `delivered` list (W4.4). |
| SR3 | The provider runs its summarizer as a run in a child session it owns (`session.send` with run settings, then `run.result`). Nothing in it reaches the parent's transcript. |

## A12. Host marker and forks

| Id | Rule |
|---|---|
| M1 | Once a view with a cut has applied, the runner writes its host's own compaction marker at the cut (OpenCode's compaction message, Pi's compaction entry, a host’s marker record), with the checkpoint of T2, and reports it in its next notice. This applies to any compaction provider. |
| M2 | The marker names the session it was written for. A marker naming another session means the session is a fork. The runner enrolls a fork only for a provider that declares `compaction-forks/v1`, and only when it can state `forked_from` (M4). If it can't name the origin, because it doesn't know that session any more or never did, it may take the copied marker for a summary that the host wrote by itself. It then names the newest message before the marker in `host_compacted_through`, and M3 holds until a view of this session applies. It does so only for a provider that also declares `compaction-host-compacted/v1`, and only when it serves every message before the marker as an entry. Numbers that the model has seen keep their parts (T2). The provider starts without history for such a session and writes the summaries anew. In every other case the runner refuses to enroll the fork. |
| M3 | The host may compact by itself: it reached its own threshold before a view came, or the person ran it without the runner. Its own summary then stands in the host's request in place of earlier messages, and a view that edits those messages has nothing to edit. From then on the runner applies a view only when its cut lies at or behind the newest message that the host's summary replaces. Wherever it checks a view, it refuses one with no cut or an earlier cut as `cut_before_host_compaction` (W6.5). Until such a view comes, the host's own request goes out as the host built it. As long as that lasts, the runner names that message in `host_compacted_through`, in Setup (W5.1) and in every notice (W5.2), only to a provider that declares `compaction-host-compacted/v1`. It leaves the member out as soon as a view applies again. The provider writes the summaries that are missing up to that message and hands the view over with `session.apply_view`; it doesn't wait for its usual threshold. A ride meanwhile is answered as always: `nothing` when there is no such view. The transcript that the provider reads doesn't change: every message keeps its number and its text, and the runner serves neither the host's marker nor the host's summary as an entry. |
| M4 | `forked_from` in Setup (W5.1) names the session that a fork was split off from, and the last entry that both share. The runner states it only after comparing the two as they are now: every entry up to `through` has the same ordinal in both, and the same parts with the same ids, numbers and content. Only message ids may differ. Where the two stop matching, `through` ends before; if already the first entry differs, the runner leaves the member out and the session is a new one. An entry that was still being written when the fork was made isn't shared. A marker copied from the origin keeps its checkpoint (T2), so the fork's numbers go on from the origin's. The runner sends the member in every Setup until a view of the fork has applied. |
| M5 | The provider gives the fork a copy of what it holds for the origin up to `through`: the summaries that end there or before, and its edits to entries up to there. It finds the origin only under the runner that the daemon attests for the route (R8), and copies nothing when the origin's entry at that ordinal isn't `origin_mid`. If it holds nothing for the origin, the fork is a new session. From the copy on the two are independent: an undo, a deletion or a new summary in one changes nothing in the other. The provider hands over the fork's first view during Setup if it can (S7). Until a view applies, a fork with a host marker takes no step (`compaction_unavailable`), because its host doesn't load the messages before the marker. |

## A13. Moving a standalone session in

| Id | Rule |
|---|---|
| MV1 | This section applies only when a session moves onto a runner of a different kind: from the standalone plugin, or from another runner kind (MV6). A move between computers on the same runner kind carries the runner's session and the view it has applied unchanged, so the provider adopts that view and builds no first view. The provider's move (offline) refuses by name a session already moved or not fully summarized, builds the first view (history head and a cut through the entry just before the newest, so the newest entry stays in full), records it as its own, prints it with the standalone plugin's highest tag number, and writes the plugin's fence last. |
| MV2 | The runner’s move installs that view as its applied view, with the same version and checksum, and writes a marker whose checkpoint is that number. Setup then finds the view applied. A runner that cannot adopt a standalone session refuses the move. |
| MV3 | A session already using an earlier version of this protocol moves the same way, from its standalone host store. Its prior-protocol provider state is discarded first: the old provider store, the summaries and notes keyed by its former internal session keys, and the old move record and fence. No live ordinal conversion of that discarded state is needed; standalone data is converted by MV4. Turns that exist only in the runner’s store from the earlier move are not carried. |
| MV4 | The move converts every ordinal the provider stored for the session from the standalone plugin's counting to this contract's (W4.1, W4.2), so a session using this protocol has one counting rule for its whole life. It builds a map per message id: the message's standalone ordinal (from that host's standalone reader) and its entry ordinals under W4.2. Through that map it rewrites, in one transaction: summary ranges (their headings are what the model passes to the context-expansion tool `ctx_expand` to show summarized messages and parts again), the events and fact anchors tied to summaries, user-memory source ranges, and the raw-message search index. A range maps by coverage: its start goes to the first entry of its first message, its end to the last entry of its last message, so a Pi tool-result run folded into one standalone ordinal stays fully covered. If any stored ordinal cannot be mapped, the move refuses by name (`ordinal_unmapped`) and changes nothing. |
| MV5 | Claude Code sessions are not moved into this protocol. |
| MV6 | The same conversion moves a session between any two hosts or runners (for example OpenCode to another host). Two things come on top of MV4: the importer that copies the transcript hands the move a map from each source message to the target entries it became, since message ids change; and the session’s provider data (summaries, notes, search index) is re-keyed from the source `(harness, session)` to the target’s in the same transaction. Numbers continue from a checkpoint equal to the highest number the model has seen (T8). The target runner must be able to adopt the session. |
| MV7 | On a session moved in (MV2, MV6), every view the runner accepts carries a `cut` whose `through` is the entry the move's cut goes through, or a later entry on the active path. Numbers before that entry follow the source host's rules (T2, T8), so no view may show them. The runner checks this wherever it checks a view (`session.apply_view`, a ride's answer, and each step boundary) and refuses a view with no cut, or with a cut before that entry, as `cut_before_move` (W6.5). It keeps the view already in force; at a step boundary it reports `view_refused`. The provider's first view (MV1) already satisfies this, and each later view keeps its cut there or later. |
| MV8 | When a coordinator moves a session to another harness, the runner that holds the move list serves it to the provider in byte pages with `harness_move.list_page` (W5.8) on the session's `compaction-runner/v1` route. The list's bytes are the provider's move-in request, unmodified. The provider learns the list id, byte length and SHA-256 from the coordinator, not from this route, and checks the bytes it read against both before using them. |

## A14. Failures and restarts

| Id | Rule |
|---|---|
| F1 | Provider unreachable: the runner keeps applying its last view. An `over_limit` ride with no answer after a length refusal ends the run `error` with `provider_code: context_overflow` and the provider's numbers. |
| F2 | Provider restart: notices answer `setup_required`, rides are refused `unknown_session`, the runner calls Setup again, and the provider rebuilds from its store and one read from its last cut (the last transcript range it compacted). Statements dropped by the epoch check (W3.5) use the same answers to trigger Setup again. |
| F3 | Runner restart: it reloads its stored applied view and transcript and keeps applying them, and calls Setup again. Cache expiry is unknown until a cache touch arrives after that start. It reports `cache_expired` only with every touch since its own start and the newest touch's reported lifetime passed; never for an `implicit` cache (RD3). |
| F4 | One session's slow or silent runner never delays another session. |

## A15. Sealed history

A runner may keep the closed messages of a session in sealed parts and leave them there when the session moves to another harness (runner contract §9.31). For the provider, two things follow: it learns up to which entry the session is sealed, and a move hands it a list of only the entries in use. Both sides declare `compaction-sealed-history/v1`. Without it on either side, none of this applies.

| Id | Rule |
|---|---|
| SH1 | The runner sends `sealed_through` in every Setup (W5.1) and every notice (W5.2), as long as sealing gave entries of this session other part ids or digests than they had before, and only to a provider that declares the capability. It names the last such entry: its ordinal, its `mid` and its tag checkpoint, which is the number T2 would write on a marker whose first kept entry comes next. Absent means that no entry has other part ids than before, not that nothing is sealed: a runner whose part ids are block positions anyway never sends it. |
| SH2 | A seal is not a transcript change. It sends no notice of its own: the next notice carries the new value, and Setup always carries the current one. |
| SH3 | The runner seals only entries at or before the cut of the view it applies, and it waits while a newer view that the provider offered is unanswered. So no edit of a view ever names a part of a sealed entry. A runner may store later entries ahead of time (runner contract, `sealed_history.ahead`); it doesn't announce them, and nothing about them changes for the provider. |
| SH4 | The part ids of an entry up to `sealed_through` are the positions of its blocks. They replace the entry's earlier part ids once, when `sealed_through` first covers it, and its digest may change with them. A runner that still serves its own rows of a sealed entry hasn't changed any part id and doesn't announce the entry. Ordinals, mids, tag numbers and call ids stay. When `sealed_through` moves forward, the provider reads the entries after its previous value through the new one again if it keeps anything under their part ids. |
| SH5 | After a move with sealed history, the last entry of the sealed parts at the move is the border. Every later view keeps its cut at the border or after it. This replaces MV7's entry for such a move: the runner refuses an earlier cut as `cut_before_move`, with the border's mid as `moved_through`. |
| SH5a | A session can also get a border without a change of harness or computer: the runner lets the harness's own copy forget messages that the sealed files keep. This border is at or before the cut of the view in force, and the runner states it as `sealed_through` in the first Setup or notice after that view was applied, never before. SH5 holds from then on, and SH6 doesn't apply. Ordinals, `mid`s and tag numbers stay as they were. The digests of the messages up to the border can change, because they are served in the sealed form from then on. Their words don't. The runner refuses an undo past the border itself, so the provider never gets a transcript that ends before it. |
| SH6 | Without such a move or border, a cut may still go back before `sealed_through`. The runner then takes the entries after the new cut back into use, and the next notice and Setup carry the smaller value, or none. SH4 applies in the other direction: those entries have their earlier kind of part ids again. |
| SH7 | A move with sealed history hands the provider a list of version 2 (W5.9), through MV8's pages. Everything the provider stored up to the border keeps its ordinal and mid; only the session's name changes. MV4's map covers only the entries after the border, and MV6's checkpoint is the highest number the model has seen, as before. |
| SH8 | Such a move needs no summary of its own. The entries in use keep the reductions that the source's applied view already has: the list carries that view, and the provider carries its edits over to the new part ids. An edit it can't carry over exactly leaves the original part in place, and the provider's answer counts it. |
| SH9 | A chat of which nothing is sealed yet moves the same way: its list has no `sealed_through` and holds every entry. The provider still answers a first view, with a cut only where a summary exists already. |

# Part B: wire reference

## W1. Transport

**W1.1 Requests.** Every op is one request on a route. The body is the JSON object `{"method": "<op name>", "params": <request object>}`. A successful answer's body is the op's answer object.

**W1.2 Values.** The contract's own integer fields (ordinals, counts, sizes, versions, `seq`, and the like) are JSON numbers in the range 0..2^53−1 (0..9007199254740991), so JavaScript `JSON.parse` can round-trip them exactly. Decoding refuses a larger number as `invalid_params` naming the field. This ceiling does not apply inside opaque JSON payloads, such as tool `input` and replace `value`, or to the payload kept for an unknown tagged value (W1.5); those keep their numbers unchanged (W4.4, W7). Unknown fields on known objects are ignored (W1.4), not kept. Times are milliseconds since the Unix epoch, UTC. Sizes are bytes. Token counts the model provider reports (`usage`, `last_prompt_tokens`) are in the model provider's own tokens; runner-sent W4.11 counts use the response's `token_family` counter, which may be a stand-in (`token_family_exact`). Strings are UTF-8. An optional field that is absent is left out of the object, never sent as `null`.

**W1.3 Refusals.** An op that cannot be answered fails with the transport's error frame `{code, message, detail?}`. `code` is a stable snake_case name; `message` is text for people that no program parses; machine-readable fields go in `detail`. A refusal changes nothing on the side that refused.

A frame the daemon itself produced (`frame_too_large`, a closed route, and the like) carries the daemon-origin flag; a receiver never mistakes it for the peer's refusal.

Codes and what the caller does next:

| Code | `detail` | Meaning | Caller's next step |
|---|---|---|---|
| `invalid_params` | `field` | `params` does not decode into the op's request. | A bug in the caller: log it. On `compaction.setup` the runner applies W1.3a; on other methods it does not retry. |
| `unknown_method` | `method` | The route's role does not serve this method. | A bug in the caller: log it, do not retry. On `compaction.setup` (for example from a provider that predates this contract), the runner handles it as a refused Setup (W1.3a). |
| `unknown_preset` | `preset` | Setup names a preset the provider does not know. | The runner logs it and handles it as a refused Setup (W1.3a). |
| `unknown_session` | | A ride for a session the provider holds no Setup for, or one dropped by W3.5's epoch check: a foreign epoch, mismatched epoch presence, or a stamp without an epoch. | The runner treats it as `nothing`, then calls Setup before its next notice. |
| `compaction_not_permitted` | `reason` | The runner refuses a `compaction-runner/v1` route or call from a caller that is not the session's selected provider (W2.5). | The provider suspends work for that session until a new Setup answers `ready` (W2.5). |
| `transient` | `{cause, retry_after_ms?}` | The runner cannot answer this read yet, but will. It never means the session is gone or `compaction_not_permitted`. | Ask again after `retry_after_ms` if given, or at the session's next notice. |
| `numbers_unknown` | `{"tags": [<requested tags covered>]}` | A `session.entries` tag selection names numbers the runner cannot place (T9); the whole read is refused. Permanent for the session, never `transient` and never a silent leave-out. | The provider never asks for those tags again in that session. |
| `harness_move_list_gone` | | `harness_move.list_page` names a move list this runner does not hold: unknown, aborted, already imported, or the move's new chat already started. | Stop reading; ask the move's coordinator for the move's state. Never retry the same page. |
| `harness_move_served_by_destination` | | This runner is the move's source, and the destination runner holds the move list and installs the moved view itself. | Read the list from the destination runner's route for the new chat, not from this one. |

For `transient`, `cause` is an open string; the first defined value is
`index_filling`, for a part-number index still being filled. `retry_after_ms`
is an optional integer delay in milliseconds. No capability is needed because
older providers retry unknown read errors. Runners send `transient` only after
the provider's reader has been checked against the refusal samples.

**W1.3a A refused or unanswered Setup.** When `compaction.setup` is refused, with any code (`invalid_params`, `unknown_method` and `unknown_preset` included), or gets no answer within the runner's deadline, the runner gets no new views from that Setup:

- **A view already applied:** the runner keeps applying it (F1) and calls Setup again at its next S1 trigger.
- **No view applied:** the current run ends `error` with `provider_code: compaction_unavailable` before any model call, and the runner calls Setup again before the next send. After that Setup failure the runner makes no model call for the current turn.

`setup_required` is an answer of `compaction.notice`, not a refusal (W5.2). A view the runner refuses is an answer of `session.apply_view`, not a refusal (W5.5).

**W1.4 Unknown fields.** A receiver ignores fields it does not know. A sender sends a field whose meaning the receiver must understand only when the receiver declared the capability that defines it. The same holds for a value added to one of the open sets in W1.5: a sender uses it only when the receiver declared the capability that defines it.

For `signed_floor` in Setup and `Conditions`, the provider declares the additional
manifest capability `compaction-signed-floor/v1`
(`COMPACTION_SIGNED_FLOOR_PROVIDES`; `provides_signed_floor`). The runner sends
the member only to a provider declaring that capability. Older readers ignore
unknown members; this does not authorize sending the member without the
declaration. The floor remains authoritative in the runner even when the
provider does not declare it (W3.5).

For `statement_epoch` and `statement_seq` in Setup and `Conditions`, the provider declares the
additional manifest capability `compaction-statement-seq/v1`
(`COMPACTION_STATEMENT_SEQ_PROVIDES`; `provides_statement_seq`). The runner sends
both members only to declaring providers, and sends a stamp only together with
its epoch. A provider may declare this capability only on contract version
0.3.8 or later. No provider declared it under 0.3.6, which is why v1 can still
change to mean epoch plus stamp. Existing Setup and Conditions decoders ignore
unknown members; the declaration is still required (W3.5).

For `Conditions.notes_tokens`, the provider declares the additional manifest
capability `compaction-notes-tokens/v1` (`COMPACTION_NOTES_TOKENS_PROVIDES`;
`provides_notes_tokens`). Send the member only to declaring providers and
exclude those notes from `system_tokens` only for them. Non-declaring providers
keep notes inside `system_tokens`, so a separate count would double-count them
(W4.11).

For `forked_from` in Setup (M4), the provider declares `compaction-forks/v1`
(`COMPACTION_FORKS_PROVIDES`; `provides_forks`). Without it a runner refuses to
enroll a fork (M2).

For `host_compacted_through` in Setup and notices (M3), the provider declares
`compaction-host-compacted/v1` (`COMPACTION_HOST_COMPACTED_PROVIDES`;
`provides_host_compacted`). Without it the runner leaves the member out, and the
host's own compaction stays in force until a view happens to reach far enough.

For named-read caps and continuation, `Conditions.window_over_budget`, and the
`window_over_budget` ride cause, the provider declares `compaction-limits/v1`
(`COMPACTION_LIMITS_PROVIDES`; `provides_limits`). Deploy readers first, then
runners that project these capability members and advertise the cause in Setup's
`detects`. Setup's `limits` and the `after` page ceiling apply to all providers
(W5.1, W5.4); the first-notice delta rule also needs no declaration (N6).

For `ProviderRules.media`, the `media_over_limit` ride cause and the ride's
`media_over` member, the provider declares `compaction-media-limits/v1`
(`COMPACTION_MEDIA_LIMITS_PROVIDES`; `provides_media_limits`). The runner sends
all three only to declaring providers. Deploy providers that read them first,
then runners that state limits and list the cause in `detects` (PR7, RD7, RD8).

For the `render_failed` refusal in a `view_refused` notice, the provider
declares `compaction-render-failed/v1` (`COMPACTION_RENDER_FAILED_PROVIDES`;
`provides_render_failed`). Deploy providers that understand `render_failed`
before they declare the capability and runners start sending the code. The
runner captures the provider's catalog declaration at every Setup and keeps it until the next
Setup; a provider must not withdraw it while serving a session without
restarting. The runner sends this code only to declaring providers. The
fallback in W6.6a applies even to a non-declaring provider, which is simply not
told. The 0.4.1 wire decoder preserves an unknown W6.5 code and its fields as
`ViewRefusal::Unknown`, rather than failing to decode it; preserving a code
does not mean understanding it, so W1.4 still requires the declaration.
`NoticeRequest::with_view_refused` projects this gate; direct event construction
must apply the same gate.

For `Entry.speaks_for`, the provider declares the additional manifest capability
`compaction-entry-speaks-for/v1` alongside `compaction-provider/v2`
(`COMPACTION_ENTRY_SPEAKS_FOR_PROVIDES`; `provides_entry_speaks_for`). The runner
reads the provider's catalog entry when it calls Setup (W5.1), re-reads it on
every Setup, including after a provider restart, and uses that declaration for
everything it serves that provider until the next Setup. A provider must not
withdraw the capability while serving a session without restarting. This is a
provider declaration, not a runner-sent Setup flag such as `view_anchor`.
Deploy providers that read the member before runners send it. With the
declaration, a runner MUST include the stored speaker mark on every entry for a
stored send carrying it, in full and compact `session.entries` pages and notices;
without the declaration it MUST omit the member, not invent a notice origin.

For `Entry.host_parts`, the provider declares `compaction-host-parts/v1`
alongside `compaction-provider/v2` (`COMPACTION_HOST_PARTS_PROVIDES`;
`provides_host_parts`). As with `speaks_for`, the runner reads the provider's
catalog at every Setup and keeps that declaration until the next Setup; the
provider must not withdraw it while serving a session without restarting.
It is not a runner-sent Setup flag. With the declaration, the runner MUST send
known host-part facts in full and compact `session.entries` pages and notices;
without it, the runner MUST omit `host_parts`, including on previously marked
entries. `Entry::with_host_parts(facts, declared)` projects this gate, clearing
previous marks when false. Direct field construction must apply the same gate.
Deploy providers that apply the reading rules in W4.1 before runners emit the
member: ignoring an unknown member is not host-part support.

For `Entry.host_frames`, the provider declares `compaction-host-frame/v2`
alongside `compaction-provider/v2` (`COMPACTION_HOST_FRAMES_PROVIDES`;
`provides_host_frames`), read and kept exactly as for `host_parts`. With the
declaration, the runner MUST send the known host frames on that entry in full
and compact `session.entries` pages and notices; without it, the runner MUST
omit `host_frames`. `Entry::with_host_frames(facts, declared)` projects this
gate. Deploy providers that apply the reading rules under "Host frames" in
W4.1 before runners emit the member.

0.4.12's single `Entry.host_frame` under `compaction-host-frame/v1`
(`COMPACTION_HOST_FRAME_PROVIDES`; `provides_host_frame`;
`Entry::with_host_frame`) stays valid until a later release removes it. A
runner sends at most one of the two members on an entry: `host_frames` to a
provider declaring v2, otherwise the single `host_frame` to a provider
declaring v1 when the entry has exactly one verified frame, otherwise neither.
A provider declaring v2 reads `host_frame` as a one-item list.

For `Entry.numbers_unknown`, the provider declares
`compaction-numbers-unknown/v1` alongside `compaction-provider/v2`
(`COMPACTION_NUMBERS_UNKNOWN_PROVIDES`; `provides_numbers_unknown`). The runner
reads the provider's catalog at every Setup and retains the declaration until
the next Setup; the provider must not withdraw it while serving a session
without restarting. This is not a runner-sent Setup flag. Only to a declaring
provider may the runner serve numbered-kind parts without `tag`, and only on
an entry marked `numbers_unknown: true` (W4.1, T9–T10). Without the declaration,
the runner omits the marker and refuses reads that would return such an entry;
it never serves wrong numbers or silently leaves that entry out. Declaring
providers MUST apply W7's identity-continuity rule when a previously numbered
entry becomes marked, despite its changed entry digest.

For `Part.omitted`, the provider declares `compaction-omitted-parts/v1`
alongside `compaction-provider/v2` (`COMPACTION_OMITTED_PARTS_PROVIDES`;
`provides_omitted_parts`). The runner reads and retains the declaration as for
`numbers_unknown`. Send the fact in full and compact entries, including
notices, only to declaring providers. Without the declaration, the runner
marks nothing omitted and numbers the parts as before (W4.12 O6).

**W1.5 Unknown values.** The sets below may grow in later versions. A receiver decodes a value it does not know and keeps it, so one unknown value never fails the whole request, then acts on it on the safe side. It logs each unknown value it meets. A fallback never waives another check: PR2 and the running-tool rule still apply.

| Value | Received by | Treated as |
|---|---|---|
| Setup answer | runner | A Setup refusal, handled as W1.3a: a view already applied stays applied, and with no view the turn ends `compaction_unavailable` before any model call. |
| Notice answer | runner | `setup_required` (also used for no held session and notices dropped by W3.5's epoch check: foreign epoch, mismatched epoch presence, or stamp without epoch): the runner calls Setup before its next notice. |
| Ride answer | runner | `nothing`. |
| `session.apply_view` answer | provider | Outcome unconfirmed: the provider doesn't send that view again, and reads the runner's applied view (`session.applied_view`) before relying on either outcome. |
| View refusal code or rule break | provider | A refusal it cannot act on: it does not send that view again (V6). |
| Ride cause | provider | A cause after which the request rewrites the model provider's cache anyway. |
| Notice event | provider | A change whose reach it doesn't know: it reads the whole active path again before relying on its state. |
| `rules.signed_parts` | provider | `bound`. |
| `rules.history_edit_cost` | provider | `full_resend`. |
| Part kind | provider | An opaque part (W4.5): it may be dropped, never replaced, and its remaining payload is carried unchanged. `tokens` remains reserved Part envelope metadata (W4.11). |
| Entry role | provider | Every part of that entry is handled as an opaque part. |
| `seal` | provider and runner | A sealed part: it may be dropped, never replaced (PR5). |
| View `new_signed` | runner | Absent: no automatic stripping of signed parts (W6.1). |
| Tool `status` | provider and runner | `running`: never dropped, replaced or cut. |
| Output format | provider and runner | `output` is never replaced; the whole part may still be dropped. |
| `delivered.forms` item | provider and runner | Skip the unknown value; if no known form remains, use `tool_result`. |
| Attachment item or file transport | provider and runner | Never interpreted or rewritten. An `attachments` edit keeps it by naming its id, or removes it by leaving the id out, as for a drop. |
| Edit `op`, insert `at` or inserted message `role` | runner | The view is refused `unsupported_edit` (W6.5). |
| `compaction_not_permitted` `detail.reason` | provider | The same as every defined reason: the provider suspends work for that session until a new Setup (W2.5). |
| `session.entries` `select` | runner | Refused `invalid_params` naming `select`. |

**W1.6 Empty arrays.** An array marked "may be left out when empty" may be omitted and reads as empty. Today these fields are tool `attachments` and `delivered`, entry `host_parts`, notice `events` and `entries`, and inserted message `images`. Checksums are computed over the form that leaves these empty arrays out, even when the received object explicitly includes them, so a known object is normalized before its JSON Canonicalization Scheme (JCS) serialization (this crate's typed serializers do it). Hashing raw JSON as received does not normalize it. Empty arrays inside opaque payloads (tool `input`, replace `value`) are never removed.

## W2. Routes and identity

**W2.1 Routes the runner opens to the provider,** one per session and per role, each bound to the session's identity (`harness`, `session`) under the session's scope. The one exception is step-transform discovery and declaration, in its row below:

| Role (`role_versions`) | Ops on it |
|---|---|
| `compaction-provider` `v2` | `compaction.setup`, `compaction.notice`, `compaction.ride` |
| `tool-provider` `v1` | `tool.catalog`, `tool.call` (published) |
| `step-transform-provider` `v2` | `role.describe` and `transform.declare` are answered on any route of this role, including module-level routes and scoped routes opened before a session exists, so a plan composer can declare before hook routes exist. `transform.hook` requires a route bound to a session; otherwise that call is refused `route_unbound` (W2.4). |

**W2.2 Routes the provider opens to the runner,** one per session and per role, bound the same way. Only the session's own compaction provider may open a `compaction-runner/v1` route (W2.5):

| Role | Ops on it |
|---|---|
| `compaction-runner` `v1` | `session.entries`, `session.apply_view`, `session.applied_view`, `harness_move.list_page` |
| `llm-runner` `v1` | `session.send`, `run.result` (published) |

**W2.3 Identity.** A session is keyed by three values, none from a request body: `runner`, the runner's module id (for example `example-runner`), which is the daemon-attested caller on routes the runner opens (W2.1) and the receiving module on routes the provider opens (W2.2); `harness`, the host the session lives in (for example `opencode`, `pi`); and `session`, the host’s own session id. `harness` and `session` stay the same when a session moves from a standalone host to a runner. The project is the daemon’s scope stamp on the route: `workdir` and, when present, `project_id`.

**W2.4 Route refusals** are normally given when a route is opened (bind), not per op. Two exceptions:

- `compaction_not_permitted` may also be given on a single call. After the caller loses its authority, W2.5 requires the runner either to close its routes or to refuse every later call on them with this code.
- `step-transform-provider/v2` answers `role.describe` and `transform.declare` on any route of that role, including module-level routes and scoped routes opened before a session exists, and refuses a `transform.hook` on an unbound route with `route_unbound`.

Compaction routes require a bound session at bind.

| Code | Meaning |
|---|---|
| `unattested_runner` | The daemon attests no module for the caller. |
| `unknown_route_role` | The route declares none of the roles its receiver serves, or more than one. |
| `route_unbound` | The route carries no bind identity. Refused at bind except for `step-transform-provider/v2`, where it refuses a `transform.hook` call, not `role.describe` or `transform.declare`. |
| `compaction_not_permitted` | The runner cannot authorize the caller for the bound session under W2.5. `detail.reason` says why; its defined values are in W2.5. |

**W2.5 Who may call the runner.** A runner admits a `compaction-runner/v1` route only when the module the daemon attests for the caller is the session's selected provider: `compaction_item.provider` of the plan currently applied to the session. That is the effective plan under llm-runner's next-run rule (its §10.2), not an accepted refresh that is still pending. This covers every op on that role, reads included: `session.entries` returns the transcript and `session.apply_view` changes what the model sees. Otherwise the runner refuses `compaction_not_permitted` at bind. `detail.reason` is an open string; the values defined today are:

| `reason` | When |
|---|---|
| `provider_mismatch` | The applied plan's compaction item names a different provider. |
| `no_compaction_item` | The applied plan has no compaction item; this arises only for a session that never had one. |
| `session_not_held` | The route carries a bind identity, but the runner holds no session under this contract for it. A route with no bind identity is `route_unbound` (W2.4). |

A runner may also check each call and refuse it with the same code. When a change takes effect that leaves a caller without this authority, the runner closes that caller's existing `compaction-runner/v1` routes for the session, or refuses every later call on them with this code. Such changes are an applied plan that names a different provider and the runner ceasing to hold the session.

For `session.refresh`, changes to the session's compaction item follow these rules:

- Adding an item to a session that has none MUST be accepted. It applies at the next run, and the runner sends Setup to its provider (S1).
- Removing the item from a session that has one MUST be refused with `invalid_params {field: "plan.compaction_item"}`. Without the item nothing would shrink the session again, and the old provider's notices and records would lose their owner.
- Any other change to an existing item (another provider, another `preset` or `params`) MAY be refused with that same field, or applied at the next run. A runner that applies it sends a new Setup to the current provider (S1). Unless W6.6 requires dropping the view because its cut's message left the active path, the session's last applied view stays in force, unchanged, until the current provider applies a view of its own. A runner otherwise never drops an applied view on its own: doing so would put the whole history in front of the model at once.

A refusal of a compaction-item change names `plan.compaction_item`, never `plan`.

On this code, whatever the reason, and when the runner closes such a route, the provider suspends its work for that (`runner`, `harness`, `session`). It logs the reason, keeps its state (S3) and opens no further routes for that session. It resumes only after a later `compaction.setup` from that same attested runner for the same session answers `ready`. Setup does not bypass this rule, and the provider still reads the transcript only after Setup (S2).

On routes the runner opens, the provider keys session state by (`runner`, `harness`, `session`) with `runner` the attested caller (W2.3). Another caller therefore cannot reach an existing runner's state by reusing its bind values, and the provider needs no matching plan check for that isolation.

## W3. Shared values

**W3.1 `ModelRef`**

| Field | Type | Meaning |
|---|---|---|
| `provider` | string | The model provider, for example `anthropic`, `openai`, `google`. |
| `model` | string | The model id as the provider names it. |
| `variant` | string, optional | The reasoning variant or effort, when the runner sets one. |
| `service_tier` | string, optional | The service tier (for example OpenAI's `priority`) when it is not the provider's default. |

An absent `service_tier` and the provider's own default, named (`standard` today), are the same value. A runner compares two `ModelRef`s by that rule, so another spelling of the default is no `tier_change`.

**W3.2 `AppliedView`:** names a view. `version` (integer) and `checksum` (string, W7). A version alone is not enough: a provider restored from an older backup could send different content under a version the runner already applied.

**W3.3 `ProviderRules`**

| Field | Values | Meaning |
|---|---|---|
| `signed_parts` | `none`, `bound` | `bound`: PR2 holds for parts with `seal: signed` or `seal: encrypted` (W4.3). The model provider binds earlier reasoning to everything before it: Anthropic's models with preserved thinking, and OpenAI's GPT-6.2 and later. The value comes from the model catalog (PR1). `none`: PR2's binding doesn't apply; PR5 still does. |
| `history_edit_cost` | `suffix`, `full_resend` | `suffix`: an edit costs a re-read from the first changed byte. `full_resend`: any edit to history already sent forces the whole prompt to be resent (chained OpenAI requests). |
| `media` | `MediaLimits`, optional | The serving model's media limits (PR7). Only to providers declaring `compaction-media-limits/v1`. |

The view library (`cortexkit-compaction-view`) gives the default values for known model families, from the route's provider and model, for a model whose catalog entry has no `capability.preserved_reasoning` value; a runner overrides them only with what it knows better (an account it knows is not bound, a chained route).

`MediaLimits` holds only the limits a provider can act on by removing older
media. Limits on a single item (its type, its bytes, its own longest side)
stay with the runner (RD7). Every member is optional and stated or absent on
its own; absent means unknown, never unlimited. Integers follow W1.2.

| Field | Type | Meaning |
|---|---|---|
| `count` | `{max: integer, kinds?: [kind]}` | The most media items one request may hold, its whole history included. `kinds` lists which kinds count toward `max`, each `image` or `document`, sorted, no repeats. Absent `kinds` means the model provider doesn't say: count images and documents both. |
| `long_edge_above` | array of `{above: integer, px: integer}` | A stricter side for a request holding many items: once a request holds more than `above` image and document parts, no image in it may have a side longer than `px`. Ascending by `above`, no repeats. |
| `request_bytes` | integer | The most bytes the whole encoded request body may take, base64 media included. |

**W3.4 Windows.** `context_window` is the tokens the model takes for prompt and reply together: the runner's configured limit, or the model's maximum from the model catalog. `output_reserve` is the tokens the runner keeps free for the reply. The usable window is `context_window − output_reserve` and remains the hard model-request limit.

- Before sending, the runner rides with `over_limit` only when an exact count exceeds the usable window: its own exact tokenizer for that model, or the model provider's count for the same prefix.
- After the model provider refuses a request for length, the runner rides with `over_limit` carrying the provider's count, applies the answer and resends the step once. A second length refusal ends the run `error` with `provider_code: context_overflow` and the provider's numbers.
- An estimate may trigger the soft window-budget ride (W3.5), never a refusal, an `over_limit` ride, or a pre-send `context_ceiling`.

The runner reports `context_ceiling` only for a stop it decided itself before
sending. Under this contract, that means an exact count still above the usable
window after its `over_limit` ride. A runner that cannot count exactly never
reports `context_ceiling`.

A runner whose host runs the model loop rides with `over_limit` carrying the provider's count at once after a length refusal. It meets the resend rule when the host's next request for the step, its own retry or the next run, carries the applied view. If the host makes no further request, the run ends `error` with `provider_code: context_overflow` and the provider's numbers. Either way, the ride after the refusal carries the provider's count, so the provider's next view fits.

**W3.5 `Conditions`:** what the session runs under now. Notices and rides both carry it, so a change reaches the provider with the next one.

| Field | Type | Meaning |
|---|---|---|
| `model` | `ModelRef` | The session's model. A one-step fallback does not change it (RD6). |
| `accepts_images` | boolean, optional | Whether the session's model reads images. The runner sends it only when known; absent means unknown. A provider inserts images only when it is `true`. |
| `context_window` | integer | W3.4. |
| `output_reserve` | integer | W3.4. |
| `rules` | `ProviderRules` | For the current model and account. |
| `signed_floor` | `{through: string}`, optional | Runner-authoritative signed reasoning boundary, by stable entry id, with the semantics below. Only for providers declaring `compaction-signed-floor/v1`. |
| `statement_epoch` | string, optional | The epoch of the Setup under which this notice or ride was built: 1 to 64 visible ASCII characters (`0x21`–`0x7E`), opaque. Check it before the stamp, as below. Only for providers declaring `compaction-statement-seq/v1`. |
| `statement_seq` | integer, optional | Runner-state stamp, non-decreasing within the Setup epoch, bounded to `0..2^53-1` on the wire (W1.2), with the statement-order semantics below. Send only together with `statement_epoch`, only to providers declaring `compaction-statement-seq/v1`; also sent in Setup. |
| `last_prompt_tokens` | integer, optional | The prompt size the model provider reported for the session's newest model request: uncached input plus cache reads plus cache writes. Absent before the first request, or when the provider reported none. Requests of child sessions do not count. |
| `last_prompt_view` | integer, optional | The applied view version the request measured by `last_prompt_tokens` was rendered with when the runner built it. At least 1 names an applied view (view versions start at 1, W6.1); `0` means no view was applied. The runner sends it whenever it can tie the reading to the request it measured; absent means it cannot, for example after a runner restart. Providers may use a reading without it for compaction without checking a view version. The runner sends it only with `last_prompt_tokens`; the provider ignores it when `last_prompt_tokens` is absent. |
| `system_tokens` | `{count, exact}`, optional | Count of the runner's own system text for the next request under these conditions, excluding system entries; in notices only, never rides (W4.11). |
| `tools_tokens` | `{count, exact}`, optional | Count of the tool definitions for the next request under these conditions; in notices only, never rides (W4.11). |
| `notes_tokens` | `{count, exact}`, optional | Count of pending runner-rendered plan and tool notes on the next request, not the last request; only for providers declaring `compaction-notes-tokens/v1`. In notices only, never rides (W4.11). |
| `window_over_budget` | boolean, optional | `true` when the session's window exceeds either entry or byte bound in Setup's `limits.window`; absent otherwise. Only for providers declaring `compaction-limits/v1`. |

**Runner-owned window budget.** For a provider declaring `compaction-limits/v1`,
the runner reports `window_over_budget: true` while either configured bound is
exceeded. It rides for a view once when the budget is first crossed, and again
only after the window has grown by another quarter, never at every step. The
ride names the `window_over_budget` cause (W5.3); a runner that detects it lists
it in Setup's `detects` (RD5). This budget is soft: the runner never refuses or
ends a step for it, even when the provider returns no view. Non-declaring
providers receive neither the flag nor the cause.

Informative for providers: when `last_prompt_view` is present, a reading counts toward a compaction decision only when `last_prompt_view` equals the newest view the runner accepted and has not since refused; a lower version, or `0` once any view is accepted, is stale. This holds even while the runner's `applied_view` still names an older view: `applied_view` names the view in force, and an accepted view takes force only at the next step boundary, so a reading can arrive between acceptance and the first request rendered with the new view. A reading that is stale only against an accepted view that hasn't yet taken force is normal runner behaviour, not a fault. The provider should wait for a reading under the current view rather than base a compaction decision on a stale reading. When `last_prompt_view` is absent, a provider may treat a reading that repeats exactly the reading its newest accepted view was built from as already acted on, because a runner re-sends its last measurement until a new request is measured. W6.5's `stale_version` means a runner refuses any view whose version is not greater than the latest it accepted, so a version a runner reports names exactly one view in that session. Over-limit rides still act on their own exact count or length refusal (W3.4).

**Signed floor.** The runner contract's tool-set-change rule records a durable,
monotonic floor at the session's newest entry when a tool change invalidates
earlier signed reasoning. `through` is that entry's stable id, not an ordinal.
A provider declaring `compaction-signed-floor/v1` treats signed parts in entries
at or before `through` as already gone: it does not count them, hold for them,
or plan them. Setup and subsequent conditions report the same runner state.

The runner names the floor in Setup and in the conditions of every notice and
ride while the session has one, never only when it changes, so a Setup or
condition that names no floor means no floor affects that call. The runner
keeps its floor but MUST report it absent while its `through` entry is not on
the session's current line (after a revert or another history rewrite), because
a provider cannot place an id it cannot find. It MAY also report it absent while
the floor cannot change the call: when the entry lies before every entry the
call covers (so no signed part it covers is in any request), or when the
serving model's rules bind no signed parts. It names the floor again once the
condition that hid it stops holding. A provider follows the reported state
in both directions, in statement order (`statement_seq` when the runner sends it):
it drops its copy when the runner names no floor, and takes
the runner's floor when one is named again, even if it is not newer than the
one it dropped.

**Statement order.** A background notice can arrive after a ride built from
newer session state, so arrival order alone can roll the provider's floor or
other runner state back. A statement built before a restore, process restart or
crash recovery that discarded the tail of the session log can also arrive after
Setup on another route, with a stamp higher than the restored session's stamps.
Runners need not drain those routes: the epoch fences the replaced history.

The runner mints a fresh `statement_epoch` at every Setup, never repeated within
the session's life. It is an opaque string of 1 to 64 visible ASCII characters
(`0x21`–`0x7E`); 128 random bits in hex are suggested. The epoch lives in the
runner's memory and needs no durable write. S1/F3 already require Setup after
the runner's own restart, so that Setup always mints a new epoch. Every notice
and ride carries the epoch of the Setup it was built under, beside its
`statement_seq`; both are sent only to declaring providers.

**Check the epoch before the stamp or notice number.** Only matching epoch
presence and value pass. A statement with an epoch different from the held one
belongs to a history the runner has replaced. After a Setup with an epoch, a
statement without one is foreign; after a Setup without one, a statement with
one is foreign too. A stamp without an epoch is a runner bug and is dropped
whole in exactly the same way, even if the provider holds no epoch. The paired
builders set epoch and stamp together, and encoding refuses a stamp without an
epoch; decoders retain that case so a provider can drop it as specified here.

A dropped statement gives the provider nothing: no runner state, no size
reading, no entries and no events. A dropped foreign-epoch notice advances
nothing, including N5's notice number, so restored-session notices cannot be
refused as old because of it. The provider answers a dropped notice
`setup_required` and refuses a dropped ride `unknown_session`, for every drop
case above. These existing re-Setup triggers (S1, F2, W5.2) let a live runner
repair a wrong or missing epoch instead of dropping statements forever; an
answer to a dead process changes nothing there. Real history is read through
`session.entries` (N4), not recovered from a dropped statement.

A Setup sets both the held epoch and the held stamp to its own values, even
when the stamp is lower after a restore. A Setup with neither clears any held
epoch and stamp: a runner that never stamps continues to send unstamped
statements, taken in arrival order as before 0.3.6. After restoring a session,
the runner sends Setup before any notice or ride built under the new epoch.

Within one epoch, `statement_seq` is a `u64` non-decreasing in build order. A
statement built from newer session state never carries a lower stamp than one
built from older state. Equal stamps are allowed, describe the same runner
state, and keep arrival order under the existing rules. A runner may use a
counter or the position of the newest record in its session log when the
statement was built; Setup permits either to reset, even to a lower value.

For a matching epoch, a provider takes nothing of the runner state in a
`Conditions` whose stamp is below the highest it holds: `signed_floor`,
`notes_tokens`, `system_tokens`, `tools_tokens`, `last_prompt_tokens`,
`last_prompt_view`, and any other current or later runner-state member. The
earlier statement's size reading is the same as or older than the held one;
it gives nothing. Entries and events are still processed. An equal or higher
stamp is processed normally, including the size-reading staleness rule above.

A view that keeps a signed part at or before the floor MUST NOT be refused for
keeping that part, even if the view would otherwise invalidate its signature.
The runner strips it at render using the signed-part strip defined for
`new_signed: "strip"` (W6.1); the floor itself authorizes that strip, independently
of the view's `built_through` or `new_signed`. This applies even to providers
that predate the floor, so an old view cannot wedge a session. The floor is not
a view field and does not enter or change any view checksum (W7).

**W3.6 `Cursor`:** where an entry sits. `ordinal` (W4.1), `mid` (the message id) and `digest` (the entry checksum, W7). A provider holding an entry with the same three values is caught up to it.

**W3.7 `StepUsage`:** the token counts the model provider reported for one model request, attached to the assistant entry it produced. Every count is optional: absent means the provider did not report it, never zero. A runner whose host stores 0 for "not reported" leaves the count out unless it knows the 0 was reported; a `prompt_tokens` of 0 is always left out.

| Field | Type | Meaning |
|---|---|---|
| `prompt_tokens` | integer, optional | The whole prompt: uncached input plus cache reads plus cache writes. |
| `cache_read_tokens` | integer, optional | Prompt tokens read from the cache. |
| `cache_write_tokens` | integer, optional | Prompt tokens written to the cache. |
| `output_tokens` | integer, optional | Reply tokens, reasoning included. |
| `reasoning_tokens` | integer, optional | Reasoning tokens within `output_tokens`. The reasoning budget depends on it: encrypted reasoning has no other measure. |

## W4. The neutral part model

**W4.1 Entry:** one record of the host's transcript, as stored. Views never change entries; they change what the runner renders from them.

An entry is every record on the active path that the model sees or that holds part of what it sees, in host order (W4.2 per host). Marker records are never entries. A record whose content belongs to another entry (a Pi `toolResult`, a Claude Code user message holding only tool results, a host’s tool-role message holding a batch's results) is an entry with no parts; its results sit in the call's tool part (P3). A step that died before any content (no parts, not finished, no error) is an entry with no parts. An entry with no parts renders nothing.

| Field | Type | Meaning |
|---|---|---|
| `ordinal` | integer | The entry's position on the active path, counting from 1 at the session's first entry. Every entry counts, including the ones a cut leaves out. After a revert or a branch switch, a new entry takes the ordinal of the removed one. For a session that ran under the standalone plugin, the move converted every ordinal the provider stored to this counting (MV4). |
| `mid` | string | The host's message id. Stable for the life of the message and never reused within the session, even after a revert or branch switch. A part's id is unique within its message, so `(mid, part id)` is never reused either; providers key durable part state on both ids (P6). Nothing may derive it from the ordinal or the reverse (a host’s ids might be `m0`, `m1`, … while its ordinals start at 1). |
| `role` | `user`, `assistant`, `system` | `system` is a turn-scoped system entry (llm-runner's `turn_system` delivery); it holds text parts only. |
| `notice` | `NoticeOrigin`, optional | Origin of a user-role notice delivered by a module or the runner (a reminder, a wake, an automatic message). Independent of `speaks_for`; its absence does not prove the person wrote the entry. `sender`: the module id. `template`: the plan template it was rendered from, when it was. `keep`: boolean, defaults to false and is omitted when false. True means the session owner marked this notice as carrying the person's own words; a compaction provider never drops it automatically. An agent's own explicit drop still may. |
| `speaks_for` | `{agent_id: string, name?: string}`, optional | The text is the named agent's words carried verbatim, never the person's words. Providers label it as that agent in summaries and context maps. `agent_id` is identity; `name` is only the agent's registry name as known when sent, never identity. The runner copies the id and name, when sent, from the stored llm-runner mark, subject to W1.4. Independent of `notice`: alone it is not a notice and is never swept automatically (for example a head's brief to its worker); with `notice` it may be swept like any other notice, subject to `notice.keep`. |
| `host_parts` | `[{part: string, host_code?: string}]`, optional | Host-written parts of a `user` or `assistant` entry, in stored part order. `part` names a stable id in this entry's `parts`, never an index. Listing the id is the mark; no `host` member is needed. May be left out when empty; serializers omit it when empty. Subject to W1.4's provider declaration and the validation and reading rules below. |
| `host_frames` | array of `{part: string, code: string, head_bytes: integer, tail_bytes: integer}`, optional | The person's words that the host stored inside fixed host text, each in one `text` part of a `system` or `user` entry, one item per part. `part` names that part's stable id. Subject to W1.4's provider declaration and the rules under "Host frames" below. |
| `host_frame` | one `host_frames` item, optional | 0.4.12's single form, read as a one-item `host_frames`. Never sent with `host_frames`. |
| `numbers_unknown` | boolean, optional | True means this entry's numbered-kind parts carry no `tag` because the runner cannot establish their numbers, never that they take none. Absent means false; serialize only when true. Sent only under W1.4's `compaction-numbers-unknown/v1` declaration, on every entry in the T9–T10 range holding at least one numbered-kind part, in `session.entries` answers and notices alike. Outside every W7 checksum and every part `body_digest`. |
| `written_at` | integer | When the host first stored the message. It does not change when the entry is updated. For a message the runner did not store itself (history from before the runner, a moved session), the host's own write time. |
| `completed_at` | integer, optional | When the host marked the message finished, from the host's own stamp, in epoch milliseconds under the same integer rules as `written_at` (W1.2). Absent while the entry is unfinished, when the host never marks that kind of message finished (for example a user message), or when imported history has no such stamp. Readers that need a time then use `written_at`. |
| `digest` | string | Checksum of the full-detail projection of `role`, `notice` and `parts` defined in W7, minus the metadata W7 lists. |
| `parts` | array of `Part` | In host order. May be empty. |
| `usage` | `StepUsage`, optional | Assistant entries: what the request that produced it reported. |
| `reasoning_tokens` | `{count, measured}`, optional | Assistant entries: the step's reasoning count (W4.11), separate from reported `usage`. |
| `generated_under` | `AppliedView`, optional | Assistant entries: the view applied to the request that produced it; absent when none was. PR2 checks against it. |

Allowed kinds by role: `user` (and notices): `text`, `file`. `assistant`: `text`, `reasoning`, `tool`, `file`, `opaque`. `system`: `text`.

When an entry is finished and its host records a completion stamp, the runner returns that stamp as `completed_at`. Host mappings:

- OpenCode: the message's `time.completed`.
- Pi: the journal entry's timestamp.
- A runner that keeps its own log: the assistant step's end time, and for a tool-result entry, the latest answer time among that step's calls.

The field is absent while the entry is unfinished, including while a tool part in it is `running`. A later read may add it (W4.9).

**Host-written parts (added in 0.4.1).** `host_parts` mirrors llm-runner's read
entry facts. Decoding refuses a nonempty list on any role other than `user` or
`assistant` (including unknown roles), an id absent from the entry's `parts`,
duplicate ids, or ids out of stored part order. Absent means no facts; an empty
list decodes as empty and is omitted on serialization. `null` is invalid.
`read::HostPart` is the item type; `Entry::check_host_parts` checks in-memory
entries as decoding does.

An optional `host_code` is 1–64 bytes of lowercase ASCII letters, digits and
`_`; decoding rejects every other shape. `HostPart::check` checks code shape in
memory, and `HostPart::with_host_code` attaches a code. The vocabulary is open:
providers fall back to the part's text when the code is absent or unknown, and
adding a code needs no contract release. A known code may supply a provider's
own description instead of raw marker text; it never grants authority to that
text. A code is only a presentation hint for an already identified host part.

Only the runner may set these facts, and only from exact knowledge: the host's
documented marker text matched as a whole block, a versioned prefix documented
by the host or its plugin as reserved for bookkeeping matched at the start of
the documented field of the documented part kind, or the host's own record of
who wrote the row. Never infer a host mark from a substring or a guess about
text or other content. A runner sets a code only from the same exact knowledge
that identified the host part. For example, Claude Code's whole block
`[Request interrupted by user]\n` has code `interrupted`, and
`[Request interrupted by user for tool use]\n` has code
`interrupted_for_tool_use` (each `\n` is one line feed). A host-authored retry row
may have every part marked from the host's own authorship record without a
code. Shared projections detect no markers and infer no authorship.

A provider MUST read a marked part as host text, never the person's prompt or
the model's words. In a mixed entry, summaries and quotes attributed to the
person or model MUST omit host parts. A nonempty entry whose parts are all host
parts is not a user turn and not a summary boundary; its host text must not
become something the person said or the model answered. The entry still keeps
its ordinal and part ids. These facts do not change stored or model-bound
bytes, identities, tag numbering, part digests or any W7 checksum. They are not
`notice` origins or sender claims and do not by themselves permit automatic
notice sweeping.

**Host frames (added in 0.4.12; lists in 0.4.13).** Some hosts store a message
the person sends during a running turn wrapped in fixed host text, before and
after the words, as one text part. Claude Code 2.1.331 stores it as a `system`
entry. Claude Code 2.1.332 stores it as text parts of the `user` entry that
carries the turn's tool results, one part per message the person sent.
`host_frames` mirrors llm-runner's read fact of the same name (llm-runner
§9.7.1.1) and uses its pinned frames: `code` names one of llm-runner's
`attribution::host_frames`, whose head and tail bytes are the authority. A
code may pin more than one tail; `tail_bytes` says which one the part ends
with.

- The runner sets it only on an entry whose llm-runner read carries the same
  verified items, from its own intake record, never by matching text. `part`
  is the stored part's stable id.
- Decoding refuses it on an `assistant` entry, an empty list, a part id absent
  from the entry's `parts` or naming a part that is not `text`, two items
  naming the same part or items out of stored part order, and a `code` that is
  not 1–64 bytes of lowercase ASCII letters, digits and `_`. `null` is
  invalid. An entry carries at most one of `host_frames` and `host_frame`.
  `read::HostFrame` is the item type, and `Entry::check_host_frames` checks
  in-memory entries as decoding does.
- A provider verifies each item on its own before using it: a known `code`,
  `head_bytes` equal to the head's length, `tail_bytes` equal to one of that
  code's tails, and the part's text starting with exactly the head and ending
  with exactly that tail, without overlap. `HostFrame::words(&entry)` checks
  one item and returns its words. On any mismatch, or an unknown code, the
  provider reads that part as it would without the fact; the other items
  stand.
- Each item's verified words are one message in the person's own words.
  Summaries, quotes and search attribute them to the person; heads and tails
  are host text and are never quoted as anyone's words. The words belong to
  the turn that was running: the entry is not a new user turn and not a
  summary boundary. In an entry that also carries tool results, those parts
  keep their own meaning. A provider never drops an entry with a verified
  item automatically, as for a notice marked `keep`; an agent's own explicit
  drop still may.
- The facts change no stored or model-bound bytes, identities, tag numbering,
  part digests or W7 checksum.

**W4.2 Which records are entries, per host.** One rule (W4.1); the table says which storage records it means on each host. It differs from the standalone plugin's counting on several hosts, and the move converts stored ordinals (MV4).

| Host | Entries, in host order | Marker records (never entries) | Not entries |
|---|---|---|---|
| OpenCode 1 | every `message` row of the session, by `(time_created, id)`. A dead step (no parts, not completed, no error) is an entry with no parts. Of a compaction pair whose summary never completed, the opener is an entry with one text part (OpenCode renders its `compaction` part as user text `What did we do so far?`) and the summary is an ordinary assistant entry. An assistant row with an `error` is an entry with no parts, unless the error is an abort and it holds a part other than step-start or reasoning. Parts OpenCode never renders are not parts: user text with `ignored: true` or empty text, and `text/plain` or `application/x-directory` file parts. A `subtask` part is a text part `The following tool was executed by the user`. | a completed compaction pair: the user message holding the `compaction` part and its summary assistant message with `summary: true`, a `finish` (any value) and no `error`, the only pair OpenCode treats as a boundary (`filterCompacted` in OpenCode 1.18.35's `message-v2.ts`) | none |
| OpenCode 2 | `session_message` rows, by `seq`, that OpenCode's model-message conversion (`to-llm-message.ts`, 2.0.26 and 2.2.3) renders or may render: `user`, `synthetic`, `assistant`, `skill`, `system`; `location-switched` and a foreground `shell` (each one text part); `model-switched` (an entry with no parts, since whether it renders depends on the request's model). A `user` row with no text and no files, and a dead step, are entries with no parts. | `compaction` rows | `idle`, `agent-switched`, and a `shell` with `metadata.background: true`: the conversion never renders them |
| Pi and Oh My Pi | active-branch journal entries of type `message` (every role, each `toolResult` its own entry), `custom_message`, `branch_summary` | `compaction` | `model_change`, `context_edit` and other control entries |
| A host with a native message log | every message in its log, in log order | its marker records | none |
| Claude Code (new sessions only, MV5) | the messages of the request's `messages` array, as Claude Code merges them from its journal | none | summary requests |

**W4.3 Part:** fields every part has, plus the fields of its kind.

| Field | Type | Meaning |
|---|---|---|
| `id` | string | Stable for the life of its message, unique within it. Views address parts by it. |
| `kind` | `text`, `reasoning`, `tool`, `file`, `opaque` | W4.4 to W4.6. |
| `tag` | integer, optional | The part's number (A3), when it is numbered (W4.7). |
| `seal` | `none`, `signed`, `encrypted` | Below. Absent means `none`. |
| `tokens` | `{count}` or `{input, output}`, optional | Reserved Part envelope member for every kind; W4.11 defines which known kinds carry counts. W1.5 preserves the remaining payload of an unknown kind. |
| `omitted` | boolean, optional | The host leaves this part out of every model request it builds, so the model never sees it. Readers still show it as stored. Absent means false; serialize only when true. Sent only under W1.4's `compaction-omitted-parts/v1` declaration. Present in the full and the compact form. Outside the part `digest`, like `tag` and `tokens`; the entry checksum moves with the tags it changes. |
| `digest` | string | Checksum of the part in full form without `id`, `tag`, `digest` and `tokens` (W7): its kind, content fields and `seal`. |

- `text`: `text` (string), the text without any tag prefix, cleaned per W4.6 for assistant replies; `tokens` (`{count}`, optional, W4.11). A text block the host stores empty is not a part: it carries nothing and takes no number, and the runner keeps it with its row (OpenCode 1 keeps one as a separator between signed thinking blocks and sends it as `" "`). Text that becomes empty only through W4.6 cleaning stays a part.
- `reasoning`: `text` (string, optional), the visible reasoning text or summary when the model provider returned any; `text_bytes` (integer, optional), its size.
- `seal` says what the model provider checks when the part is sent back:
  - `signed`: a provider signature binds it to what came before it. Anthropic thinking and redacted thinking; Gemini thought signatures on text, tool calls and files (open point 5).
  - `encrypted`: opaque provider content. OpenAI Responses reasoning with `encrypted_content`. Under `signed_parts: bound` it is bound to the history before it, with no allowance for leaving one out (PR2). Under `none` it is not bound.
  - `none`: nothing to check.
- A sealed part can be dropped, never replaced (PR5).

**W4.4 `tool`:** a tool call and its result as one item, at the call's position.

| Field | Type | Meaning |
|---|---|---|
| `call_id` | string | The call id. Never changes. |
| `name` | string | The tool name. Never changes. |
| `input` | any JSON | The call's arguments, as the model wrote them. |
| `provider_executed` | boolean | The model provider ran the tool itself (hosted web search, code execution, image generation); its result is part of the assistant message. Absent means `false`. |
| `status` | `running`, `completed`, `error`, `denied` | `running` also covers a call waiting for approval. `denied`: the call was not executed. |
| `output` | string, optional | The result's text: the output when completed, the error text on `error`, the reason on `denied`. Absent while running, and in compact form. Replacing result text and attachments follows W6.2, preserving stored attachment positions. |
| `output_format` | `text`, `json` | `json`: `output` is the JCS text (W7) of a JSON result. Absent means `text`. |
| `output_bytes` | integer, optional | The size of `output` in bytes, in both forms. Absent while running. |
| `attachments` | array of `Attachment` | Files and opaque items the result carries besides its text; may be left out when empty. |
| `approval` | object, optional | A provider-executed call's approval answer: `approved` (boolean) and `reason` (string, optional). |
| `delivered` | array of `Delivered` | Rides delivered with a tool result, in delivery order; may be left out when empty. Each: `sender` (module id), `template` (string, optional), `text` (string; absent in compact form), `text_bytes` (integer), `send_id` (string, optional), `forms` (array of `tool_result`, `turn_system` and `turn_system_cleared`, optional), `tokens` (`{count}`, optional; W4.11). |
| `tokens` | `{input, output}`, optional | Present only once the result exists; running tools omit it. Separate counts let the provider estimate the saving from replacing the tool's output, keeping the call/result structure (W4.11). |

An `Attachment` is `id` (stable within its tool part) plus the fields of a `file` or an `opaque` item (W4.5), told apart by `kind`.

**W4.5 `file` and `opaque`**

- `file`: any media, images included.

  | Field | Type | Meaning |
  |---|---|---|
  | `mime` | string | The media type, for example `image/png`, `video/mp4`, `application/pdf`. |
  | `name` | string, optional | The file name. |
  | `transport` | `inline`, `url`, `reference`, `text` | How the host sends it: bytes, a URL, a provider file id, or text. |
  | `size` | integer, optional | The file's own size in bytes, not its base64 length. Set on every part whose bytes the runner holds or sends; absent only when the runner never sees the bytes (a provider file id, or a URL the host fetches). |
  | `width`, `height` | integer, optional | Pixels, for images and video. Set for every image whose header the runner can read; absent when the host doesn't give them. |
  | `duration_ms` | integer, optional | For audio and video, when known. |
  | `reasoning` | boolean | The model produced it as part of its reasoning (AI SDK `reasoning-file`). Absent means `false`. |

  A file part may also carry `tokens` (`{count}`, optional), counted by the reading model's image rule. Other media (audio, video, PDF) omit it unless the runner has a counting rule (W4.11).

  A transcript `file` part carries metadata only: `session.entries` never returns its bytes. Inserted images are a separate case and carry their bytes as base64 (W6.2).

  A runner never adds `size`, `width` or `height` to a part of an entry it has already served. Adding them changes the part's digest, and a carried replacement or strip that expects the old digest cannot follow it: keeping the old digest is stale, and taking the new one is a new edit, which under PR2 invalidates every bound part after it. A runner that starts sending these fields does so from a boundary stored with the session: entries created after it carry them, and older entries keep the form they were first served in. The provider plans with what it has; media without `size` make a byte sum a lower bound.

**W4.5a The last-resort note.** When RD7 or RD8 leaves the runner no other way, it renders one line of text in place of a media item, in the item's position:

```text
[media not shown: kind=<kind> mime=<mime> bytes=<size> sha256=<first 12 hex> reason=request_cap]
```

`kind` is `image`, `audio` or `video` for those MIME top-level types, and `document` for every other type. `bytes` is the file's own size and `sha256` the first 12 lowercase hex digits of its SHA-256. The words sit inside the request bytes, so they never change once a runner has used them. A note for RD7 or RD8's last resort uses `reason=request_cap`. An item that can't be sent at all (RD7, last sentence) uses `reason=too_large` for an item over its own limit, `reason=modality` when the model doesn't take that kind, `reason=carrier` when the route can't carry that kind in that place (for example inside a tool result), and `reason=mime` when the format isn't accepted or can't be recognized. A runner may also use `aged`, `undecodable`, `store_failed`, `provenance` and `not_requested` for its own reasons; a reader treats every reason as text. The note exists only in the rendered request: the stored part, its entry and part ids and what `session.entries` returns stay the media item, unchanged. Because the runner decides the note at each send and it is not in the provider's view, the same history renders the same notes with the same bytes on every request, until a view removes the item.
- `opaque`: provider-specific content the runner sends back as it is (AI SDK `custom`, Anthropic's server-side fallback). `provider_kind` (string, `provider.type`, for example `anthropic.fallback`) and `size` (integer, optional). It can only be dropped.

**W4.6 Cleaning tag notation from replies.** A model reply's text is cleaned exactly, in this order: the leading prefixes are split off (their first number is the model's own tag, T7); every remaining well-formed `§N§` is removed; then the malformed hybrids `§N">`, `§N">§` and `§N">§M§`; then a dangling `§N` with at most one improvised non-word closer (never followed by a digit or by `.` and a digit, so `§5.1` stays); then any stray `§`; then surrounding whitespace is trimmed. If cleaning leaves the text empty, it becomes empty only on a route that accepts an empty text part; elsewhere the original text stays (standalone: Anthropic accepts empty text, other providers keep the original). Only the model's own replies are cleaned; user, notice and tool text is never changed. Standalone cleans because models, after heavy drops, start writing numbers as delimiters, including broken forms. The view library ships this function with standalone's test cases.

**W4.7 Which parts are numbered.** Every part the model sees as text, other than what a view inserts:
- text parts of user, notice and assistant entries;
- tool parts, for their result, whatever its format: text, JSON, error or denial text, or only attachments.

Never numbered: reasoning, files, opaque parts, the text of `system` entries, provider-executed tool parts (which the host sends back by reference or as signed blocks, so no prefix can be attached), and any part marked `omitted` (W4.3).

The prefix is the number between two section signs followed by one space: `§12§ `. The runner renders it in front of a text part's text and a tool result's `output`. A tool result with no text renders the prefix followed by `[image]` when every attachment is an image, or `[file]` otherwise.

**W4.8 Compact form.** A part in compact form leaves out a tool part's `output`, each `delivered` text (their sizes stay), and a reasoning part's `text`. Everything else, including the full tool `input` and every text part, stays. `digest` is always the checksum of W7's full-detail projection minus its listed metadata, so an edit computed from compact detail names the exact part.

**W4.9 What may change.** A stored entry changes only when a tool part in it goes from `running` to a final status with its result (also when the host stores that result in a later message), or when a send is delivered with one of its results. The runner then sends the changed entry again in its next notice. Any other change to a stored entry is a transcript change (W5.2 `transcript_changed`).

A running tool part that settles as omitted is not an entry update under
this section. It loses its number, so the numbers after it move, and the
runner serves it as a transcript change (W4.12 O5).

For rides delivered after adopting 0.2.6, the runner sets `send_id` and
`forms`: the send's `delivery` list restricted to `tool_result`,
`turn_system` and `turn_system_cleared`, in list order. Both are omitted when absent, preserving older
bytes and checksums. The runner never adds them to a delivered item it has
already served: that would be a transcript change. Absent `forms` means
`[tool_result]`. Subject to the fixed delivered-form rules below, each ride
takes the first form its model route supports at
that position, under llm-runner §9.7's recorded per-session/model route
decision and existing template-authority and provider-position rules.
Unsupported persistent system form falls back to append; old rides always append.
Rendering uses llm-runner's shared `rides` module, also re-exported by this
crate. A ride's optional `tokens` follows W4.11's per-part count and family
rules, including later arrival without a transcript change, and enters no
checksum (W7).

A provider treats `turn_system_cleared` like `turn_system` for placement and
selection, but delivers it only where the runner recorded it: the runner
chooses the form, never the provider. A `turn_system_cleared` ride renders as a
cleared turn-scoped system message on a route that clears at the next user-role
message, and is omitted on any other route. It never renders as a persistent
`turn_system`. A runner applies this rule whether or not it uses the view
library; that library's `render::cleared_ride` is the reference implementation.
The runner records once, at delivery, the form actually delivered, using the
same value the notices fact serves as `delivered_as`. That record never changes.
A ride delivered as `turn_system_cleared` follows the clearing-or-omission rule
for its whole life. A ride delivered as `tool_result` or `turn_system` keeps the
existing per-route selection rules on later routes, except that it never
selects `turn_system_cleared`: persistent text never becomes transient after a
route switch. The runner passes the recorded delivered form as the first
argument to `render::cleared_ride`, not the first item in `forms`. This release
adds no `Delivered` wire member for that runner-owned record.
The ride's `tokens` retains W4.11's current meaning: a count of its full text,
not a view-specific rendering.

**Discarded rides: narrow content exception.** Only for tool parts in entries
behind the session's applied cut, once that cut has passed the carrying part
for at least 24 hours, and only when the applied view has no edit naming that
part, the runner may discard ride records (W6.2). On later reads
it omits the discarded `Delivered` items and recomputes the part's and its
entry's digests. `history_version` does not move and no notice is sent. The
part's `rides` display fact goes away too. A reader MUST NOT treat a digest
change confined to such parts, in entries behind the applied cut, as
`transcript_changed`. This is the only exception for removing served content
under W4.9; every other content change remains a transcript change except
the result/delivery updates already allowed above. Count and timing metadata
keep their existing rules below.

Adopting unknown-number stretches is also not a transcript change and needs no notice, even when entry digests change (T9–T10, W7).

A stored entry may also gain a previously absent `completed_at`. That alone is not a transcript change: `completed_at` enters none of the W7 checksums, and adding it alone needs no notice. When the same update also changes a tool result or delivers a send, the rules above still apply and the notice carries the entry with its `completed_at`. A `completed_at` once served does not change. Likewise, previously stored `speaks_for` attribution may first appear under W1.4 without a transcript change or notice (W7); its identity and optional sent name never change. Known `host_parts` facts and known `host_frames` facts may likewise first appear on an already stored entry without a transcript change or notice (W7). If the same update also includes a notice trigger, the runner sends the notice normally.

Count metadata updates alone (W4.11) are not entry changes, never divergence, and require no notice; they enter none of the W7 checksums. A changed count under the same family is an update, not a transcript change. If the same update includes a notice trigger, the runner sends the notice normally.

**W4.10 Mapping from the AI SDK provider prompt (LanguageModelV4),** for runners and as the completeness check of this model:

| AI SDK | Neutral model |
|---|---|
| `system` message (string) | runner's system prompt, not an entry; a turn-scoped system message is a `system` entry |
| `user` `text` / `file` | `text` / `file` |
| assistant `text` | `text` |
| assistant `reasoning` (Anthropic signature or redacted data) | `reasoning`, `seal: signed` |
| assistant `reasoning` (OpenAI encrypted content) | `reasoning`, `seal: encrypted` |
| assistant `file` / `reasoning-file` | `file` / `file` with `reasoning: true` |
| assistant `custom` | `opaque` |
| `tool-call` + its `tool-result` (tool or assistant message) | one `tool` part |
| `tool-call` with `providerExecuted` | `tool` with `provider_executed: true` |
| result `text` / `json` / `error-text` / `error-json` / `execution-denied` | `output` with `output_format` and `status` |
| result `content` (text, file, custom) | text joined into `output`; files and custom items as `attachments` |
| `tool-approval-response` | the tool part's `approval` |
| Gemini thought signatures (`providerOptions.google.thoughtSignature`) | `seal: signed` on that part |

Provider options a host keeps on a part (cache control, citations) are the runner's: it renders them with the part as it is, and decides which stay valid for a replaced field.

**W4.11 Optional token counts.** Except for the capability-gated `notes_tokens` below, these additive fields require no new capability. A runner may send part `tokens`, each `delivered` item's `tokens`, and assistant-entry `reasoning_tokens` in `session.entries` pages and notices, including compact parts. Reasoning parts have no per-part count. An absent count means the provider keeps its own estimate, never zero.

Exception: an omitted part (W4.12) carries no token count and costs nothing (O4).

**Coverage.** Part counts cover full content as the runner renders it to the model provider, without message framing, using that family's counter. They describe full content, not a view's rendering.

| Part / field | Counted content |
|---|---|
| Text `tokens.count` | Text including its tag prefix when the runner renders one. |
| Tool `tokens.input` | Tool name plus arguments as rendered. |
| Tool `tokens.output` | Everything in the result as rendered: text (including any tag prefix), delivered text and images by the reading model's image rule. |
| Delivered `tokens.count` | The ride's `text`, using the same family and stability rules as per-part counts below. |
| File `tokens.count` | The reading model's image rule; other media (audio, video, PDF) omit `tokens` unless the runner has a rule. |

**Families.** Every page or notice carrying any of these counts MUST carry `token_family`. A session has one family at a time. The reader adopts the family named by each response in receipt order and MUST discard held counts of any other family. All counts added by this section in that response use its family. The family is a runner-assigned id for counting rules, not a model-name format (for example `claude-v5/1`); compare the whole string by equality only. It changes whenever the same input would count differently; the runner then recounts everything, for example on a model switch.

Alongside `token_family`, a page or notice may carry `token_family_exact` (boolean). `true` means the family uses the model's own tokenizer; `false` means a stand-in, for example o200k for an unknown model. Absent means unknown and readers treat it as `false`.

**Part stability.** The runner counts each part once for unchanged content within one family. Once sent, that count MUST NOT change while the content and family are unchanged. A part not yet counted omits `tokens`. A tool part gets `tokens` only once its result exists; a running tool omits it. A tool result arriving is a W4.9 change, and its new count accompanies the changed entry.

**Reasoning estimate.** Assistant-entry `reasoning_tokens` is `{count, measured}`. With `measured: false`, the count is the model provider's separately reported reasoning tokens when available. Only when no reasoning figure is reported is it the step's output tokens minus every counted non-reasoning output, files included; omit it when that accounting is unavailable. The estimate may change on a later page.

**Measured reasoning.** With `measured: true`, the runner MUST check from its own serialization that request N's rendered prompt is a byte prefix of request N+1's: system, tools and messages in the provider's wire format as the provider receives them, excluding sampling settings. Checking only the message list handed to a host is insufficient and always means `measured: false`. Request N is the request that produced the assistant entry being measured. The value is input(N+1) − input(N) − A − F. Here input(N) is request N's total prompt tokens as defined for `last_prompt_tokens`: uncached input plus cache reads plus cache writes. A is the count of everything actually appended to the checked prompt between the two requests, as rendered there (not the full-content counts where an edit makes them differ), except the step's reasoning being inferred. F is the family's message-frame cost per appended message, not already in A. Both request prompt totals, the step's reported output tokens (reasoning included, i.e. what the step generated), and every operand of A and F must be available; otherwise no measured value is sent. Keep the value only if 0 ≤ value ≤ that output total.

**Reasoning stability.** Once sent with `measured: true`, the runner MUST freeze the value within its entry and family: no later page in that family may change it; providers may rely on that. On a family change, the runner sends a new value only if it can measure again, otherwise it omits it.

**Surface counts.** Notice conditions may carry `system_tokens` and `tools_tokens`, each `{count, exact}`, for the request the runner sends next under these conditions. They never go in rides. `system_tokens` covers the runner's own system text, not system entries (those are parts); `tools_tokens` covers tool definitions. `exact: true` means the counted bytes are the bytes the model provider receives; `exact: false` means the runner counted what it handed the host, which rendered the final format. Providers may use inexact counts for reporting but SHOULD NOT use them for drop decisions. All `count`, `input` and `output` values follow W1.2; `measured` and `exact` are booleans.

Notice conditions may also carry optional `notes_tokens: {count, exact}`. It
counts the runner-rendered notes pending now that the runner will put on its
**next request** under these conditions, not the notes the last request carried.
These notes are not entries and ride every request until the next prefix
rebuild: plan notes and tool notes, including `tool_addition` and `tool_removal`
system messages. A note scoped to one request, such as a turn reminder that
clears, is not counted. The same `exact` semantics, token-family rules and W1.2
count bounds as `system_tokens` and `tools_tokens` apply. Like those counts,
`notes_tokens` is notices only, never rides, and is count metadata outside every
checksum.

Send `notes_tokens` only to providers declaring `compaction-notes-tokens/v1`.
For a declaring provider, `system_tokens` excludes these notes. For any other
provider, omit `notes_tokens` and keep the notes counted inside `system_tokens`;
sending a separate count to such a provider would double-count them. Readers
accept an absent `notes_tokens`; absence is not a zero count.

A view's predicted request size is its kept parts plus `system_tokens`,
`tools_tokens` and `notes_tokens`, using estimates for absent counts. For a
non-declaring provider, notes are already inside `system_tokens` and MUST NOT be
added again. Providers treat the notes as fixed prompt they cannot drop. When
sizing from the last measured request, the provider uses the next-request count to add note growth
since that measured request to the fixed part of the prompt, rather than
lagging one pending note behind or counting previously measured notes twice.

**Notice budget.** The W5.2 budget is on the serialized compact `entries` array. Drop entry counts (`tokens`, `reasoning_tokens`) first, then the entries if still over budget. Condition counts stay, and `token_family` stays whenever any count remains. Providers may read omitted entries and their counts with `session.entries`; condition counts are not returned there. Counts, `token_family` and `token_family_exact` sit outside every W7 checksum.

**W4.12 Omitted parts.**

- O1. A runner marks a part `omitted` only when its host's own request builder leaves that part out of every request, by a rule the runner can name for that host version. Example: OpenCode 2.4 leaves out a cut reply's tool calls that never ran (unless their error is a tool-input error) and every item after the cut reply's last call that ran. The fact describes the host's own request builder. A part that a view drops, replaces or cuts is not omitted.
- O2. An omitted part takes no number. It carries no `tag`, and T1's count skips it.
- O3. No view edit may name an omitted part. The runner refuses such an edit as it refuses one naming a part it does not hold.
- O4. An omitted part costs nothing in a request. It carries no `tokens`, and a provider counts it as zero.
- O5. A part never gains or loses `omitted`, with one exception. A tool part handed over `running` may become omitted when it settles without having run, and only if no request has rendered its number or the number of any part after it. The runner serves the change as a transcript change (a notice), with the numbers after it recounted. If such a number was already rendered, the part stays numbered (O6).
- O6. The provider declares `compaction-omitted-parts/v1` alongside `compaction-provider/v2`. The runner reads the declaration at every Setup, as for `compaction-numbers-unknown/v1`. Without it, the runner marks nothing omitted and numbers such parts as before. A runner never changes a number already rendered into a request: parts it numbered before it began marking keep their numbers.

## W5. Ops

### W5.1 `compaction.setup` (provider)

Request:

| Field | Type | Meaning |
|---|---|---|
| `preset` | string | The session's preset, for example `head`, `worker`, `reader`. |
| `child_harness` | string, optional | The harness the provider binds when it creates sessions for this session's work, such as summarizer children, on this same runner. Absent means the session's own harness. The runner sends it only when its own host for the session cannot create sessions. |
| `model` | `ModelRef` | W3.1. |
| `accepts_images` | boolean, optional | Whether the session's model reads images. The runner sends it only when known; absent means unknown. A provider inserts images only when it is `true`. |
| `view_anchor` | boolean, optional | Runner opt-in to checksummed `View.built_through` and `View.new_signed`. Only `true` enables either member. |
| `view_in_setup` | boolean, optional | Whether a view that the runner accepts before the answer to this Setup is in the first request it renders afterwards (S7). Only `true` says so. A runner decides it for each Setup, because it can depend on the harness and on whether a request is still to be rendered. |
| `limits` | `Limits`, optional | The runner's own read ceilings and window budget, below. May be sent to every provider. |
| `context_window` | integer | W3.4. |
| `output_reserve` | integer | W3.4. |
| `rules` | `ProviderRules` | W3.3. |
| `signed_floor` | `{through: string}`, optional | W3.5. Send only to providers declaring `compaction-signed-floor/v1`. |
| `statement_epoch` | string, optional | W3.5. Fresh at every Setup, never repeated within the session's life; 1 to 64 visible ASCII characters (`0x21`–`0x7E`). Replaces the held epoch. Only for providers declaring `compaction-statement-seq/v1`. |
| `statement_seq` | integer, optional | W3.5. Sets the provider's held stamp to this value, even when lower. Send only with `statement_epoch`, only to providers declaring `compaction-statement-seq/v1`. Neither member means clear both held values. |
| `detects` | array of cause names | The ride causes (W5.3) the runner can detect (RD5). |
| `applied_view` | `AppliedView`, optional | The view the runner applies now: after its restart, the one it reloaded; for a session moved in, the installed first view. |
| `newest` | `Cursor`, optional | The newest entry; absent for an empty transcript. |
| `sealed_through` | `SealedThrough`, optional | `{ordinal, mid, tag_checkpoint}`: the last sealed entry (SH1). Only to providers declaring `compaction-sealed-history/v1`. |
| `host_compacted_through` | `Cursor`, optional | The newest message that the host's own summary replaces, as long as no view applies because of it (M3). Only to providers declaring `compaction-host-compacted/v1`. |
| `forked_from` | `ForkedFrom`, optional | `{harness, session, through, origin_mid}`: the session this one was split off from. `through` is this session's `Cursor` of the last shared entry, `origin_mid` the same entry's message id in the origin (M4). Only to providers declaring `compaction-forks/v1`. |
| `host_can_compact` | boolean, optional | Whether this session's host can compact by itself, so that the provider may leave it to the host (S8). Only `true` says so. |
| `now` | integer | The runner's clock. |

The provider never derives `child_harness` from runner or host names. A Setup that changes it applies to the next child; a running child keeps the harness it was created with.

`Limits` is `{page?: {max_entries?: integer, max_bytes?: integer},
select_max?: integer, window?: {entries?: integer, bytes?: integer}}`. Every
member is optional; absence states no bound for that dimension. All integers
follow W1.2. `page.max_entries` must be at least 1, like a read's `limit`: this
keeps "at most `limits.page`" consistent with "at least one entry when any
matches". Other bounds may be 0. Typical values are a page of 512 entries and
1 MiB, `select_max` of 256, and a window of 8,000 entries and 64 MiB; these are
illustrations, not contract constants or defaults.

The `after` page ceiling applies to all providers (W5.4). Named-read caps,
named-read continuation and the window budget apply only to providers declaring
`compaction-limits/v1`. A runner that asked for Setup during a notice pass does
not ask again in that pass; it waits out its existing backoff (S6).

The runner sends `view_anchor: true` only when it verifies `built_through` and
`new_signed` in the view checksum and plans views through `render::plan_view`
(view library 0.1.8 or later). Without that true flag, the provider sends neither
member and seals the checksum over `version` and `edits` only, exactly as in
0.2.9. A Setup adding or removing the flag applies to the next view. Every future
view field that enters the checksum needs its own Setup opt-in; lenient field
decoding alone cannot make an older runner verify a new checksum shape.

Answer: `{"answer": "ready"}`, or `{"answer": "host_compacts", "head": boolean}` when the person left compaction to the host (S8), only after `host_can_compact: true`. Refusals: `unknown_preset`, `invalid_params`.

### W5.2 `compaction.notice` (provider)

When the runner sends one: after a message is stored (a user, notice or system entry; an assistant entry at the end of its model step, never while it streams); after an entry changes (W4.9; an entry only gaining `completed_at`, stored `speaks_for` attribution, `host_parts` facts or `host_frames` facts, or count metadata updates alone, does not count); after a revert or branch switch; after it refused a view at a step boundary; after it wrote a host marker. If an update also includes a notice trigger, send the notice normally. Changes made while a notice is unanswered go into the next one (N3).

Adopting unknown-number stretches requires no notice (T9–T10, W7).

After refusing a session's read `transient`, the runner sends that session one
wake notice once it can answer the read, even if nothing changed. This is the
only case where a notice may carry no change: it takes the next `seq`, the
current `conditions` and `applied_view` (absent when no view applies), and no
entries or events. The one-notice-at-a-time rule (N3) still applies; the provider
already reads any gap on every notice (N4), so a conforming provider needs
nothing new.

Request:

| Field | Type | Meaning |
|---|---|---|
| `seq` | integer | 1 for the session's first notice after each Setup, then one more for each notice. The runner keeps the counter in memory and restarts it whenever it calls Setup. |
| `newest` | `Cursor`, optional | The newest entry after the change; absent only when the transcript is empty, including after a revert to an empty transcript. |
| `applied_view` | `AppliedView`, optional | The view the runner applies now: not an accepted view still waiting for the next step boundary. Absent when it applies none. |
| `sealed_through` | `SealedThrough`, optional | As in Setup (W5.1), current at this notice. |
| `host_compacted_through` | `Cursor`, optional | As in Setup (W5.1), current at this notice (M3). |
| `conditions` | `Conditions` | W3.5. |
| `token_family` | string, optional | Required when the notice carries W4.11 counts; applies to all of them. |
| `token_family_exact` | boolean, optional | Alongside `token_family`: the model's own tokenizer (`true`) or a stand-in (`false`); absent is unknown and treated as `false` (W4.11). |
| `events` | array of `Event` | Below. Empty when nothing but entries changed; may be left out when empty. |
| `entries` | array of `Entry` | In compact form, oldest first: every entry stored since the previous notice, plus every changed entry again. For the first notice after Setup, only entries newer than Setup's `newest`, plus entries changed since Setup (N6). The serialized compact array's budget is 1,048,576 bytes. Drop entry counts first, then omit the entries if still over budget; condition counts stay, and `token_family` stays whenever any count remains (W4.11). The provider pages for older or omitted entries with `session.entries`, as already required; it does not return condition counts. May be left out when empty. |

Events, each an object with an `event` field:

| `event` | Fields | Meaning |
|---|---|---|
| `transcript_changed` | `from_ordinal` | Entries from this ordinal on may differ from what earlier notices and reads said: a revert, a branch switch, a host edit of stored messages, or an omitted settlement (W4.12 O5). Sent in the first notice after the change. A runner whose host never reverts, switches branch, or changes stored messages beyond what W4.9 allows never sends it, except for O5, which is a transcript change even for a host that otherwise sends only W4.9 updates. |
| `view_refused` | `version`, `refusal` (W6.5) | A view the runner refused when it came to apply it: a ride's answer, or an accepted view that no longer fits the transcript at the next step boundary, including a host rendering failure (W6.6a). Also an applied view dropped because its cut's message left the active path (W6.6). |
| `marker_written` | `version` | The runner wrote its host's compaction marker for this view's cut. |

Answer: `{"answer": "received"}`, or `{"answer": "setup_required"}` when the provider holds no session for the route (it restarted), or drops the notice under W3.5 (foreign epoch, mismatched epoch presence, or stamp without epoch); the runner then calls Setup before its next notice. Refusals: `invalid_params`.

### W5.3 `compaction.ride` (provider)

Request:

| Field | Type | Meaning |
|---|---|---|
| `causes` | array of cause names | Every cause that applies, at least one, none twice. |
| `deadline_ms` | integer | How long the runner waits for the answer. Its choice; a ride that may make the provider read the transcript from scratch, for example after either side restarts, can get a longer one. This never implies `cache_expired`, which RD3 alone governs. |
| `conditions` | `Conditions` | W3.5. |
| `applied_view` | `AppliedView`, optional | As in a notice. |
| `media_over` | array, optional | With `media_over_limit`, and only then: each broken limit as `{limit, value?, actual?}`. `limit` is `count`, `long_edge_above` or `request_bytes` (W3.3). `value` is the limit as stated, or as the model provider's refusal states it; `actual` is what the request holds (items, or bytes). Each is absent when unknown. |
| `request_tokens` | integer, optional | With `over_limit`: the model provider's stated count after a length refusal (for example, "prompt is too long: N tokens > M maximum" or "resulted in N tokens"), or the runner's exact count before sending. Absent when neither is known; never an estimate. |

Causes:

| Cause | When the runner rides with it |
|---|---|
| `cache_expired` | The runner holds every cache touch since its own start, warms included, and its own clock shows that the newest touch plus that touch's reported lifetime has passed. Unknown until a touch arrives after start or after a serving-model change, including a switch away and back; never for an `implicit` cache. After warming stops, use the last touch plus its lifetime (RD3). |
| `chain_reset` | It is about to start a new request chain on a chained route (connection age or idle limit, a run starting without a kept connection). On a route whose model provider keeps a prefix cache apart from the connection, a new chain does not by itself lose the cached prefix. |
| `model_change` | The next request uses a different model than the previous one, other than a one-step fallback (RD6). |
| `effort_change` | The next request uses the same model with a different reasoning effort or thinking mode, and that change loses the cached prefix: a thinking-mode change always, an effort change unless the model keeps its cache across effort changes. `llm-runner/v1` §9.3.6 says when a runner sends it. |
| `tier_change` | The next request uses a different service tier, compared as W3.1 says. The runner rides before the first request at the new tier, also in the middle of a turn, and also on the way back to the default. |
| `account_change` | A different account. |
| `surface_change` | A different system prompt or tool definitions. |
| `over_limit` | Before sending, an exact count exceeds the usable window, or the model provider has refused the request for length (W3.4). |
| `media_over_limit` | Before sending, the request breaks a stated `media` limit (RD7), or the model provider refused it for its media (RD8). Only to providers declaring `compaction-media-limits/v1`, and listed in `detects` when the runner states `media`. |
| `window_over_budget` | The soft window-budget schedule in W3.5 asks for a view. Only to providers declaring `compaction-limits/v1`, and listed in `detects` when the runner can detect it. May accompany other causes; it does not imply a lost cache. |

A cause says what changed at the runner, not what the provider must do. Only `over_limit` and `media_over_limit` need a smaller request. For `media_over_limit`, `nothing` means the provider can remove no more media: the runner goes straight to its last resort (W4.5a) and doesn't ride again for media in that step. With every other cause, `nothing` is a valid answer, and a provider decides from its own policy whether that cause makes edits cheap to land. `window_over_budget` alone is a valid ride with no cache-loss cause; it never ends or refuses a step for exceeding the budget.

Answer: `{"answer": "view", "view": View}` or `{"answer": "nothing"}`. The runner checks a returned view like one handed over with `session.apply_view` (W6.5). If accepted, it applies the view to this very request and stores it as its latest; if refused, it keeps its view and reports `view_refused` in its next notice. Without a view it can apply, it uses an accepted view that waits (RD9). With a pre-send `over_limit`, it refuses the turn with `context_ceiling` only if an exact count still exceeds the usable window. After a length refusal, it follows W3.4's resend rule.

Refusals: `unknown_session` when the provider holds no Setup or drops the ride
under W3.5 (foreign epoch, mismatched epoch presence, or stamp without epoch);
`invalid_params` for malformed parameters.

### W5.4 `session.entries` (runner, `compaction-runner/v1`)

Request:

| Field | Type | Meaning |
|---|---|---|
| `select` | object, with `by` | `{"by": "after", "after_ordinal"?: integer, "limit"?: integer}`: entries with an ordinal greater than `after_ordinal` (from the first when absent), oldest first, at most `limit`, which must be at least 1 when present. `{"by": "mids", "mids": [string]}`: those messages; ids not on the active path are left out. `{"by": "tags", "tags": [integer]}`: the messages holding parts with these numbers; tags not on the active path are left out. Named reads use request order for providers declaring `compaction-limits/v1`, transcript order otherwise. |
| `detail` | `compact`, `full` | W4.8. |
| `max_bytes` | integer, optional | Stop adding entries once the page's entries reach this many bytes of JSON. A page holds at least one entry when any matches. |

Answer:

| Field | Type | Meaning |
|---|---|---|
| `entries` | array of `Entry` | |
| `token_family` | string, optional | Required when the page carries W4.11 counts; applies to all of them. |
| `token_family_exact` | boolean, optional | Alongside `token_family`: the model's own tokenizer (`true`) or a stand-in (`false`); absent is unknown and treated as `false` (W4.11). |
| `next_after` | integer, optional | For `by: after`: the ordinal to continue after when more entries match than fit. Absent when the page reaches the end. |
| `unanswered` | array of strings or integers, optional | For named reads, the remaining held mids or tags, in request order. Only to providers declaring `compaction-limits/v1`; the provider asks again for these names. Missing names are never listed. |
| `head` | object | `newest` (`Cursor`, optional) and `applied_view` (`AppliedView`, optional) at the moment of the read. |

Refusals: `invalid_params`; `transient` when the runner cannot answer the read
yet but will (W1.3). A read that reaches a part-number index still being filled
waits up to the runner's bounded read wait, then is refused with
`cause: index_filling` if the runner still cannot answer it. Once it can answer,
the runner sends the wake notice required by W5.2. A read reaches the whole
active path, including entries a cut leaves out.

A `select` with `by: tags` naming any number the runner cannot place is refused
as a whole with `numbers_unknown` and detail `{"tags": [<the requested tags it
covers>]}` (W1.3). This is permanent for that session, never `transient` and
never a silent leave-out: leave-out means the number is not on the active path.
For a provider without `compaction-numbers-unknown/v1`, the runner also refuses
any read that would return an entry with unknown numbers (W1.4: a sender uses
a field only when the receiver declared its capability), with the same
code and no `tags` detail. Such a provider retries it like any read error it
doesn't know, so it can't read that history until it declares the capability.

**Page ceiling, all providers.** An `after` read returns at most Setup's
`limits.page`, whatever its `limit` and `max_bytes` ask for, and continues with
`next_after`. Each stated bound and each requested bound applies; a missing
bound adds no ceiling. A page still holds at least one entry when any matches,
even one larger than the byte limit. This is safe for every provider: conforming
providers were already required to page with `next_after` rather than assume a
read returns the whole transcript.

**Named reads, declaring providers only.** For `compaction-limits/v1`, a `mids`
or `tags` read naming more than `limits.select_max` names is refused with
`invalid_params` and detail `{"field": "select", "problem": "too_many", "max":
<select_max>}`. Within that cap, answer in request order until the page byte
limit (the read's `max_bytes` and Setup's `limits.page.max_bytes`, when stated),
then list the remaining held names in `unanswered`. The minimum-one-entry rule
still applies. A name the runner does not hold on the active path is left out,
as before, and is never in `unanswered`. A named read is never cut short without
`unanswered`. For providers that do not declare, named reads are answered in
full, in transcript order as before, with no `unanswered`, regardless of these
new bounds.

### W5.5 `session.apply_view` (runner, `compaction-runner/v1`)

Request: `{"view": View}`.

Answer: `{"answer": "accepted"}`: stored durably; it applies from the next step boundary, or to the request of a ride before that (RD9). Or `{"answer": "refused", "refusal": ViewRefusal}` (W6.5): not stored; the runner keeps its view.

Refusals: `invalid_params`.

### W5.6 `session.applied_view` (runner, `compaction-runner/v1`)

Request: `{}`. Answer:

| Field | Type | Meaning |
|---|---|---|
| `view` | `View`, optional | The whole view the runner applies now; absent when it applies none. |
| `applied_by` | string, optional | The module id the daemon attested for the route whose `session.apply_view` installed that view. The runner records it when it accepts the view, never from a request field. Absent when the runner did not record it, such as a view applied before support for this field or a moved-in first view. |

A runner that applies compaction-item changes under W2.5 MUST send `applied_by` for views whose applying module it recorded. A provider treats a view whose `applied_by` is not its own module id as foreign: it takes neither the cut nor the edits, and replaces the view whole with its first apply at a higher version. Until then the runner keeps applying the foreign view unchanged (W2.5), unless W6.6 requires dropping it. With `applied_by` absent, the provider keeps its current behaviour. Unknown answer fields are ignored (W1.4).

### W5.7 `session.send` and `run.result` (runner, `llm-runner/v1`)

Used as llm-runner publishes them; this contract adds nothing. What a provider sends:

- Reminders: a template send (`template`, no `prompt`), `send_id` derived from what it delivers, and `delivery` as an ordered list: `["tool_result"]`, or `["steer"]` for text the model must act on.
- Summarizer runs: a send that starts a run in its own child session, with its system prompt, model and generation settings; then `run.result` until the run finishes.

### W5.8 `harness_move.list_page` (runner, `compaction-runner/v1`)

Reads one page of a move list (MV8). The answer is bare, like every answer on this route (W1.1). Request:

| Field | Type | Meaning |
|---|---|---|
| `list_id` | string | The move list's id, as the coordinator gave it to the provider. |
| `offset` | integer | Byte offset into the list to start from; 0 for the first page, then the previous page's `next_offset`. |
| `limit` | integer | The most bytes to return; at least 1. |

Answer:

| Field | Type | Meaning |
|---|---|---|
| `list_id` | string | The request's `list_id`. |
| `offset` | integer | The request's `offset`. |
| `data_base64` | string | Standard base64, with padding, of at most `limit` list bytes starting at `offset`. |
| `next_offset` | integer or null | The offset of the next page, or null when this page ends the list. |

The provider reads from offset 0 until `next_offset` is null and concatenates the decoded pages in order. It never assumes a page length. Refusals: `invalid_params` with `field` `offset` (past the end of the list) or `limit` (below 1); `harness_move_list_gone`; `harness_move_served_by_destination`; and `compaction_not_permitted` (W2.5) for a caller that is not the session's provider. A runner that never holds move lists answers `unknown_method`.

### W5.9 The move list, version 2

The bytes MV8 serves for a move with sealed history (SH7) are one UTF-8 JSON object. A list without `list_version` has the form the provider defined before this section, and keeps its meaning. The list is strict: an unknown member at any level this section defines is refused, because a skipped member could hide content.

| Field | Type | Meaning |
|---|---|---|
| `list_version` | integer | `2`. Any other value is refused. |
| `sealed_through` | `SealedThrough`, optional | `{ordinal, mid, tag_checkpoint}`: the border. Absent when nothing of the chat is sealed yet; it is never sent with ordinal 0. |
| `session` | `SessionRef` | `{runner, harness, session}`: the destination. |
| `source_harness`, `source_session` | string | The session the chat leaves. The runner of the source isn't named, because nothing depends on it. |
| `source_runner_entries` | boolean | Always `true`: `messages` carries the destination's own entries. Any other value is refused. |
| `preset`, `model`, `context_window`, `output_reserve`, `rules` | as in Setup (W5.1) | What the destination's Setup will say. The provider builds the first view for these and checks its size. Required, as in Setup. |
| `project` | `{id, root}`, optional | The chat's project: its id and its folder on this computer, both strings. The folder decides which settings apply to the first view. Never shown to a person. |
| `now` | integer | The time of the move, Unix milliseconds. |
| `tag_floor` | integer, optional | The highest tag the chat has used so far, also for messages that are gone. New tags start above it. |
| `source_newest` | `EntryRef` | `{ordinal, mid}`: the source's newest entry at the freeze. Equal to the border when nothing is in use after it. |
| `newest` | `Cursor` (W4) | `{ordinal, mid, digest}`: the destination's newest entry, as `session.read` there gives it. It is the last row's entry, or the entry at the border when there is no row. |
| `view` | `View` (W6), optional | The source's applied view at the freeze, unchanged, with its version and checksum. Absent only when the source applied none. |
| `messages` | array of rows | One row for each destination entry after the border, in order. May be empty. |

One row:

| Field | Type | Meaning |
|---|---|---|
| `entry` | `Entry` (W4), compact form | The destination's own entry, exactly as its `session.entries` will serve it: ordinal, mid, role, parts with id, kind, digest, call id, tag. |
| `source` | array, optional | The source entries this row took something from, in order: `{ordinal, mid, parts}`. Absent for a row the destination added itself. Never empty. |

`parts` of a source entry is an array of `{id, to, attachments?}`, in the source's order. `id` is the source part's id. `to` lists the ids of the parts it became in this row. An empty `to` says that the part has no counterpart anywhere. `attachments` is an array of `{id, to}` in the same sense for the attachments of a tool result, and is sent only when their ids differ. A source entry whose compact form has no parts, for example the message that only held the results of calls, has empty `parts`.

Rules, checked by `move_list::check` in this crate:

1. The first row's `entry.ordinal` is the border's ordinal + 1, or 1 without a border, and each next one is one higher.
2. A source entry is listed in every row that took something from it, always with the same `mid`. Read row by row, the source ordinals never go down and never jump: the first is the border's ordinal + 1 (1 without a border), each next one is the same (only in a later row, never twice in one row) or one higher, and the last entry is `source_newest`. Anything else is `source_incomplete`, never "nothing to carry". Rows without `source` may stand anywhere, and mean that the destination added them. A row whose own compact form has no parts, because it only holds results that joined their calls' parts in an earlier row, still lists the source entry they came from, with empty `parts`.
3. Every `to` names a part of the same row's `entry`, and no destination part is named by two source parts. A source part is listed once in a row. It is listed in several rows only when it became parts in each of them, for example a text part that was split in two. An attachment's `to` names attachments of the parts that its own source part's `to` names, not parts of the entry.
4. A part without any counterpart is listed once, with an empty `to`, in the first row that lists its entry. A source entry without any destination row is listed in the row before it, or in the first row if there is none, with an empty `to` for each of its parts. A reader also accepts such an entry alone in a row, because it can't tell it from an entry whose row exists and whose parts all have no counterpart.
5. No `mid` in `messages` repeats another one in the list or the border's.
6. `newest` names the last row's `ordinal` and `mid`, or the border's when `messages` is empty. Its digest can't be checked from the list.
7. Without a border `messages` holds the whole chat and isn't empty. `view` still stands in the list when the source applies one, because it can drop tool results long before anything is summarized, but it holds no cut: a cut means that something is closed, and then the list needs a border. Otherwise the list is `list_unreadable`.

What the list can't show is checked by the side that knows it: the source guarantees that the list ends at its newest entry, that every source part is listed, and that entries without a destination row are attached as rule 4 says. The destination guarantees that no `mid` exists before the border (runner contract, `sealed_history.unique_mids`). A coordinator never installs a list without a border for a chat that already moved with one (runner contract, `sealed_history.successor`).

**What the provider refuses before anything is written.** The coordinator shows these names as they are, and the source session stays in place:

| Code | Meaning |
|---|---|
| `list_version_unsupported` | `list_version` isn't one this provider reads. |
| `list_unreadable` | The bytes aren't a list in the form of this section, or a rule above other than the ones named below is broken. |
| `source_incomplete` | An entry or part of the source is missing, or the list ends before `source_newest`. |
| `view_mismatch` | The view's checksum is wrong, or it isn't the newest view the provider's store saw applied for the source session. |
| `border_past_cut` | The border lies after the view's cut. Entries without a summary would be hidden. |
| `border_mismatch` | Something the provider stored at the border's ordinal names another mid. |
| `message_id_repeated` | A `mid` in the list already exists before the border. |
| `first_view_invalid` | The new first view breaks a rule of W6, or no entry is in use after the border. |
| `first_request_too_large` | The first view doesn't fit the destination's usable window. |

## W6. Views

**W6.1 `View`**

| Field | Type | Meaning |
|---|---|---|
| `version` | integer | At least 1. Greater than every view the provider built for the session before. |
| `checksum` | string | Checksum of `version`, `edits` and the optional members below when present (W7). |
| `edits` | array of `Edit` | Applied in order. |
| `built_through` | string, optional | The `mid` of the newest entry the provider's index held when it built the view. |
| `new_signed` | open string, optional | Only `strip` is defined: authorize dropping invalidated signed parts in entries newer than `built_through`, as below. An unknown value behaves as absent. |

Providers send `built_through` and `new_signed` only when the latest Setup
contains `view_anchor: true` (W5.1). `View::seal_for_setup` enforces this gate.

At every point the runner checks a view, if applying its edits invalidates a `seal: signed` part under PR2, the render plan drops that part instead of refusing only when `new_signed` is `strip` and its entry is strictly after `built_through` on the active path. This never replaces a sealed part (PR5). The existing `signed_part_invalid` refusal stands when `built_through` is absent, its mid is no longer on the active path after a revert or branch switch, the signed part is in an entry at or before the anchor, or `new_signed` is absent or unknown. Ordinals cannot anchor this permission because they are reused after a revert. PR6 still applies: stripping reasoning never removes a protected entry's last tool part, and stripping cannot remove all its parts when it has no tool part.

A runner gets this strip behaviour through the view library's view-aware planning entry point (`render::plan_view`, or JSON `plan_view` for WebAssembly), supplying the whole view and the session's provider rules. The edit-only planning and rule-checking entry points do not grant this permission and keep refusing invalidated signatures. That remains conformant: stripping is an authorized alternative to refusal, never permission to keep an invalidated signed part.

**Provider guidance (informative).** Set `new_signed: strip` only for model families with captured evidence. Anthropic Messages has that evidence: on 2026-10-22, through a production transport with a cached prefix of about 31k tokens, Opus 5.5, Sonnet 5.5, Fable 5.1 and Haiku 5.5 each answered 200 under both adaptive and budget thinking with the newest assistant message's signed thinking removed mid tool loop. `cache_read` (the prompt tokens the provider read from its cache) equalled the unchanged control (31,318, or 31,280 on Haiku). Gemini thought signatures are also `seal: signed`; do not authorize stripping them until a Gemini capture exists, so invalidated signatures keep refusing. OpenAI reasoning is `seal: encrypted`. Under `signed_parts: bound` it reaches this rule too, and stripping it loses nothing the model would keep: GPT-6.2 accepts a request whose earlier history changed and drops the reasoning after the change itself.

**W6.2 `Edit`:** `since` (integer: the version of the first view that held this edit unchanged; a new or changed edit gets the view's own version) plus `op` and the op's fields:

| `op` | Fields | Effect |
|---|---|---|
| `drop` | `mid`, `part` (optional) | Leave out one part, or the whole entry when `part` is absent. Dropping a tool part removes call and result. |
| `replace` | `mid`, `part`, `field`, `value`, `expect` | Render one field of the part with new bytes. `expect` is the part's `digest` when the edit was computed. Fields: `text` (a text part, or a file part, which the runner then renders as a text block in the file's place; `value` a string); `output` (tool part; a string; the runner maps it to the host's result field, such as the error field of a failed call); `input.<key>` (tool part whose `input` is an object with a string at `key`; a string); `attachments` (tool part; an array of the attachment ids to keep); `delivered` (tool part; an array of the indexes of `delivered` items to keep). |
| `insert` | `at`, `message` | Render a message the transcript does not hold, such as the history head. `at`: `"start"` (before the first rendered message) or `{"before": mid}` (immediately before that entry, even if it is dropped). `message`: `id` (unique in the view, kept the same while the message is unchanged), `role`, `texts` (array of strings), `images` (array of images; may be left out when empty). Each image has `media_type` (string, currently only `image/png`) and `data` (string, standard padded base64 of the bytes). Only a `user`-role inserted message may carry images, and a provider inserts them only when `accepts_images` is `true`. Inserted messages are never numbered. |
| `cut` | `through` (mid) | Leave out every entry up to and including `through`: the entries the history head replaces. At most one per view. |

Dropping a whole entry with some omitted parts leaves out only its other
parts under PR2 and PR6; if all are omitted, the drop changes no rendered
content and has no PR2 or PR6 effect. A drop naming an omitted part is refused
under O3. A cut through or past an all-omitted entry still removes any visible
history before it and is checked as usual. An insert anchored before an
all-omitted entry still renders at that entry's position in transcript order.

A tool part's `replace` edits of `output` and `attachments` apply together,
as one edit of the stored result, in either order. When `output` is replaced,
the new text takes the place of the result's first text item, or goes at the
front if there is none; the result's other text items are removed. When
`attachments` is replaced, the result keeps the attachments whose ids are
listed and drops the others. A field the view does not replace stays as stored:
an `output` replacement alone keeps every attachment in its stored position,
not necessarily after the text. An id in `attachments` that the stored result
does not hold makes the edit one the runner cannot render. A runner that
detects this at handover refuses `bad_field`; if the host discovers it while
building a request from an accepted view, it is `render_failed` (W6.6a).

Rides follow their carrying output. Replacing a tool part's `output` without
an edit naming its `delivered` list suppresses all that part's rides; dropping
the output suppresses them too. If the view names `delivered`, its choice
stands. A ride otherwise renders only while its carrying output renders.

The runner may discard a part's ride records only once the session's applied
compaction cut has passed the carrying part for at least 24 hours and the
applied view has no edit naming that part. Any surviving replace, including
an output replace, retains its `expect` digest and therefore prevents
discarding that part's rides. A session without
compaction never discards ride records. A discarded ride is no longer
rendered or served; providers can rely on records being retained until both
conditions hold.

**W6.3 The render plan.** The view library turns a view and the transcript into a render plan, and every runner renders from it (V9): for each entry, keep or leave out; for each kept part, keep, leave out, or replace a field with given bytes; the inserted messages and where each goes; and each kept part's number, with whether its prefix is rendered. Rules: inserts at the start come first, in edit order; each entry follows in transcript order, preceded by the inserts anchored before it; a dropped or cut entry is left out; dropped parts are left out; an entry left with no parts is not rendered; numbered text gets its prefix (W4.7), except text a `replace` wrote, which is final. The runner applies the plan to its host messages, so everything the plan keeps goes out byte-identical. The plan is available from the Rust library, from its WebAssembly build, and as JSON test vectors.

An omitted part is not in the plan: it is left out before any edit applies
and takes no number (W4.12 O2). An entry whose parts are all omitted is not
rendered, like an entry left with no parts.

**W6.4 Numbers and views.** No edit changes a number. The runner counts from the transcript (A3), not from what it renders: inserted messages are not entries and are never counted, a dropped part keeps its number unused (a gap, unless a `replace` writes a placeholder showing it instead), a replaced part keeps its number, and a cut only hides the oldest numbers. What the model sees may therefore have gaps and start above 1. If a view leaves out the newest number (for example by dropping the newest result to fit the usable window) and the model then writes a lower number, the runner replaces it with the assigned number (T7).

The count skips parts marked `omitted` (W4.12 O2), which the host leaves out independently of any view.

What could mislead the model is a number in bytes the provider writes, such as a summary quoting an old prefix. So the runner checks every view's bytes for tag prefixes (a section sign, one or more ASCII digits, a section sign, anywhere in the text):

- An inserted message's texts may contain none (`tagged_insert`). The provider strips them before it renders the history head.
- A replace value may contain the part's own number (a placeholder needs it) and any number the field's original text already contains, and no other (`foreign_tag`). This needs the original text, so a runner reads each replaced message in full when it checks a view.

**W6.5 `ViewRefusal`:** why a runner refuses a view. An object with `code` and the listed fields. `render_failed` reports a host failure after acceptance, not a refusal at handover.

| `code` | Fields | When |
|---|---|---|
| `bad_checksum` | | The checksum does not match the content. |
| `stale_version` | `version`, `latest` | The version is not greater than the latest view the runner accepted. |
| `bad_since` | | An edit's `since` is 0, greater than the view's version, or claims a version the runner applied while the edit is not in that view unchanged. |
| `unknown_message` | `mid` | An edit names an entry not on the active path. |
| `unknown_part` | `mid`, `part` | |
| `omitted_part` | `mid`, `part` | The edit names a part the host never renders (W4.12 O3). Sent only under W1.4's `compaction-omitted-parts/v1` declaration. |
| `stale_part` | `mid`, `part` | The part's `digest` differs from the edit's `expect`. |
| `bad_field` | `mid`, `part`, `field` | The field does not exist for that kind, the value has the wrong shape, an attachment or delivered index does not exist or repeats, or the part is sealed or provider-executed (PR5). |
| `render_failed` | `mid`, `part`, `field` (all optional) | The host could not render an accepted view while building a request. `mid` and `part` always mean this view version is served minus every replacement of that part; the runner reports this shape only when that is what it serves. Optional `field` names `text`, `output`, `attachments`, `delivered` or `input.<name>`, as for `replace` and `bad_field`, and only narrows the diagnosis. `mid` alone means no view is served and the host knows the message; with none of these fields, no view is served and the host cannot locate the failure. A no-view fallback never reports `mid` with `part`. No message text is included. Sent only in `view_refused`, to providers declaring `compaction-render-failed/v1` (W1.4). |
| `conflict` | `mid`, `part` | Two edits cannot both hold: a drop and a replace of one part, or two replaces of one field. |
| `running_tool` | `mid`, `part` | A tool still running cannot be dropped, replaced or cut. |
| `unknown_anchor` | `mid` | An insert anchors before an entry not on the active path. |
| `duplicate_insert` | `id` | Two inserts share an id. |
| `duplicate_cut` | | More than one cut. |
| `cut_before_move` | `moved_through` | The session was moved in, and the view has no cut or cuts before the entry the move's cut goes through (MV7). `moved_through` is that entry's `mid`. |
| `cut_before_numbers` | `unknown_through` | The view has no cut or cuts before the last `numbers_unknown` entry on the active path (T11). `unknown_through` is that entry's `mid`, so the detail is `{"unknown_through": "<mid>"}`. No capability is needed: W1.5 already forbids resending a view with an unknown refusal code. |
| `cut_before_host_compaction` | `compacted_through` | The host compacted by itself, and the view has no cut or cuts before the newest message that the host's summary replaces (M3). `compacted_through` is that message's `mid`. No capability is needed, as for `cut_before_numbers`. |
| `edit_before_cut` | `index`, `mid` | A drop or replace of an entry, or an insert at `Before(mid)`, names an entry at or before the view's own cut's `through`, so the cut leaves it nothing to apply to. `index` is the zero-based position in `edits` of the first such edit; `mid` is the entry it names. An insert at `Start` names no entry and is never refused this way: it is the summary every cut view carries. An insert at `Before` the first entry after `through` is also kept. No capability is needed: W1.5 already forbids resending a view refused with an unknown code, and 0.4.1+ decoders keep an unknown code as `ViewRefusal::Unknown`. |
| `tagged_insert` | `id` | An inserted message's text contains a tag prefix (W6.4). |
| `foreign_tag` | `mid`, `part`, `field`, `tag` | A replace value contains a tag prefix the part neither owns nor already contained (W6.4). |
| `rule` | `rule`, and its fields | The view breaks a provider rule: `{"rule": "signed_part_invalid", "mid", "part"}` (PR2), or `{"rule": "final_turn_removed", "index"}` (PR6), where `index` is the zero-based position in `edits` of the edit after which nothing that must stay of the final turn is left. |
| `unsupported_edit` | `index` | The edit at this zero-based position of `edits` has an `op`, an insert `at` or an inserted message `role` the runner does not know (W1.5), or carries images the runner cannot apply (below). |

An insert with images is refused as `unsupported_edit` when its role is not `user`, any image's `media_type` is not `image/png`, or any image's `data` is not valid standard padded base64. Each case carries the same detail: `index` names the insert's zero-based position in `edits`; no image-specific detail field is added. The runner checks the standard base64 alphabet, length, padding placement and zero padding bits; inspecting PNG contents is not required by this contract. A conforming runner performs these checks before applying the view. This wire crate preserves the strings without decoding or validating them; image checks and image entries in the render plan are the view library's (W6.3), which adds them in a release after this one.

**W6.6 After a revert.** When the message an applied view's cut runs through
is gone from the session's active path after an undo or revert, the runner
drops that view and its window. It does not skip the cut and render the
remaining view.
In its next notice it reports `view_refused` with that view's `version` and
`refusal: {"code": "unknown_message", "mid": "<cut's message>"}`, and
`transcript_changed` with `from_ordinal` set to the ordinal of the newest
message the change kept. The notice's `newest` is that retained message; if
none remains, `from_ordinal` is 1 and `newest` is absent (W5.2).
`applied_view` is absent because no view applies. The provider can then answer
with a new view.

Until the provider's next view arrives, a session whose history is past its
host's own compaction marker, or a moved-in session (MV2, MV6), takes no step:
the runner ends the run `error` with `provider_code: compaction_unavailable`
before any model call. Any other session renders unreduced.

If the cut's message remains on the active path, or the applied view has no
cut, the runner keeps rendering with the edits whose messages still exist
until a newer view arrives (the view library's `view::edits_for_transcript`):
drops, replaces and inserts naming a removed entry are skipped, and inserts
at the start stay. This filtering never substitutes for dropping a view whose
cut's message is gone.

**W6.6a After a host rendering failure.** Passing the handover and step-boundary
checks does not guarantee that the host can apply the plan to its stored
messages. At the first failing step for an accepted view version, the runner
chooses its rendering fallback once. If the failure identifies a `replace` by
`mid` and `part`, it skips every `replace` of that part and applies the rest of
the view, just as W6.6 skips non-cut edits that no longer apply. The part is
the skip unit, including all its field replacements: `field` narrows the
diagnosis, never the skip. In particular, `output` and `attachments` are not
retried or skipped independently. Only `replace` edits may be skipped by this
rule. If this one-skip candidate still cannot be rendered or fails a provider rule,
choose the no-view fallback at that same first failing step, rather than
trying further skips. Decide which fallback will be served before reporting:
send one report at this first failing step, with the shape of the fallback
actually served, not a report for a one-skip candidate that was not served.

If the failure names no replaceable part (`mid` alone or no location), the
runner renders with no view, under the existing session, move and size rules.
A failure of a `drop`, `cut` or `insert` also takes this no-view fallback, not
an independently skipped edit. A `part` requires `mid`, and `field` requires
both; send one of the three shapes in W6.5, not a partial locator.

Skipping the replaces of a part only shows that stored original part. It
cannot remove a protected final part (PR6), replace a sealed part (PR5), or
restore a signed part the view dropped (PR2). In a valid view, removing these
replacements cannot introduce an earlier edit before a kept signed part.
Skipping a `drop` is not generally safe: it can restore a signed part with an
edited prefix, or leave the omitted signed parts in a forbidden middle run
(PR2). Skipping a `cut` can likewise restore invalidated signed parts and can
expose history the move's cut must hide (MV7). Skipping an `insert` does not
remove PR6's protected stored parts, but it can remove the history head while
retaining its companion cut, including the head required by MV1. These edits
are therefore not eligible. The runner still plans and checks the fallback
with the session's rules, including PR2 and W6.1's stripping permission;
fallback never authorizes an invalid request.

The version's fallback record only moves forward: no skip, then a one-part
skip, then no view; it may move directly from no skip to no view. If a later
step cannot render the recorded one-part skip or it fails a provider rule,
move to no view at that step, rather than trying another skip. Once a version
has reached no view, never go back to serving that version as a view. Do not
retry the failing edit or accumulate different skips on later steps:
unchanged transcript and request inputs must render the same bytes on every
step. The runner stores the skipped part (or the no-view decision) durably
with the applied view before sending a fallback request, so a restart uses
the same record. Keep the accepted view, version, checksum and edit `since`
values unchanged; the fallback is separate runner state, not a rewritten
view. Reverts still use W6.6 in addition to this recorded skip: if the cut's
message is gone, the runner drops the view and its window instead.

The runner reports `view_refused` with `render_failed` in its next notice,
once per fallback state the version serves, at most twice per version, never
once per step, and only when the provider declares
`compaction-render-failed/v1`. Whenever no view is served, report `mid` alone
when the message is known, or no location when it is not; never report `mid`
with `part` (W6.5). A version that reported a one-part skip and later moves to
no view records exactly one more report at that step for its next notice,
in this message-only or unlocated shape. There is no third report. The runner
durably records each report with its fallback state so restarting does not
repeat it. The provider can then rebuild the view. A non-declaring provider
receives no such report, but gets exactly the same fallback rendering.

**W6.7 Rendering and size.** The runner renders each inserted image as an image part after the message's texts, in array order and in its host's own form. Like inserted texts, images get no tag number. A provider sends no view over 3 MiB (3,145,728 bytes) of JSON (V5); image fields, including their base64 data, count toward that limit.

## W7. Checksums

Every checksum is the lowercase hex SHA-256 of the value's RFC 8785 (JCS) serialization, computed with llm-runner's shared `content_digest` function, never a separate implementation. A runner written in JavaScript computes it through the view library's WebAssembly build, which runs that same function. Absent optional fields and the empty arrays named in W1.6 are left out, so they never enter a checksum. Floats occur (a tool's `input` is any JSON), and JCS fixes their form.

| Checksum | Over |
|---|---|
| Part `digest` | The part's object in full form without `id`, `tag`, `omitted`, `digest` and `tokens`. |
| Entry `digest` | `{"role", "notice", "parts"}`, with each part in full form including its `id`, `tag` and `digest`, but without its `omitted` or `tokens`. |
| View `checksum` | `{"version", "edits", "built_through"?, "new_signed"?}`, including inserted images and their base64 data. Absent optional members never enter it; present `new_signed` values enter it even when unknown. Empty `images` arrays hash as absent (W1.6). |

Entry timing metadata (`written_at` and `completed_at`) enters none of these checksums.

`omitted` needs no place in any checksum projection: a part is either handed
over omitted, or becomes omitted only together with a change of its own
state, which its digest covers (O5), and the entry checksum then moves with
the recounted tags as well.

Entry `speaks_for`, including its optional `name`, is outside every checksum,
including the entry digest. It is frozen write-time attribution, like
`completed_at`, not content or a view edit. A runner may fill it for entries
already stored with the mark, without changing any digest, moving the transcript
version, or rewriting an applied view. This backfill is not a transcript change
and does not by itself require a notice; later reads and otherwise-triggered
notices include it only under W1.4's provider declaration.

Entry `host_parts`, including each optional `host_code`, is also outside every
W7 checksum and every part's `body_digest`. First serving known host-part facts
on an already stored entry changes no digest, transcript version or applied
view and is not a transcript change. It needs no notice by itself. Later reads
and otherwise-triggered notices include the facts only under W1.4's
`compaction-host-parts/v1` declaration. Stored and model-bound bytes do not
change; these facts describe authorship, not a content edit.

Entry `host_frames` and `host_frame` are outside every W7 checksum and every
part's `body_digest` in the same way, and are included only under W1.4's
`compaction-host-frame/v2` and `/v1` declarations.

Entry `numbers_unknown` is likewise outside every W7 checksum and every
part's `body_digest`. The entry digest is computed over the parts as served,
without `tag` in an unknown-number stretch: W7's formula does not change,
because absent fields never enter a checksum. Part digests never include
`tag`. Adopting the durable range under T10 is not a transcript change and
requires no notice, even though removing previously served tags changes entry
digests; a stretch can exceed any notice's budget. A provider declaring
`compaction-numbers-unknown/v1` MUST recognize a marked entry as the same entry
it stored when its `role`, `notice` and parts' `digest`s are unchanged, and
MUST NOT treat that entry as reverted or edited. Cursor comparison stays as
defined in W3.6: a changed entry digest still makes the provider reread.

`notice.keep` enters the entry digest only when true. False is normalized to
absent before hashing, so every entry predating the field keeps its digest.
Deploy runners and providers that decode `keep` before core sends it; core sends
it only to runners declaring llm-runner's `notice_keep` group.
Count metadata (`tokens`, including each `delivered` item's count, assistant-entry `reasoning_tokens`, condition `system_tokens`, `tools_tokens` and `notes_tokens`), `token_family` and `token_family_exact` also enter none of these checksums. `tokens` is reserved in the Part envelope even for unknown kinds; the remaining unknown-kind payload is preserved under W1.5. Opaque payload fields with the same names are content, not count metadata, and remain in checksums.

# Open points

3. MV4 needs, per host, the standalone reader’s counting as the map’s old side: OpenCode 1 counts raw session messages; OpenCode 2 counts raw message types by `seq`; Pi folds tool-result runs into one ordinal, while extension messages, branch summaries and compactions take none. The move reuses those readers’ rules exactly.
5. Gemini’s rule for thought signatures (which parts keep them, within which turn, and what an edit before them does) is unmeasured. Until a live check, a Gemini runner declares `signed_parts: none`, and the provider never replaces a signed part (PR5).
7. Whether models have stopped writing tag numbers as delimiters is unmeasured; W4.6 keeps the cleaning either way.
8. OpenCode 2’s row types: a runner must confirm against `to-llm-message.ts` on 2.0.26 and 2.2.3 which of `agent-switched`, `model-switched`, `idle` and background-shell rows the model sees; each one it renders is an entry.
9. MV6 needs the importer to return a source-to-target message map when the target runner adopts this contract.
