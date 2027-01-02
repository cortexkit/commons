# `tool-provider/v1` — role contract

Stability: **alpha**. This document is the role definition; the Rust types in
this crate are its wire shapes, and `test-vectors/tool-provider-v1/` inside
this crate holds the shared vectors. The `cortexkit-role-tool-provider-conformance`
crate is its suite. Every item below is **pinned**: a provider must do it, and a
consumer may rely on it. Nothing in this revision is open.

A tool provider is any module that serves tool definitions and executes calls
to them. Nothing here names a particular implementation.

## 1. Role identity and addressing

- A provider lists `tool-provider/v1` in its manifest's `capabilities.provides`
  (`PROVIDES`). Tool capability tags in general never go in the manifest.
  The optional module capabilities below are also allowed in the manifest:
  `tool-views/v1` promises `tool.views`; `call-yield/v1` promises `tool.yield`.
  The distinct catalog tag `call.yield/v1` says which tools can hand back;
  both the provider capability and the tool tag are required.
  `stop-session/v1` promises `tool.stop_session` (§5.1); it has no tool tag.
  `session-notices/v1` (`SESSION_NOTICES_V1`) promises the session notice rules
  in §2.2; it is a provider capability, not a per-tool tag.
- Required ops: `role.describe` and `tool.catalog` (`REQUIRED_OPS`). A
  provider that can hold a call past its own reply also serves
  `tool.withdraw`. A provider that settles calls later also serves
  `late_results` and `late_results.ack`.
- Every role op is a named request on the provider's tool route,
  `{name: <op>, arguments: {...}}`, exactly like a tool call. Role ops are
  never model tools: no catalog lists them.
- A consumer refuses a module whose `role.describe` lacks a required op, by
  name, before routing anything to it.

### 1.1 Route identity: declared role and one bind identity per session

A module can serve this role and other surfaces, such as a management API, to
the same callers. A route's declared role tells the provider which routes the
consumer declared for this role. Once every consumer that sends this role's
requests to a provider declares it (see Rollout), an undeclared route is one
that shouldn't carry them. This section governs only this role's requests and
tool calls, and the module's other surfaces keep their own rules. The one
exception is the bind-identity rule below, which also covers the consumer's
other session-bound routes to the same module.

- [pinned] A consumer that sends tool calls, `user_command.invoke`,
  `tool.withdraw`, `tool.yield`, `late_results` or `late_results.ack` on a route declares
  `{"tool-provider": "v1"}` in that route's role versions when it opens the
  route. The daemon forwards them on the provider's bind
  (`RouteBindRequest.role_versions`). A consumer should declare it on every
  route it uses for this role, including routes that only fetch the catalog.
  The declaration is the consumer's word, not a privilege: it grants nothing
  and the provider still applies every other admission rule.
  `route_declares_v1` reads it from a bind.
- [pinned] The declaration never gates the read-only `role.describe`,
  `tool.catalog` and `tool.views`: a provider doesn't refuse them for lack of
  it (`op_allowed_without_role`). That says nothing about whether a provider
  serves the optional `tool.views` (§2.1).
- [pinned] Any other request of this role, or a tool call, on a route whose
  bind didn't declare `tool-provider/v1` may be refused with
  `tool_role_not_declared` (`errors::tool_role_not_declared`), subject to the
  rollout rule below. A bind that declares a different version of this role,
  such as `v2`, didn't declare `v1` and gets the same refusal. The detail is
  `{role: "tool-provider", declared}`, where `declared` is the version the
  bind declared for this role (`"v2"` in that example), or null when it
  declared none. The refusal is terminal for that request: the caller opens a
  route that declares the role and sends again.
- [pinned] Rollout: while any consumer still sends this role's requests or
  tool calls to a provider on undeclared routes, the provider keeps accepting
  them and doesn't use the refusal. Once every consumer that sends them
  declares the role, the refusal becomes available to the provider; it is an
  option, never a duty. Which consumers those are is the provider's own
  knowledge; the helpers here don't track it. A consumer never relies on an
  undeclared route being accepted.
- [pinned] One bind identity per session per provider: a consumer that opens
  more than one route to the same provider module on behalf of one session,
  for example its tool route and a compaction or hook route, binds all of
  them with the same `harness` and `session`, whatever role each route
  declares. This binds the consumer of this role, for a session it serves
  through this role: its other session-bound routes to the same module follow
  the same pair, and each of those roles' contracts says the same from its
  side. It never binds a different
  session under that pair. A provider may therefore treat routes from one
  consumer that bind the same pair as the same session. The pair is unique
  only within one consumer, so a provider keys session state by the route's
  attested principal together with the pair. Routes bound under different
  pairs read as different sessions, so a consumer that splits one session
  across two pairs makes it look like two. Routes to different modules may use
  different identities.

`tool.stop_session` acts only on work under the requesting route's own
`(attested principal, harness, session)` key: a different principal with the
same pair can never stop or list that work.

## 2. `role.describe`

- The answer is `{majors: [{version, ops, stability}], implementation_version,
  capabilities?, tool_capabilities?}` (`RoleDescribe`). `majors` lists every
  major of the role the module serves, each with its own `ops` and `stability`; `version` is
  spelled as in the manifest, for example `tool-provider/v1`. The caller picks
  the highest major it understands for a new session.
- Decoded leniently: unknown fields, role majors, ops and module capabilities
  are ignored. The `tool-provider/v1` major and its required ops are checked
  strictly.
  `capabilities` may be omitted. `stability` is `alpha`, `beta` or `stable`;
  an unknown level decodes.
- The answer describes the implementation, never the tools: it carries no
  tool list. It depends only on the module build, so a consumer may cache it
  for as long as it talks to the same module incarnation; two answers from one
  incarnation are identical.
- Any provider may publish `tool_capabilities` so consumers can find
  providers by tag. It is an index, not a tool list: the nonempty union of
  capability tags on the provider's catalog tools, sorted bytewise and without
  duplicates. Every tag passes `check_capability_tag`. Session-level
  capabilities travel in the catalog answer.

### 2.1 Optional display views

A provider declares `tool-views/v1` (`TOOL_VIEWS_CAPABILITY`) when it serves
`tool.views` (`ops::TOOL_VIEWS`), and lists that operation in `role.describe`.
It declares the capability in its manifest's `capabilities.provides` and its
`role.describe.capabilities`. This is opt-in: the required ops and existing
catalog and describe wire shapes are unchanged.

`tool.views` takes `{pins: [pin]}` (`views::ViewsRequest`), at most 64 pins.
Each pin must pass subc-protocol's opaque-field rule: 1–256 printable non-space
ASCII bytes (`0x21`–`0x7e`), compared byte for byte. An invalid request is
`invalid_request {field}`, naming `pins` or `pins[i]`. Empty requests are valid.
Its bare answer is `{views: {<pin>: <ViewManifest> | <NoticeView> | "unknown"}}`,
with exactly the requested keys (repeated pins share one key).

#### Tool views

A known tool view is
`{record_schema: {name, revision, fields}, reads: [{op, ...}], template, tool?, half_of?, summary?}`.
`revision` is a u64 integer. `fields` declares provider extension fields only,
using the kinds in [`tool-display/v1`](../cortexkit-role-tool-display/CONTRACT.md).
Standard display fields retain their fixed validators. `reads` declares the
provider operations the display server may call for a call's page (tool-display
§7); they aren't offered to the model as tools. A read is `{op, name?, ids?,
...}` (`views::ViewRead`):

- `op` is the provider operation, never a model tool.
- `name` names the read for the page template: a code
  (`^[a-z][a-z0-9_]{0,63}$`), unique within the view.
- `ids: {from, field}` says where the display server takes the ids it sends:
  `from` is `input`, `record`, `completion` or `detail`, and `field` is a
  dotted path in that object to a string or a list of 1–50 strings. The
  display server takes the ids from the call, never from an app.
- Other members are the provider's own and are passed through unchanged.

A read with `name` must also carry `ids`, and the reverse; a read with
neither keeps its provider-defined shape. The request and reply of a read are
in tool-display §7. `template` is opaque JSON that only the app server
interprets; neither contract defines a template format, and this crate never
interprets it. An unsupported pin is the string `"unknown"`, not a guessed view.

`tool` (`views::ViewTool`) is `{name, input_schema, semantics}` for `tp1` and
`{name, input_schema, version}` for `tp2`, with the same member types as
`CatalogTool`. A provider sends it for every pin it serves, and MUST send it for
`tp2` and for any pin no longer in its current `tool.catalog`. A pin fixes
the name, structural input schema and legacy `semantics` or major. A change
to the pinned tool definition under that pin is limited to `description`
text and requires a higher `template_revision`. For `tp2`, `version` reports
the version current when that revision was served. Minor and patch are
metadata, not part of the pinned definition: they may advance with a higher
`template_revision` alongside a description change or record-schema growth.
Readers use them for display and logs only, never to admit or join.
`ViewTool::schema_pin` computes the pin from `name`, the structural
`schema_digest(input_schema)` and `semantics` or the major of `version`
(§4), without trusting a separately supplied digest. `ViewManifest::check_pin` returns whether `tool`
is present and recomputes to the requested pin. It errors when the schema
can't be canonicalized, the pin can't be encoded, or the pin differs. It
checks only that binding, not whether `input_schema` is a valid argument
schema. A failed check is `unknown` for joining, never a fallback to the
catalog check (tool-display §6). Older providers may omit `tool`; an absent
member emits no bytes, preserving existing views.

`half_of` is `{kind, family?}` (`views::ViewHalfOf`). It tells the app to show
or hide this tool row together with the named wake record for the same event.
The display server passes the marker from the accepted view through to apps
unchanged. An absent marker is omitted from the answer and means an ordinary row.
Writers use the wake kinds from [tool-display §8](../cortexkit-role-tool-display/CONTRACT.md#8-wake-records):
`peer_message`, `room_post`, `worker_question`, `work_result`, `sidekick_answer`,
`approval_card`, `ask_answer` and `notice`. Writers require `family` for `notice`
and omit it for all other kinds. When present, `family` follows the opaque-field
rule for pins above. `ViewsReply::validate_writer_for` checks these writer rules.
On the wire `kind` is an open string: `ViewsReply::validate_for` requires an
opaque family for `notice` and checks any family present, but preserves unknown
kinds; apps treat those rows as ordinary. A provider that adds or changes
`half_of` on an existing view bumps that view's `template_revision` so display
servers replace the cached copy under the refetch rules below.

#### Summary words

A known view may carry `summary` (`views::Summary`): the words the apps use
for a call of this tool when they shut a stretch of work to one line ("Read 3
files, Ran 12 commands") and for the line that says what a running call does
now ("Reading display.rs"). The provider supplies the words and names the
facts; how a phrase is formed from them is the apps' rule.

- `summary` is a list of 1–32 cases. The apps use the first case whose `when`
  holds, and a case without `when` always holds. A call that no case holds
  for has no words from its provider.
- A case is `{when?, verb, now, one?, many?, same?, kind?, what?}`:
  - `when: {field, is}` holds when the call's record field `field` equals
    `is`, or one of its values when `is` is a list of 1–16 values. Each value
    is valid for the field's kind (tool-display §3.1). For a field that holds
    a list, `when` holds when any of its values matches.
  - `verb` is what was done, in the past tense, as it starts the phrase
    ("Read"). `now` is the same words for a call that still runs, in the
    present tense ("Reading"). Every case has both: the apps can't derive one
    from the other.
  - `one` and `many` name the thing acted on ("file", "files"). A case has
    both or neither; with neither, the phrase is the verb alone ("Updated the
    board").
  - `same` names the record field that identifies the thing. Calls with the
    same value there count once, and a list counts each of its values once.
    Without `same`, each call counts once, and so does a call whose record
    has no value in that field yet.
  - `kind` is the kind of work the call counts as: `command`, `edit`, `read`,
    `worker`, `message` (a message the agent sends another agent),
    `housekeeping` or `other`, and `other` when absent. These are the call
    kinds of the apps' approved level table. It is on the
    case, not the view, because one tool can do work of two kinds. A provider
    sends only these seven. Readers keep an unknown kind as a string and treat
    it as `other`.
  - `what: {field, form?}` names the record field that says what the running
    call acts on, in words a person can read. `form` is `file_name` (only the
    part of the value after its last `/`) or `text` (the value as written),
    and `text` when absent. `file_name` requires a `project_path` field. For a
    list the apps show its first value and how many others there are; with no
    value yet, they show the words alone.
- `verb`, `now`, `one` and `many` are 1–40 Unicode scalar values each, with no
  control character (`char::is_control`) and no format character (Unicode
  general category Cf).
- `when.field`, `same` and `what.field` name an extension field declared in
  `record_schema.fields`: not a standard field and not a completion-only field.
  `what.field` has a text kind (`code`, `id`, `agent_id`, `project_path`,
  `web_origin`, `app_id` or `label`). `when.field` never names a `label`
  field: words are not a condition. Only these declared fields are checked and never
  shortened, which a call's input isn't once it reaches an app. A provider
  that needs another field adds it to the record schema first, by schema
  growth.
- A running call is counted from its start record (tool-display §3.2). A
  provider whose cases should hold while a call runs writes those fields in
  the start record; the record written after the reply carries them too.
- `Summary::validate_for(&RecordSchema)` checks all of the above. A provider
  never serves a view whose summary fails it. A display server that receives
  one keeps the view without `summary`.
- The words belong to a view revision. A provider changes `summary` only with
  a higher `template_revision`, like the template, so a call keeps the words
  its pin had and new words never mint a new pin. A reader that doesn't know
  the member ignores it.

A known view may also carry `template_revision`, a u64 that defaults to 0 and
is omitted when 0. Under a pin, `record_schema` may only grow, with a higher
`template_revision`: its name stays the same, its revision increases, every
existing field stays in the same declaration map with the same kind, and it
adds optional fields. `reads` may only grow the same way: with a higher
`template_revision`, every kept read stays first, unchanged and in the same
order, and new reads follow. A provider never removes or changes a read it
served under a pin, because the reads bound which operations the display
server may call for that pin's calls. `template` may
change, but only together with a higher `template_revision`, and one revision
always carries one template. A template fix can therefore reach rows recorded
earlier under that pin without minting a new pin, once the display server
fetches and accepts the revised view. The refetch rules are below; this
contract sets no deadline for a revision to reach existing rows.

A provider that has ever served a view for a pin MUST keep serving a view for
it, subject to the growth rules, for as long as it declares
`tool-views/v1`, even after the tool's definition changes. It answers
`"unknown"` only for a pin it never served. A change to a tool's name, schema
digest or pinned `semantics` or major mints a new pin (§4); it never retires the old pin's
view. The pinned `tool` lets the display server first fetch and check an old
pin even after the tool has left the writer's current catalog (tool-display
§6). One way to meet this obligation is a committed table of every
view the provider has shipped, with a test that fails if an entry is removed,
its schema changes other than by growth, or its reads change other than by
growth.

The display server (tool-display §6) keeps each view with the writer's
`module_version` from its `catalog.list` entry and, when the entry also carries
the writer's declared build (`provenance.git_sha`), with that build too. Older
daemons omit the build, and then only the version is compared. The display
server fetches the view again when either changes. It may also fetch a kept
view again under its own policy: after an age it chooses, or when the view
fails the server's own template validation. That validation is separate from
the pin check, whose accepted result and input schema the server keeps. If a writer keeps
one `module_version` across builds and its catalog entry carries no build, only
that optional policy refreshes a kept view. A cached `"unknown"` answer is
checked again when the version or build changes, and may be retried after an
age the server chooses. The display server checks a freshly fetched view's pin
binding before comparing it with the kept view using
`ViewManifest::compare_with_kept`. An older view may gain a checked `tool`
without changing revision. A higher `template_revision` replaces the kept
view only with every kept read kept (first, unchanged, in order), a tool
definition that still matches the pin, and an unchanged or grown record
schema. The same revision cannot change the template, tool definition, record
schema, reads or `summary`. A stale or conflicting view
is ignored, keeping the kept one; after a rollback this keeps the larger
record schema. View decoders on
tool-provider 0.14.1, the first release with views, ignore
`template_revision` when decoding and don't compare revisions, so a display
server adopts 0.14.2, and this comparison, before any provider sends a
nonzero revision.

A tool provider discovers display storage by `tool-display/v1`, never by
module name; it writes records only when exactly one live module declares
that capability, otherwise writing nothing without failing the call. This
capability is independent of the `app-server/v1` reader capability.
A tool provider writes a call's record, detail and completion only after its
handler has produced the call's reply (a held reply included); a start record
and live output are written while the call runs (tool-display §3.2, §4.1).
Every display write is asynchronous and off the call's path:
it never waits for the write, never delays the call or its reply for it, and
never fails a call because of it. Starting the write once the handler returns
the reply is enough (tool-display §7). It writes
only for calls carrying `call_key` (or `origin.call_key` for a relayed call).
Retries are allowed, never required, and resend the first canonical body bytes
exactly. The provider admits its views' declared reads only from the display
server, as tool-display §7 says. The full identity, field, limit,
idempotency and join requirements are in
[`tool-display/v1`](../cortexkit-role-tool-display/CONTRACT.md).

#### Notice views

A module may serve views for its own notice records alongside its tool views.
The pin is `nv1:<writer module id>:<name>:<version>`, where `name` matches
`[a-z0-9_]{1,64}` and `version` is decimal from 1 through 9007199254740991
(2^53 − 1), with no sign or leading zeroes. The display server
builds the pin from the daemon-attested sender of the record, never from a
claimed sender in the record. It accepts and serves a notice view only from
the writer named by its key. Apps treat the pin as opaque.

The entry is `{notice: {name, version, data_schema}, template: {row, page},
template_revision}`. `notice.name` and `notice.version` match the pin, and
`data_schema` uses the same JSON Schema subset as tool input schemas. A change
to the shape of the notice data requires a new version. As for tool views, the
writer puts the one-pin `tool.views` reply in its `<module>.views` bus bucket:
`{"views": {"nv1:…": <entry>}}`, under the lowercase hex encoding of the
pin's UTF-8 bytes. The bucket value is the whole reply, not the bare entry.

`views::NoticeView` models the entry. `ViewsReply::validate_for` checks its
name and version against the pin and checks that the schema is flat.
`NoticeView::check_pin` also checks the attested publisher, regardless of
whether the entry came from `tool.views` or a bucket reply. The display server
checks the full schema subset and the templates before serving them; this crate
does not interpret templates.

The notice template uses the existing `tool_row` and `tool_page` profiles.
`input` is the record's `data` typed by `data_schema`. The fixed `view` context
is:

```json
{
  "call": {
    "phase": "answered",
    "startedAtMs": null,
    "finishedAtMs": null,
    "isError": null,
    "outputBytes": null,
    "unanswered": null
  },
  "record": null,
  "completion": null
}
```

On a page `view` also has `detail: null` and `output: null`. There is no call;
the templates read only `input`. The row needs no `Slot` (a space reserved for
later display data): its height follows from `input` and width, both known
before insertion. The app draws the card's frame around the template. A
missing record or view, a refused view, or a template that fails evaluation
falls back to the existing folded notice (see
[tool-display §10](../cortexkit-role-tool-display/CONTRACT.md#10-notice-records)).

### 2.2. Session notices: `session-notices/v1`

A provider may declare `session-notices/v1` (`SESSION_NOTICES_V1`) in its
manifest's `capabilities.provides`, beside `call-yield/v1`, with the same
exception to the rule that tool capability tags do not belong in manifests.
It also reports the token in `role.describe.capabilities`. This is a provider
capability, not a per-tool catalog tag; routing's tool-tag list is unchanged.

The provider's notices about work started by the calls of a session it serves
may enter that session as the provider's own sender, marked `notice: true`.
Delivery is either through the provider's own `session.send` to the runner,
or through the runner turning the provider's frames on that tool route into
such a send, as that provider. The same rules apply either way:

- Only a completion may start a run. Completions are the end of work that
  session's own calls started, or a handed-back call's result.
- Status updates, progress and reminders only ride a tool result or are
  steered into a running turn, and never start one.
- The provider sends nothing else there, and never as the person.

A consumer that composes a plan adds the plan sender
`{"module": <provider id>, "idle_start": true}` for each tool provider with a
tool item in that plan that declares the token, with `interrupt` left false.
In the runner contract's plan sender, every named sender may already use the
`tool_result`, `steer` and `queue` delivery modes; `idle_start` adds starting
a run. A provider without the token gets no sender.

For a runner that declares the `delivery_order` describe group (runner contract
§9.7), the composer may also request `notice_templates: true` on that provider's
ordinary `tool.catalog` call (§3). The returned templates belong to the requested
catalog preset. They are exactly the runner's `delivery_order::Template`
objects, `{id, text, slots}`, with only its typed slots and no free-text slot.
They enable `turn_system` / `turn_system_cleared` delivery; these modes accept
only plan templates, never arbitrary system text supplied by a send.

The composer validates the complete list using the runner's `delivery_order`
rules, including placeholders, slot types and template digests. If any template
is invalid, it copies none of that provider's templates, never a partial set.
It copies a valid list into that provider's plan sender entry,
`senders[<module>].templates`, only when the runner declares `delivery_order`
and the daemon-stamped principal of the provider's route is its reserved id,
`reserved:<module id>`. The daemon grants that principal only to a module that
proved its launch nonce (the daemon's public `subconscious/docs/principal.md`
describes principals). For any other principal, including `direct`, the composer
copies none. The sender keeps its non-system modes when templates are omitted.
Template text reaches the model at system authority, which is why the composer
must check the route's daemon-stamped principal rather than trust a provider id
in catalog data.

**Readers first:** consumers accept the token before providers declare it.
The provider conformance kit checks the declared token's `role.describe`
shape and catalog template opt-in, omission, refusal and provider bounds only.
Slot rules, notice behavior and plan composition are runner and composer
responsibilities, not behaviors checked by this provider kit.

## 3. `tool.catalog`

- [pinned] A tool entry may carry `read_only: true`. Absence means not
  read-only; `false` is never sent (omit it). Catalog tool readers decode
  leniently, ignoring unknown members, so emitting the mark requires no
  catalog-request opt-in. This is independent of `notice_templates`.
  A provider marks a tool only in a build that honours `fork_id` on calls to
  it under §4. The mark is the gate: older call readers ignore `fork_id`, so
  merely adding the marker to a call proves nothing. The mark is frozen with
  the tools and covered by the catalog's content digest.

- [pinned] A tool entry may carry `remote: true`: the provider serves this tool
  to callers on other computers, through the federation module's
  `fed:<fingerprint>:<module>` re-export, with the same name and input schema.
  Absence means local only; `false` is never sent (omit it). Catalog readers
  decode leniently, so emitting the mark needs no request opt-in. A provider
  marks only tools its remote path actually serves on every computer that
  shares it; a tool that runs remotely only on some targets stays unmarked.
  The mark is what lets a runner offer the tool's routing argument (llm-runner
  §9.25); it grants nothing on the serving computer, which keeps its own
  sharing and consent checks. Frozen with the tools and covered by the
  catalog's content digest.

- [pinned] A tool may declare `reference_slots: [{name, kind}]`: at most
  eight distinct, non-empty literal top-level argument names. Names are not
  paths. `kind` is `token` or `source:<dialect>` with a non-empty dialect.
  Providers refuse an oversized list naming `reference_slots`, an empty or
  duplicate name naming `reference_slots[].name`, and a malformed kind naming
  `reference_slots[].kind` (`catalog::check_reference_slots`). The latter two
  identify the offending name. Omit an empty list; catalogs without slots keep
  their bytes and digest. `show_ui`-style declarations are `data: token` and
  `program: source:rich-ui/1`; the declarations do not authorize scanning until
  the runner's frozen plan opts the provider into output references.

- Request: `{params, preset?, composition?, system_text?, notice_templates?, facts?, digest_only?}`
  (`CatalogRequest`).
  - `params` is the plan item's params, and every key in it is per-provider:
    a provider accepts only the keys it documents, and refuses any other key
    or value, never guessing. A consumer sends a provider only the params of
    that provider's own plan item, never another provider's. `behavior`,
    `scope`, `tool_descs`, `exclude` and `model` are conventional names a
    provider reuses when it supports that axis, so the same idea is spelled
    the same way across providers; none is required of every provider.
    - `params.model` is exactly `{provider, model}`, two non-empty strings
      spelled as in a routing route reference, without its `variant`. It
      names the model this plan item's catalog is built for. A provider
      whose tool set varies by model documents it and serves the set for
      that model, for example a different edit tool for one model family;
      how it treats a model it doesn't recognise is its own documented rule.
      A provider accepts it by advertising `tool-catalog-model/v1`
      (`CATALOG_MODEL`) in `role.describe` capabilities. A consumer sends it
      only to a provider advertising that token. A malformed model selector is
      refused as `invalid_request`
      with `detail.field: "params.model"` (`catalog::check_model_param`). Its
      acceptance and refusal forms are pinned by
      `test-vectors/tool-provider-v1/catalog-model.json`.
    - A plan composer that sends `params.model` fills it from the session's
      next-run model selection (`plan.model` in the runner contract) and
      updates it whenever that selection changes. The item's params then
      change, and a runner fetches the item again at its next refresh.
      Under the runner contract a plan's tools are frozen per run, so a
      send that names a different model for one run keeps the plan's tools.
    - [pinned] `params.tools` narrows the catalog to named tools. It is a
      non-empty array of distinct, non-empty strings, each the name of a tool
      exactly as this provider serves it in the catalog reply (the host-facing
      name, never a prefixed form). Unless `params.direct` narrows it further,
      the reply holds exactly the named tools in the provider's own order;
      the order of the list means nothing. `params.tools` only removes tools:
      the set it selects from is the one the same request
      without `params.tools` would answer, with its `preset` and every other
      param (such as `model` or `exclude`) applied first.
      - Refusals are `invalid_request`, never a guess:
        `detail.field: "params.tools"` when the value is not an array or is
        empty, and `detail.field: "params.tools[<i>]"`, with `<i>` the
        zero-based index, for an element that is not a string, is empty,
        repeats an earlier element, or names a tool that request would not
        serve. The first offending element is the one named. A request with
        `params.tools_missing: "omit"` (below) leaves an unserved name out
        instead of refusing it; every other refusal here stays. Shape checks are
        `catalog::check_tools_param`; selection is `catalog::select_tools`.
        `test-vectors/tool-provider-v1/catalog-tools.json` pins the
        acceptance and refusal forms.
      - A provider accepts it by advertising `tool-catalog-tools/v1`
        (`CATALOG_TOOLS`) in `role.describe` capabilities, and a consumer
        sends it only to a provider advertising that token, as with
        `params.model`. A provider without the token refuses the key as
        undocumented, by the rule above.
      - Everything the reply says about its tools follows the narrowed set:
        the content digest covers only the served tools, and a `system_text`
        answered in the same request describes and names only them. Text
        about a tool the reply does not serve would steer the model toward a
        call it cannot make. Each served tool's own entry is unchanged from the
        full answer for the same inputs, including any `params.text_override`,
        so the rule binds the system text, not descriptions.
        `params.direct` below is the exception: it separates
        tools the model calls directly from tools a program can call.
      - A plan composer that wants part of a provider's tools puts the list
        in that plan item's `params`, like any other per-provider param. A
        change to the list changes the item's params, so a runner fetches the
        item again at its next refresh.
    - [pinned] `params.tools_missing` says what to do with a name in
      `params.tools` that the request would not serve: a tool that was
      renamed or removed, or a plugin tool the agent no longer has. Its only
      value is the string `"omit"`. Without the key, such a name is refused
      as above. The rule exists so one stale name in a saved plan costs that
      one tool, not the provider's whole catalog.
      - With `"omit"`, the provider leaves every unserved name out of the
        selection and answers the rest as `params.tools` would. The reply
        gains `omitted`: the left-out names, in the order the request listed
        them. It is present, possibly empty, exactly when the request sent
        `"omit"`, and absent otherwise, so no existing reader sees a new
        member. If every name is unserved, the reply holds no tools and lists
        them all in `omitted`. Shape refusals (a value that is not an array
        or is empty, an element that is not a string, is empty, or repeats an
        earlier element) still refuse as above, as does any value other than
        `"omit"` (`detail.field: "params.tools_missing"`).
      - Everything else follows the served selection: `catalog_digest` and a
        requested `system_text` cover only the served tools, and
        `params.direct` narrows them. A `direct` name that was omitted is
        simply absent from the reply. A name hidden by `params.text_override`
        counts as unserved and is omitted.
      - The key requires `params.tools` in the same request
        (`detail.field: "params.tools_missing"` otherwise). A provider accepts
        it by advertising `tool-catalog-tools-omit/v1` (`CATALOG_TOOLS_OMIT`)
        in `role.describe` capabilities, alongside `tool-catalog-tools/v1`.
        A consumer sends it only to a provider advertising that token. A
        provider without the token refuses the key as undocumented, by the
        rule above.
      - A consumer that sends `"omit"` should report `omitted` names where a
        person can see them, such as its log or plan status, so a stale plan
        is fixed rather than silently narrowed.
      - Selection honouring the key is `catalog::select_tools_omitting`,
        which returns the served tools and the omitted names;
        `catalog::select_tools` keeps refusing as before.
        `test-vectors/tool-provider-v1/catalog-tools.json` pins the
        omit forms beside the refusal forms.
    - [pinned] `params.removed: true` asks for reasons why tools were removed.
      A provider accepts the key by advertising `tool-catalog-removed/v1`
      (`CATALOG_REMOVED`) in `role.describe` capabilities. A consumer sends it
      only to a provider advertising that token. A provider without the token
      refuses the key as undocumented, by the rule above. `false` means the
      same as absence; any other type is refused as `invalid_request` with
      `detail.field: "params.removed"`.
      - A full reply includes `removed: [{name, message}, ...]` only when
        asked and only when nonempty. `name` is spelled exactly as the tool
        was listed. `message` is one line of plain text for a person or agent,
        1 to 300 bytes of UTF-8 with no control character. The provider writes
        the sentence itself and never copies text from a vendor. The list has
        at most 128 entries, most recently removed first, with each name once.
      - A name still served in `tools` is never in `removed`. With
        `params.tools`, only names in that array can appear in `removed`.
        With `params.tools_missing: "omit"`, a selected removed name appears
        in both `omitted` and `removed`.
      - The provider lists only tools this caller could have been offered:
        the list does not disclose plugins the caller cannot access. An entry
        never makes a tool callable.
      - `removed` is not part of `catalog_digest` or `generation`. A change
        only to `removed` does not announce a new catalog; a reader keeps the
        list it received with the catalog.
      - A reader treats a non-array `removed` as absent and ignores entries
        after the 128th. It drops malformed or out-of-bounds entries, repeated
        names and entries naming served tools, without invalidating the rest of
        the catalog. `test-vectors/tool-provider-v1/catalog-removed.json` pins
        the request, reply and reader forms.
    - [pinned] `params.direct` is an array of distinct, non-empty strings,
      each a name in `params.tools`. It may be empty, but it requires
      `params.tools` in the same request.
      - Refusals are `invalid_request`: `detail.field: "params.direct"` when
        the value is not an array or `params.tools` is absent, and
        `detail.field: "params.direct[<i>]"`, with `<i>` the zero-based index,
        for an element that is not a string, is empty, repeats an earlier
        element, or names a tool outside `params.tools`. Refuse the first
        offending element. Validation is `catalog::check_direct_param`;
        narrowing the selected tools is `catalog::select_direct`.
        `test-vectors/tool-provider-v1/catalog-direct.json` pins the acceptance
        and refusal forms.
      - A provider accepts it by advertising `tool-catalog-direct/v1`
        (`CATALOG_DIRECT`) in `role.describe` capabilities, and a consumer
        sends it only to a provider advertising that token. A provider without
        the token refuses the key as undocumented, by the rule above.
      - With `direct` present, the reply holds exactly its named tools in the
        provider's own order. An empty `direct` returns no tools; a requested
        `system_text` can still be answered. Only the returned tools are part
        of the tool list covered by `catalog_digest`. The rest of `params.tools`
        shapes the system text only: it may name those tools only as callable
        from codemode, and must never name a tool outside `params.tools`. A
        tool's own entry, description included, is the same whichever other
        tools are selected or direct (`catalog_tools_narrowed` checks it
        against the full answer), so a description may still mention a
        sibling tool by name. A runner offers the model every tool in the reply, so
        codemode-only tools must not be in it; programs reach those tools
        through the codemode provider's own catalog reads. Without `direct`,
        `params.tools` behaves as before.
    - [pinned] `params.text_override` names an operator-configured override.
      The name is a string matching `^[a-z0-9][a-z0-9._-]{0,63}$`. A provider
      chooses by name from the override files listed in its own operator
      settings; it never takes a file path or replacement text from the caller.
      - A provider advertises `tool-catalog-text-override/v1`
        (`CATALOG_TEXT_OVERRIDE`) in `role.describe` capabilities only while
        at least one override is configured. A consumer sends the parameter
        only to a provider advertising that token.
      - Refusals are `invalid_request` with `detail.field: "params.text_override"`.
        `detail.reason` is `unknown_override` if the value is not a string,
        does not match the grammar, names no configured override, or is sent
        without the token advertised. It is `override_invalid` if the named
        override is configured but fails the provider's validation.
        `test-vectors/tool-provider-v1/catalog-text-override.json` pins the
        accepted and unknown-name forms.
      - The override can replace tool descriptions, parameter descriptions,
        and requested system text, and can hide tools. It applies before
        `params.tools` and `params.direct`, so the full answer for selection
        and entry comparison is the overridden answer. A selected name hidden
        by the override gets the existing unknown-name refusal, or is omitted
        under `params.tools_missing: "omit"`. The override
        does not change call admission, which still uses the tool's major
        version.
      - A provider that caches catalog answers includes the override name in
        the cache key. It never serves an answer built with an override to a
        request without it or with a different name.
  - `preset` is the plan item's named variant, defined by the provider. It
    sits beside `params`, not inside it, so it never collides with a
    provider's own axis, and mirrors `system_text`'s `{preset?, params}`.
    Absent means the provider's default variant; an encoder omits the member
    rather than sending `null`. A preset the provider does not define is
    refused as `invalid_request {field: "preset"}`, never guessed, like an
    unknown `params` value (`test-vectors/tool-provider-v1/catalog-requests.json`).
    A caller sends `preset` only to a provider whose preset-less answer lists
    it in `presets` (§4.3).
  - `composition` is the session's composition, carried verbatim as an opaque
    JSON object. Providers never interpret it beyond resolving their own text
    against it. Absent on a preflight call.
  - `system_text` is `{preset?, params}` (`SystemTextItem`) when the plan has
    a system-prompt item for this provider.
    - `preset` is the item's named variant, defined by the provider. Absent
      means the provider answers with its default system text, exactly as a
      request without the top-level `preset` is answered with the default
      variant; an encoder omits the member rather than sending `null`. A
      present preset keeps its meaning: one the provider does not define is
      refused, never guessed.
    - A provider declares `system-text-default/v1` in its module manifest's
      `capabilities.provides` only when it serves its default text for a
      `system_text` item without a preset. Core reads this fact from
      `catalog.list`, never from crate versions.
    - A composer omits `preset` on a `system_text` item only when the runner
      carrying the plan declares the `system_text_default` `role.describe`
      group and the item's provider declares `system-text-default/v1`.
      Otherwise it keeps naming the preset. A runner declaring the group
      checks the provider's declaration in the daemon catalog at plan
      admission. If it is absent, the runner refuses the plan as
      `system_text_preset_required` with `detail: {provider}` naming the
      provider module id, writing nothing and forwarding nothing. This
      refusal is terminal and never timed.
  - `notice_templates: true` asks for the requested catalog preset's
    system-notice templates. `false` and absence mean the same: no templates
    are requested. A consumer sends the member only to a provider declaring
    `session-notices/v1` (§2.2). A provider without that capability refuses the
    member as `invalid_request {field: "notice_templates"}`, even when false
    (`catalog::check_notice_templates_request`). Like `system_text`, the
    member may accompany `digest_only: true`: it selects content covered by
    the digest, not extra members in the digest-only answer.
### Plan-carried system-text facts

- A provider declares `system-text-facts/v1` (`SYSTEM_TEXT_FACTS_V1`) in its
  module manifest's `capabilities.provides` only when it accepts optional
  `tool.catalog.facts`. Consumers read that exact token from the daemon catalog,
  never infer support from a version or another capability. They omit `facts`
  entirely for a non-declarer, so providers refusing unknown request members
  remain compatible. `CatalogRequest::with_system_text_facts` performs this
  selection. Facts sit beside `system_text`, not inside its original item type.
- When present, facts have exactly the shape
  `{model: {provider, id}, harness: {id, facts: [string]}, tools: [string],
  idle_start: [string]}` (`SystemTextFacts`). All members are required, including
  empty lists. `tools` lists every tool the plan serves, by catalog name, across
  all providers. `idle_start` lists every sender module allowed to start a turn.
  `harness.facts` lists only the host-fact names the runner explicitly declares
  for that session's harness; no other capability implies a host fact.
- The three lists are strictly ascending in UTF-8 byte order, unique, with no
  nulls or empty strings. A decoder refuses unsorted or duplicate lists instead
  of normalizing them. Wrong types, missing members, unknown members and a
  present null facts value are refused as `invalid_request {field: "facts"}`.
  Constructors normalize sets; `SystemTextFacts::canonical_json` emits compact
  JSON with sorted object keys and canonical lists. Composers use those bytes
  in the frozen plan, and all fetches of that item use those same facts.
- `system-text-facts.schema.json` ships with the crate; the public
  `SYSTEM_TEXT_FACTS_SCHEMA` constant contains its identical text. Standard JSON
  Schema constraints describe the shape, uniqueness and nonempty names.
  `x-sorted: true` is a CortexKit annotation standard validators ignore: the
  Rust decoder enforces the order separately.
- Rendering uses the plan-carried facts plus the provider's own `preset` and
  `module` switches. Variant, effort, time, count and session state are
  deliberately absent from facts. A provider adds no time- or state-based
  inputs, so the composer and runner obtain identical text bytes and text
  changes only with a plan generation. Missing facts keep the provider's
  existing rendering contract; declaring support does not require a caller
  to send facts.

- Answer (`CatalogAnswer`): `{generation, catalog_digest, composition_digest?,
  tools: [...], system_text?, text_override?, notice_templates?, capabilities?, user_commands?, presets?, removed?}`.
  `user_commands` is §4.2; `presets` is §4.3.
  - `generation` is an opaque string that changes whenever the full advertised
    definitions change.
  - `catalog_digest` is an opaque digest of the answer's content. A full answer
    and a `digest_only` answer to the same inputs carry the same value, so a
    caller holding a full answer can check it later with one cheap `digest_only`
    fetch. When the request asks for `system_text`, that item is part of the
    answer's content, so `catalog_digest` covers it too: a change to the text
    alone changes `catalog_digest`, and a `digest_only` fetch with the same
    `system_text` request detects it. Likewise, when the request asks for
    `notice_templates`, the templates are part of the covered content: a
    change to them alone changes `catalog_digest`, and a `digest_only`
    request with the same `notice_templates: true` detects it.
  - `text_override` is `{name, digest}` when the provider applied an override
    and sends a full answer. `name` is the requested name and `digest` is
    SHA-256 of the override file's bytes as loaded by the provider, written as
    64 lowercase hex characters. A request without `params.text_override`
    never receives the member. A `digest_only: true` answer still carries only
    `generation` and `catalog_digest`, with the catalog digest computed over
    the overridden full answer, including its `text_override` member. That
    digest differs from the digest of the same catalog requested without an
    override or with a different override name.
  - `composition_digest` is SHA-256 over the RFC 8785 (JCS) canonical JSON
    of the request's `composition` object exactly as sent, written as 64
    lowercase hex characters (`composition_digest`). Nothing is stripped
    first. The runner computes the same value over the composition it sent
    and compares (`test-vectors/tool-provider-v1/composition-digest.json`
    carries each composition, its JCS bytes and the digest). Absent when the
    request carried no composition.
  - `capabilities` is a top-level object of session-level capabilities, keyed
    by name: `host_params`, `late_results`, `call_key`, `reply_custody`. A capability is declared by the
    value `true`; any other value is not a declaration. The runner freezes
    them with the tools.
    `reply_custody` requires both `late_results` and `call_key`; refuse a
    combination missing either by name (`reply_custody::check_dependencies`).
    A route opts into `reply_custody` at bind, in `consumer_capabilities`, the
    same way it opts into `late_results`. Per-call arguments do not opt in.
    Routes that do not opt in keep their existing behavior.
  - When published, `tool_capabilities` in `role.describe` is the sorted,
    unique union of the per-tool capability tags in the full catalog.
  - `capability_guides` is optional per-provider help for capabilities: an
    object of at most 32 entries keyed by tags that pass `check_capability_tag`.
    Each entry is `{guide?, title?, summary?, sections?}`. `guide` is
    Markdown help that always shows. `sections` is a list of at most 16
    `{requires?, text}` parts (`catalog::GuideSection`): `text` is nonempty
    Markdown, and `requires` lists at most 8 tags that pass
    `check_capability_tag`. The guide and every section's text together hold at
    most 16384 UTF-8 bytes (`catalog::MAX_GUIDE_BYTES`). A consumer that shows
    a guide to an agent builds it with `CapabilityGuide::compose`: `guide`,
    then each section whose `requires` tags the agent all has, in order. A
    section without `requires` always shows. For a defined tag, the guide and
    sections together must hold some text, and `title` and `summary` must be
    absent; the table below supplies both. For a namespaced tag, `title` and
    `summary` are required: a plain noun phrase of at most 40 characters and a
    sentence of at most 120 characters, respectively, counting Unicode scalar
    values. A namespaced entry may omit `guide` (or send it empty, which
    encodes as absent) to give the apps its title and summary with no help
    text for agents.
    Refuse an entry whose tag is not carried by any tool in the same answer
    (`catalog::check_capability_guides`).
    A nonempty map is catalog content covered by `catalog_digest`. An absent
    or empty map emits no new bytes, preserving existing catalogs and digests.
    Older readers ignore the member: `CatalogAnswer` does not deny unknown fields.
  - `system_text`, when requested, is `{text, item_digest, preflight_digest,
    composition_digest, tool_names, rich_ui?}` (`SystemTextAnswer`), from the
    same configuration resolution as the catalog in the same reply.
    `item_digest` is the SHA-256 of the
    exact UTF-8 bytes of the text this answer resolved to, as 64 lowercase
    hex characters (`system_text_digest` in this crate), never a digest of a
    JSON object wrapping it, and is present whether or not `text` is. A
    runner that receives `text` checks it by hashing the bytes it received.
    `preflight_digest` is provider-defined, written as 64 lowercase hex
    characters: it must change whenever the text the same request resolves to
    would change, and may change more often (a provider may digest its inputs
    rather than its output). A runner compares
    it only with an earlier `preflight_digest` from the same provider, never
    with `item_digest`. `tool_names` lists, sorted and without
    duplicates, the model-facing names of the tools the text was composed
    for; it is required whenever `text` is present. With `params.direct`,
    `tool_names` lists the direct tools, not codemode-only tools the prose
    may mention. A runner compares it with
    the names of the tools it fetched from the same provider and refuses the
    plan as `plan_stale` with a `text_tool_names` difference (`missing`,
    `unexpected`) when they differ, so text written for one tool set is
    never served beside another.
  - `system_text.rich_ui` is optional: `{dialect, catalog_digest}`
    (`rich_ui::RichUiStamp`), the rich UI stamp of the system-text answer.
    It names the rich UI dialect the text teaches and the catalog it teaches
    it against, so that a runner can stamp the replies of a run that froze
    this answer and a reader can render them as rich UI. Omitted when
    absent, so an answer without a stamp keeps its bytes and digests.
    - `dialect` is 1 to 32 printable ASCII characters with no whitespace
      (each 0x21-0x7E), for example `"1.0"`. It is the rich UI language
      dialect the catalog declares about itself. It is not the rich UI
      syntax crate's `rich-ui/1` reference scan mode (`reference_slots`
      kind `source:rich-ui/1`): the two are versioned separately, so a
      revision of the scanner never looks like a new language.
    - `catalog_digest` is exactly 64 lowercase hex characters with no
      prefix: the SHA-256 the catalog's owner publishes over its canonical
      catalog.
    - A decoder refuses a malformed stamp, naming `rich_ui.dialect` or
      `rich_ui.catalog_digest`; a missing or non-string member is malformed.
      Members a release does not know are ignored.
    - A provider declares `rich_ui` only on a system-text answer whose text
      teaches that dialect against that catalog. In practice that is the
      module that owns the rich UI catalog. It copies both values from the
      catalog's own published export and never re-derives them.
    - A plan composer includes a stamped teaching item only in a plan for a
      runner that declares the `llm-runner/v1` `rich_ui_stamp` describe
      group, which copies the stamp onto the replies of each run that froze
      the answer.
    - Pinned by `test-vectors/tool-provider-v1/rich-ui-stamp.json`.
  - A full answer to `notice_templates: true` includes `notice_templates`, an
    array of the requested preset's system-notice templates, like the tools
    in that answer. All other answers omit the member. An empty array means
    the provider sends no
    system-text notices for that preset. Readers that never ask never see
    new answer bytes, so this opt-in member needs no readers-first census
    of existing catalog readers.
    - Each element is exactly the runner contract §9.7
      `delivery_order::Template`, `{id, text, slots}`, with the runner's typed
      slots: `slots` maps names to `Slot` values with a `type` discriminator,
      `integer {min, max}`, `percentage`, `part_tag` or `enum {values}`. None
      takes free text. The provider crate carries elements as raw JSON
      (`serde_json::Value`) and does not depend on the runner crate.
    - The provider decoder enforces only these bounds: at most 16 templates
      (`notice_templates`); each element is a JSON object
      (`notice_templates[i]`); each `id` is a non-empty string unique within
      the list (`notice_templates[i].id`); each element's compact JSON is at
      most 4096 bytes (`notice_templates[i]`). A violating answer is refused
      naming the indicated field. A present member must be an array, not null.
    - Full template validation, including placeholders, slot types and digest,
      is the composer's job under the runner's `delivery_order` rules. An
      invalid template means the composer copies none of that provider's
      templates (§2.2), not a partial set.
    - Acceptance and refusal forms are pinned by
      `test-vectors/tool-provider-v1/catalog-notice-templates.json`.
  - A provider with only system text answers an empty `tools` list.
- `digest_only: true` answers `{generation, catalog_digest}` with no tools.
- Each tool (`CatalogTool`): `{name, schema_digest, semantics, version?, result_ops?,
  result_format?, load?, capabilities, description?, input_schema, reply?, modes?,
  emits_events?}`.
  - `name` is the exact name the user tier disables the tool by.
  - `schema_digest` is the digest of the **structure** of `input_schema`
    (see "Schema digest" below): 64 lowercase hex characters. Description
    text never changes it.
  - `semantics` is an integer, bumped whenever the tool's behaviour changes
    without a schema change. It remains on the wire for `tp1` consumers.
  - `version`, when present, is a `MAJOR.MINOR.PATCH` string. Each component
    is decimal `u64`, with no sign or leading zeros. A malformed version
    invalidates the catalog answer (`invalid_answer`), naming the tool and
    `version`. Older catalog readers ignore the optional member.
    - **Patch:** nothing a caller or model sees changes, for example adding
      an optional app record field or fixing an internal implementation.
    - **Minor:** a model-visible change that leaves every remaining argument
      meaning what it meant: a new optional argument, updated description
      text, a new optional result field, or the removal of an argument, an
      action or an enum value. A structural digest change needs at least a
      minor bump. A description-only change is minor and does not change the
      digest. A removal is minor because the call that still sends the
      removed part is refused by name (see the same-major rule below), so it
      fails visibly instead of doing something different.
    - **Major:** a change to what a remaining argument means or accepts, for
      example renaming an argument, making one required, changing its type,
      or giving it a different meaning. A provider that cannot determine the
      level makes a major change.
  - `modes` lists the call modes this tool serves: `classic`, `codemode` and
    `flow`. Absent means `["classic"]`. An explicit `["classic"]` decodes to
    absence (`None`), and both forms encode without `modes`, including a
    directly assigned default list. A provider hashes the encoded catalog,
    not a raw input spelling, so writing the default explicitly cannot change
    its digest. Other lists retain their order and spelling; unknown strings
    decode as `CallMode::Unknown` and round-trip unchanged.
    - A provider declares only modes it handles: `check_modes` rejects empty
      lists, duplicates and unknown modes. A consumer refuses an invalid
      provider catalog as `invalid_answer`, naming the tool and `modes`, as
      with invalid reply metadata.
    - A provider declaring `CALL_MODES_CAPABILITY` (`call-modes/v1`) reads the
      daemon's mode on every route bind. The daemon derives it from scope;
      a request body cannot choose it. Absent bind mode means classic.
      `serves_call_mode` checks every tool call against that bind mode before
      execution: an unlisted mode or `Unknown` is never served. The refusal is
      a terminal `ERROR` frame with code `call_mode_unsupported`
      (`errors::CALL_MODE_UNSUPPORTED`) and detail `{tool, mode}`, so every
      caller handles it the same way; the wording is the provider's own.
    - Nondefault lists are catalog content, covered by `catalog_digest`, not
      the argument schema digest or schema pin. The optional default emits no
      new bytes, preserving existing catalog digests.
    - `test-vectors/tool-provider-v1/call-modes.json` pins invalid declarations
      and default/nondefault content digests for one provider-defined scheme.
  - `result_ops` lists the hook result operations the tool accepts, from
    `prepend`, `append`, `replace`. Absent means all three.
  - `result_format` opts this tool into a reply body format. It is an open
    string enum (`ResultFormat`), with known value `"tool-result/v1"`; unknown
    strings decode and round-trip unchanged. Absence leaves today's opaque
    provider JSON body unchanged and emits no new catalog bytes, preserving
    existing catalogs and digests. A present format is catalog content,
    covered by `catalog_digest`, never by `schema_digest` or the schema pin.
  - `load` is an optional hint for hosts that defer tool definitions behind a
    search. `"upfront"` asks the host to keep this tool's definition visible to
    the model from the first turn; absent leaves it to the host. A host that
    doesn't defer tools ignores it. It is an open string enum (`ToolLoad`);
    unknown values round-trip and a reader treats them as absent. Hosts may
    ignore the hint; a provider should mark only tools its own instructions
    tell the model to call without searching. Absence emits no new catalog
    bytes, preserving existing catalogs and digests. A present hint is catalog
    content, covered by `catalog_digest`, never by `schema_digest` or the schema
    pin.
  - `capabilities` lists capability tags: unprefixed (`code.outline/v1`,
    defined only by this document) or namespaced (`acme:code.callgraph/v1`,
    free for anyone). Data in this answer only. This document defines these
    unprefixed tags, each a promise any provider can make about a tool:

    | Tag | The tool | Title | Summary | Kind |
    |---|---|---|---|---|
    | `shell.exec/v1` | runs a shell command in the session's project and returns its output and exit status | Shell commands | Runs a command in the project and returns its output and exit status. | activity |
    | `code.read/v1` | returns file contents, whole or by range | Code reading | Reads file contents, whole or by line range. | activity |
    | `code.edit/v1` | changes files in the project | Code editing | Changes files in the project. | activity |
    | `code.search/v1` | finds code in the session's own project by text, regular expression or meaning | Code search | Finds code in the project by text, pattern or meaning. | activity |
    | `code.files/v1` | lists or finds files by path pattern | File finding | Lists or finds files by path pattern. | activity |
    | `code.outline/v1` | returns the structure of a file or directory (symbols, headings) | Code outline | Shows the structure of a file or folder: symbols and headings. | activity |
    | `code.callgraph/v1` | answers caller, callee and impact questions about code | Call graph | Answers who calls what, and what a change affects. | activity |
    | `code.diagnostics/v1` | returns compiler or linter diagnostics | Code diagnostics | Returns compiler and linter errors and warnings. | activity |
    | `browser.use/v1` | drives a web browser session: navigates, reads the page and acts on it | Browser Use | Drives a web browser: opens pages, reads them and acts on them. | activity |
    | `computer.use/v1` | drives desktop applications: reads their state and acts on them | Computer Use | Drives desktop apps: reads what they show and acts on them. | activity |
    | `ability.use/v1` | runs the abilities the person turned on for this Alfonso | Abilities | Runs the abilities you turned on for this Alfonso. | activity |
    | `git.history/v1` | reads repository history: commits, file contents at a revision, and diffs between revisions, without changing the repository | Git history | Reads commits, past file versions and diffs without changing the repository. | activity |
    | `web.search/v1` | searches the general web and returns results | Web search | Searches the web and returns results. | activity |
    | `github.read/v1` | reads GitHub issues, pull requests and repository data, without changing anything on GitHub | GitHub reading | Reads GitHub issues, pull requests and repository data. | activity |
    | `code.search.public/v1` | searches code across public code hosts, outside the session's own project | Public code search | Searches code on public code hosts outside the project. | activity |
    | `mail.read/v1` | lists and opens the messages that the person assigned to the calling agent at one address, each checked against the person's rule at every call; never sends or changes mail | Assigned mail | Reads the mail that you assigned to this Alfonso. | activity |
    | `tool.view/v1` | has an interface view the apps can render for its calls, published in its module's `rich_ui` manifest descriptor and keyed by the tool's `schema_pin` | App view | Has a view the apps can draw for its calls. | trait |
    | `llm.classify/v1` | classifies one item with a model and returns its answers | Model classification | Classifies one item with a model. | activity |
    | `llm.extract/v1` | extracts typed fields from one item with a model | Model extraction | Extracts typed fields from one item with a model. | activity |
    | `llm.complete/v1` | returns one model completion for a prompt, with no tools, from a model chosen for an iq/eq demand | Model completion | Returns one model answer to a prompt, without tools. | activity |
    | `call.yield/v1` | can hand back a waiting call through `tool.yield` under §4.6 without cancelling the work | Hand back waiting calls | Can hand back a call that is still waiting without cancelling its work. | trait |
    | `output.read/v1` | opens the files in which a runner saved a cut result of the same session (`cortexkit-role-llm-runner` §11.3.1), and no other session's | Saved outputs | Opens the whole text of an answer that was too long for the chat. | trait |

    A title is a plain noun phrase of at most 40 characters. A summary is
    one sentence of at most 120 characters. The title and summary of a
    defined tag come only from this table, never from a provider.

    An `activity` names a concept a person can turn on or off; the apps
    group tools by their defined activity tags, in the order each tool lists
    them. If a tool has no defined activity tag, each of its namespaced tags
    forms a group, also in the order listed. A `trait` describes a property of
    a tool and never forms a group. A tool with no groups (including tools
    with only traits or no tags) appears under “Other tools”.

    A tool carries every defined tag whose row describes something it does,
    so a person who turns an activity off turns off every tool that does it.
    In particular, any tool that creates, changes, moves or deletes files in
    the project carries `code.edit/v1`, whatever else it also does.

    A defined tag promises only what its row says about the tool. Everything
    else is the provider's own: its arguments, permission grants, consent flow,
    element or object identifiers, output format and refusal wording. A
    consumer that matched a defined tag must not depend on any of those. A
    provider that wants consumers to match its specific contract adds its own
    namespaced tag beside the defined one (for example
    `example-browser:browser.use/v1`), and a consumer that depends on that contract
    pins the namespaced tag. Such a twin pins the provider's contract, not
    a separate concept.

    The three `llm.*` tags are the exception: each also promises the request
    and result shapes that the `cortexkit-llm-tools` crate defines for it, so
    a consumer can call any provider carrying the tag with those shapes.

    A reader checking tags with an older release of this crate refuses an
    unprefixed tag that release doesn't define; `check_describe` does so for
    `tool_capabilities`. So a provider emits a newly defined tag only once
    every reader of its catalog runs a release that defines it.

    Any other tag is `<namespace>:<name>/v<N>`: a namespace of lowercase letters
    and digits in `-`-separated words, a name of `.`-separated words of
    lowercase letters, digits and `_`, and a version with no leading zero
    (`acme:code.callgraph/v1`). The crate lists the defined tags as
    `DEFINED_CAPABILITY_TAGS` and checks a tag with `check_capability_tag`;
    the conformance suite refuses a catalog with any tag that fails it.

    The namespace `plugin` is reserved for capabilities that a catalog
    plugin package defines, and no module uses it for its own tags. A
    plugin's tag is `plugin:<scope>.<name>/v<N>`, derived from the package
    name `@<scope>/plugin-<name>`: `<scope>` and `<name>` are written with
    each `-` as `_`, so `@cortexkit/plugin-notion` gives
    `plugin:cortexkit.notion/v1` and `@my-org/plugin-linear-issues` gives
    `plugin:my_org.linear_issues/v1`. Scopes and package names never contain
    `_`, so each package has exactly one tag name and two publishers never
    share one. The tag names the package, not the module that serves its
    tools, so a persona naming it stays valid if another module serves that
    plugin. `<N>` is the publisher's and rises only on an incompatible change
    to the plugin's tools. Every tool a provider serves for an installed
    plugin carries the plugin's tag. `plugin_capability_tag` derives the tag
    from a package name and a version, and `plugin_package_for_tag` gives the
    package name back from a tag.

    The namespace `ability` is reserved the same way for capabilities that a
    catalog ability package defines. An ability's tag is
    `ability:<scope>.<name>/v<N>`, derived from the package name
    `@<scope>/ability-<name>` exactly as a plugin's is, so
    `@acme/ability-notion-sync` gives `ability:acme.notion_sync/v1`.
    `ability_capability_tag` derives it and `ability_package_for_tag` gives the
    package name back. A plugin tag never maps to an ability package, nor the
    reverse.
  - `input_schema` is the argument schema; `description` its description.
    - Informative guidance, which no consumer enforces: declare `type` on
      every property; some model providers refuse a property without one even
      when it is valid JSON Schema. Such a provider refuses a property like
      `{"enum": ["a", "b"]}` and with it every request that offers the tool.
      A property that is an `anyOf`, `oneOf` or `allOf` combinator or a `$ref`
      is exempt. `lint_input_schema` reports each untyped property, nested
      ones included, by JSON pointer (`/properties/surface`); it never refuses
      or rewrites a schema, and no decoder calls it. The conformance suite's
      `catalog_schemas_portable` fails a provider whose served catalog has any
      finding, so a provider sees the problem at its own gate.
  - `reply` is optional per-tool reply deadline metadata:
    `{max_ms, hold_argument?: {name, default_ms, grace_ms}}`. There is no
    catalog-wide default. A provider knows how long its tools may hold a call;
    declaring that time lets a runner wait without guessing a deadline or
    maintaining a provider-specific table.
    - `max_ms` is a required integer from 1 through 86,400,000 (24 hours), in
      milliseconds from a provider receiving a request to its terminal frame.
    - `hold_argument`, when present, names the tool argument that controls its
      hold. `name` must name a top-level property of `input_schema` whose
      `type` is `integer` or `number`, not a union or a property that allows a
      string. `default_ms` and `grace_ms` are required integers from 1 through
      `max_ms`. `default_ms` is the hold for an absent or unusable argument;
      `grace_ms` allows time for the reply to arrive after the hold.
    - A runner refuses a catalog whose `reply` violates these rules as
      `invalid_answer`, naming the tool and the member. `check_reply` validates
      the metadata beside `check_flat_schema`; the conformance suite checks it.
      Missing required members or non-integer metadata also make an answer
      invalid.
    - A runner computes the deadline for one call from its coerced arguments
      (`reply_deadline_ms`, or `reply_deadline_ms_with_keepalive` for §4.4):
      1. No `reply`: use the runner's own fallback, unless both the provider
         and the route's consumer declare `call-keepalive/v1` (§4.4). For a
         declaring pair, use the `reply.max_ms` ceiling of 86,400,000 ms
         (`REPLY_MAX_MS`) instead of the fallback.
      2. `reply` without `hold_argument`: use `max_ms`.
      3. With `hold_argument`: use the named argument as the hold only if it is
         a JSON integer or an integral number at least 1. Absence, zero,
         strings, fractional numbers, negative numbers, null and other values
         use `default_ms`. Add `grace_ms` with saturating arithmetic, then take
         `min(hold + grace_ms, max_ms)`.
      4. For declared `reply` metadata, never use a deadline below the runner's
         own fallback, even if `max_ms` is smaller. The fallback floor applies
         after the maximum is applied, unchanged by keepalive support.
    - The deadline bounds how long a runner waits; it never changes the call's
      arguments or a provider's own limits. A provider exceeding its declared
      `max_ms` violates the contract; a runner records `outcome_unknown` and
      never re-sends that call. When the reply deadline expires without
      a terminal frame, a runner records `outcome_unknown` and never re-sends
      the call. It also sends CANCEL (§4.4), whether or not either side
      declares keepalive support. For a declaring pair, the silence window
      in §4.4 ends the call independently: whichever expires first wins.
    - A runner saves `reply` together with the tool when it admits the tool
      into a run's plan. A resumed run uses that saved value, never a value
      fetched again from the provider.
    - `reply` is omitted from serialization when absent: existing catalog
      bytes, digests and pins do not change. When present, it is covered by
      `catalog_digest`, never by `schema_digest` or `schema_pin`. Changing only
      a deadline therefore never invalidates a pinned call. Old runners may
      ignore the optional member; old providers may omit it.
    - `test-vectors/tool-provider-v1/reply-deadline.json` pins the deadline
      arithmetic and valid and invalid reply declarations.
  - `emits_events` is an optional boolean saying whether calling the tool can
    make this provider emit an event. A consumer that reacts to this
    provider's events (a flow triggered by them, say) uses it to tell whether
    calling the tool could loop back into a new trigger.
    - `false` is the provider's promise that **no call to this tool, with any
      arguments and any op, causes this provider to emit an event**. That
      covers events it publishes directly, and events it relays from an
      upstream system (for example a webhook the upstream sends because of
      the call).
    - `true` means it may.
    - **Absent means unknown**, and consumers MUST treat unknown like `true`.
    - Only `false` lets a consumer skip a loop check. The declaration covers
      the whole tool, so a tool whose ops differ must not declare `false`.
    - The member is omitted from serialization when absent, so existing
      catalog bytes and digests do not change. When present it is catalog
      content, covered by `catalog_digest`, never by `schema_digest` or the
      schema pin. An explicit `null` decodes as absent, as for every other
      optional member; any other non-boolean value does not decode, so a
      consumer refuses the catalog as `invalid_answer`, as for any other
      malformed member.
    - `test-vectors/tool-provider-v1/emits-events.json` pins `false`, `true`,
      absent, `null` and refused non-boolean declarations.
- A tool may declare optional `execution_mode`: `pure`, `mutating` or
  `unfenceable`, matching the module manifest's execution vocabulary. A
  provider SHOULD report the same value its module manifest declares for
  that tool. The catalog type is open; unknown strings are preserved. Only
  explicit `pure` grants the reply-custody exemption (§7.1); absent or unknown
  values do not. The runner reads the catalog as frozen for the run, never
  the live catalog. Absence emits no bytes, preserving existing catalogs.
- The answer is a pure function of its inputs (the plan item's preset and
  params, the composition, user and project configuration, host facts), so
  `catalog_digest` covers the preset: a `digest_only` request with the same
  preset carries the full answer's `catalog_digest`. Scope, owner and
  agent on the route are attribution only. Tool names and schemas never depend
  on the composition; descriptions and system text may. The same inputs give
  the same bytes.
- A tool the user or project tier disables is absent from the answer.
- **Schema digest** (`schema_digest`, `structural_schema`). The digest covers
  the argument schema's structure (property names, types, `required`, enums,
  bounds and every other keyword) and never description text:
  1. Remove the `description` keyword from every schema object: the root and
     every subschema reached through `properties`, `patternProperties`,
     `dependentSchemas`, `$defs`, `definitions` (the subschemas under each
     name), `items`, `additionalItems`, `additionalProperties`,
     `unevaluatedItems`, `unevaluatedProperties`, `not`, `if`, `then`,
     `else`, `contains`, `propertyNames`, and each element of `prefixItems`,
     `anyOf`, `oneOf`, `allOf`. Property names stay, even a property called
     `description`; data values (`enum`, `const`, `default`, `examples`) and
     unknown keywords stay verbatim.
  2. Serialize the result as RFC 8785 (JCS) canonical JSON.
  3. Take SHA-256 of those bytes, written as 64 lowercase hex characters.

  Two catalogs that differ only in description text give every tool the same
  digest; any structural change gives a different one
  (`test-vectors/tool-provider-v1/schema-digest.json`).
- Argument schemas are flat (`check_flat_schema`): a JSON object with no
  root-level `anyOf`, `oneOf` or `allOf`, and no root-level `type` array (a
  type array is a union). Unions below the root are allowed.
- A host-only parameter carries `"x-ck-audience": "host"`, is always
  optional, and is refused in a call from the model.

## 4. Calls

- A call is a route `REQUEST` whose body is subc-protocol's
  `ToolCallRequest`: `{name, arguments, tool_call_id?, progress_token?,
  call_key?, schema_pin?}`, plus the optional top-level `fork_id`, `step` and
  `image_types` defined by this role, not by subc-protocol. Decode
  `call::fork_id`, `call::step` and `call::image_types` from the same body
  alongside `ToolCallRequest`; the latter decodes leniently and older readers
  ignore these members. `call::fork_body`, `call::step_body` and
  `call::image_types_body` build the extended body without changing
  subc-protocol's public type.
- [pinned] `fork_id` has the same alphabet and bound as `call_key`: 1–256
  bytes, printable ASCII 0x21–0x7E. A present malformed value, including null
  or a non-string, is refused `invalid_request {field: "fork_id"}`.
- [pinned] A call carrying `fork_id` changes no state the person, the head
  or another session can observe, and raises no approval card. A provider's
  derived caches, logs and its own delivery ledger may update. Counters that
  feed ranking or another agent's views count as observable state. Anything
  that would ask the person, including an approval card or consent prompt,
  is refused instead as `fork_call_refused {tool, reason}`; no prompt is
  raised. A call carrying `fork_id` to a tool the provider does not mark
  read-only is refused with that code and `reason: "not_read_only"`.
  The runner records either refusal as the call's error result, like any
  tool refusal. The provider honours these rules only as promised by its
  per-tool `read_only` mark; the caller cannot turn an editing tool into a
  read-only one by naming it in an allow-list.
- [pinned] A fork call reaches the provider on the head's own session route,
  so the provider sees the head's session identity. No new session member
  is needed. `test-vectors/tool-provider-v1/fork-calls.json` pins a marked
  and unmarked catalog tool, a fork call and both refusal forms.
- [pinned] `step` (0.15.26) says where a call sits in the model step that
  asked for it, so a provider can keep one step's calls in the model's order
  when the caller sends them without waiting for replies. It is an object
  `{message_id, index, earlier, done}`:
  - `message_id`: the id of the model message that holds the call, with
    `call_key`'s alphabet and bound.
  - `index`: the call's 0-based position among that message's tool calls, in
    the order the model wrote them.
  - `earlier`: the positions of that message's calls before this one that the
    caller sent, or will send, to this same provider. Ascending, no repeats,
    each below `index`, at most 1,024 entries; empty when there are none.
  - `done`: the members of `earlier` whose result the caller had already
    recorded when it sent this call. Ascending, no repeats.
- [pinned] A provider that reads `step` refuses a malformed one as
  `invalid_request {field: "step"}`: a value that is not an object, a member
  missing or of the wrong type, a `message_id` outside the bound, or lists
  that break the rules above. A provider that never orders calls may ignore
  the member.
- [pinned] `step` is a claim about order, never authority, like
  subc-protocol's relay `origin`. A
  provider may hold a call until each call in `earlier` that is not in `done`
  has arrived, and, where its own rules require, has finished. It never waits
  without a bound for a listed call that has not arrived: when its bound
  passes, it runs the call. Which calls wait, and for how long, is the
  provider's own rule. A call without `step` runs as it would if this member
  did not exist.
- [pinned] Each provider sees only the calls sent to it, so `step` orders one
  provider's calls within a step, never calls to two different providers.
- [pinned] A provider that relays a call to another provider, naming the
  caller behind it in subc-protocol's `origin`, does not forward `step`: its
  `earlier` and `done` name calls sent to the relaying provider, not to the
  target. The call's position still travels in `origin.message_position`.
- [pinned] Only a call that a model step asked for carries `step`. A call
  from a program, or any other call that no model message holds, carries
  none. `test-vectors/tool-provider-v1/call-step.json` pins valid members and
  each refusal.
- [pinned] `image_types` (0.15.51) lists the picture types that the model
  which asked for this call takes, as MIME types, for example
  `["image/png","image/jpeg","image/webp"]`. It is on the call and not in
  `tool.catalog`, because a runner does not ask for the catalog again when
  only the model changes.
  - The runner sends it only when it knows the list for the model of the step
    that holds the call, and omits it otherwise. An empty list says that the
    model takes no pictures.
  - With the member, a provider may answer with any `tool-result/v1` image
    type on the list. A type that is not on the list may be `image/png` or
    `image/jpeg` only, as without the member, also when the list names
    neither: the runner then converts the picture or puts a text note in its
    place. A provider may also leave a picture out and say so in text when the
    list is empty.
  - Without the member, a provider that would pick a smaller type sends
    `image/png` or `image/jpeg`. A tool whose only output is another type
    answers as it did before this member existed.
  - It is a hint about size and never fails a call: a provider treats a
    malformed value as absent and skips entries that it does not know.
  - A chat can change its model later. The runner that sends the member
    handles, at each request, a recorded picture of a type that the model of
    that request does not take (a converted picture or a text note in its
    place), and never changes the recorded result for it.
  - A provider that relays the call to another provider may pass the member on
    when that provider's pictures go back to the same model. A call that no
    model message holds carries none.
  `test-vectors/tool-provider-v1/call-image-types.json` pins the readings.
- `call_key` (subc-protocol 0.26.0) is opaque, 1 to 256 bytes, each printable
  ASCII from 0x21 to 0x7E; space is not allowed. A present but malformed key
  is refused as `invalid_request` with `detail: {field: "call_key"}`. A call
  without a key executes but has no deduplication and no withdrawal, by
  construction; nothing is added to its reply.
- Every record shared between parties keys on `(carrier principal,
  call_key)`. The model's `tool_call_id` is display-only.
- Because records carry no session, a carrier never sends the same
  `call_key` for two different calls, in the same session or in different
  sessions, for as long as any party may still hold a record of the first
  call. A key that is unique only within one session (for example a
  per-session entry id joined with the model's call id) does not meet this
  rule; the carrier adds something unique across its sessions.
- `schema_pin` (subc-protocol 0.27.0, top-level, omitted when `None`) has the
  same byte bound as `call_key`. It records the exact name and structural
  `schema_digest` the runner froze, and either legacy `semantics` or major:

  ```text
  tp1:<pct(tool)>:<schema_digest>:<semantics>
  tp2:<pct(tool)>:<schema_digest>:<major>
  ```

  `pct` keeps the RFC 3986 unreserved bytes (`A-Z a-z 0-9 - . _ ~`) and
  writes every other byte of the UTF-8 string as `%` plus two uppercase hex
  digits, so `:` inside the tool name is always `%3A`. `schema_digest` is 64
  lowercase hex characters. `semantics` and `major` are decimal u64, with no sign and no
  leading zeros. The tool is non-empty. Exactly one string encodes each pin;
  anything else is refused. A pin that is
  malformed, or names a tool other than the call's `name`, is refused as
  `invalid_request {field: "schema_pin"}`. The field and its bound are
  subc-protocol 0.27.0's, re-exported by this crate (`call.rs`). Both schemes
  have the same maximum overhead (90 bytes plus `pct(tool)`). Minor and patch
  live in the catalog's `version`, not in the pin. A pin also omits the catalog
  `generation` and description text. `VersionedSchemaPin` parses and encodes
  both forms, while `SchemaPin` remains the `tp1` Rust API.
- A `tp2` call naming this tool with the provider's current major runs if
  its arguments validate against the current schema, regardless of the
  pin's structural digest. A call with an invalid argument, including an
  unknown new argument sent after rollback, is refused as that provider
  refuses arguments that fail its schema today. While serving a major, the provider keeps valid every argument that
  any earlier minor or patch of that major could send, except a part a later
  minor removed (an argument, action or enum value). A call that still sends a
  removed part is refused the way the provider refuses any argument that fails
  its schema, and the refusal names the removed part; the provider never
  ignores it silently.
- A different major is refused as `tool_major_changed`, with
  `detail: {tool, expected, current}`. `expected` is the call's exact pin;
  `current` is the provider's current `tp2` pin for that tool.
- A versioned provider maps each `tp1` pin it ever shipped to a version from
  its own shipped-pin history, then applies the same-major rule. An unmapped
  `tp1` pin keeps the legacy refusals: `tool_schema_changed {tool, expected,
  current}` when the digest can no longer be honoured, or
  `tool_semantics_changed {tool, expected, current}` when semantics can no
  longer be honoured. A provider without `version` keeps legacy admission
  unchanged, including keeping argument changes additive so old schemas stay
  servable.
- A provider may admit `tp2` before its catalog declares `version`, so a
  rollback from its first versioned release keeps sessions working. It then
  uses, for each tool, the major that its first versioned release declares for
  these same definitions: a `tp2` call with that major follows the same-major
  rule, any other major is refused `tool_major_changed` with `current` set to
  the `tp2` pin it would serve, and `tp1` admission does not change. No runner
  sends it `tp2` until a versioned catalog has been served.
- `test-vectors/tool-provider-v1/tool-versions.json` shows a versioned catalog,
  its view tool, and both pin forms in admission and refusal examples.
- Every request gets exactly one terminal frame (`RESPONSE`, `STREAM_END` or
  `ERROR`), and it is the last frame: on success, refusal, cancel, drain, and
  when the provider stops tracking the request.
- A `RESPONSE` body is the bare answer object (a catalog answer, a call's
  reply, a `WithdrawAnswer`), never wrapped in `{"result": ...}` as
  `llm-runner/v1` replies are. A refusal is an `ERROR` frame whose body is
  `{code, message, detail?}`: every other refusal field (`tool`, `expected`,
  `reason` and the rest) lives inside `detail`, never at the top level of
  the body. `reply-shape.json` pins one of each.
- Refusal codes: `unknown_tool {tool}` for a tool the provider does not serve;
  `tool_disabled {tool}` for a disabled tool; and, recorded by the runner as
  the call's error result and never re-dispatched, `tool_schema_changed`,
  `tool_semantics_changed`, `tool_major_changed`, `tool_unavailable {tool, reason: retired |
  under_review}` and `capability_not_admitted`.
- Model-shaped arguments are coerced before anything records, hashes or
  checks them. Scope, owner and agent are never arguments; they come from the
  route's stamp.

## 4.1. Opt-in tool results: `tool-result/v1`

A consumer that decodes `tool-result/v1` result bodies declares the string
`tool-result/v1` in its `route.open` `consumer_capabilities`. The daemon relays
that list verbatim on the provider's route bind as
`RouteBindRequest.consumer_capabilities`. This declaration is the consumer's
unverified statement; it grants no permission or other authority.

For a tool whose catalog entry declares `result_format: "tool-result/v1"`, a
provider sends a `tool-result/v1` body only on a route whose bind declared
`tool-result/v1`. On every other route, including one whose bind has no
`consumer_capabilities`, the provider sends that tool's legacy body exactly as
before. The decision is made separately for each route from its bind, never
from anything in a call. The catalog lists `result_format` regardless of who
asks: it does not change schema digests, and older consumers ignore it.

A consumer must not decode a body as `tool-result/v1` unless it both declared
`tool-result/v1` on that route and the tool's catalog entry opts in with
`result_format: "tool-result/v1"`.

On a route with both declarations, the tool returns the following body
(`result::ToolResult`), with MCP's CallToolResult member names exactly:

```json
{
  "content": [{"type": "text", "text": "Model-facing result."}],
  "structuredContent": {"program_facing": "data"},
  "isError": true,
  "errorCode": "provider_error"
}
```

- `content` is required and must hold at least one `ContentPart`. A reply
  with only `structuredContent` is malformed, even if that object is useful.
- `structuredContent` is an optional object for programs. Consumers build
  model input from `content` only, **never** from `structuredContent`.
  This separation also applies to legacy tool envelopes (§4.5). Returning
  both fields does not authorize the consumer to serialize both for a model.
- `isError` is an optional boolean. When it is true, `errorCode` is required:
  a stable snake_case code owned by the provider (lowercase letters and
  digits in nonempty underscore-separated words, starting with a letter).
  `isError: true` without a code is malformed. A code without `isError: true`
  is malformed too, including with an absent or false `isError`.
- Content parts are tagged by `type`:
  - `{"type": "text", "text": "..."}`: text the model sees verbatim.
  - `{"type": "image", "mimeType": "image/png", "data": "AA==", "width": 1,
    "height": 1, "alt": "...", "id": "..."}`: `data` is raw standard base64,
    not a URL. Refuse an empty value, a value starting with `data:` and invalid
    base64 (including an invalid alphabet, padding or trailing bits). `mimeType`
    must be `image/png`, `image/jpeg`, `image/webp` or `image/gif`. `width` and
    `height` are positive integer pixel dimensions. Optional `alt` is the
    provider's own wording for a consumer that cannot deliver the image to
    its model. Optional `id` is an opaque provider string, unique among image
    IDs in the reply when present.
  - Any other string `type` is preserved as raw JSON (`ContentPart::Unknown`).
    A consumer renders it as a one-line "unsupported content" note and never
    drops it silently.
- Order is significant: consumers keep the exact order of `content`. Any
  number of image parts is allowed. Harness-specific layouts (one text plus
  attachments versus separate blocks, for example) are the consumer's
  mapping, never the provider's.
- The entire serialized reply must be **under 3 MiB** (3 × 1024 × 1024 bytes),
  counting every member, including structured and unknown content. This
  leaves headroom under the daemon's 4 MiB per-connection limit, as for
  step-transform hooks. A provider that would exceed the bound downsizes or
  refuses by name; it never truncates silently.
- Providers validate before sending; consumers decode and validate on receipt.
  `result::validate` returns a typed `ResultProblem` naming the member path
  and reason. Missing required fields or wrong JSON member types do not
  decode. Tools without the opt-in keep their opaque bodies; consumers never
  guess `tool-result/v1` from a reply's appearance.

`test-vectors/tool-provider-v1/tool-result-v1.json` pins valid and malformed bodies.
The existing catalog vectors pin unchanged encoded bytes and digests when
`result_format` is absent.

### Held first replies: `held-reply/v1`

A consumer that understands held first replies declares the string
`held-reply/v1` alongside `tool-result/v1` in its `route.open`
`consumer_capabilities`. The daemon relays that list verbatim on the provider's
route bind as `RouteBindRequest.consumer_capabilities`. Like `tool-result/v1`, this
is an unverified consumer statement and grants no permission or authority.

A provider sends a held reply only on a route whose bind declared **both**
`held-reply/v1` and `tool-result/v1`, for a tool whose catalog entry opts into
`result_format: "tool-result/v1"`. On every other route the provider sends today's
body unchanged: a `tool-result/v1` body without the marker for a content-only
consumer, or the legacy body when `tool-result/v1` is not declared. The decision
is made separately for each route from its bind, never from anything in a call
and never from `call_mode`. `HELD_REPLY_V1` names the consumer capability;
`consumer_reads_held_reply_v1` checks the two bind declarations. Providers also
check the tool opt-in and the call/provider prerequisites below.

`ToolResult` gains the optional top-level `held` member:

```json
{
  "content": [{"type": "text", "text": "Please approve the consent card."}],
  "held": {"reason": "consent", "detail": {"ask_id": "provider-owned-id"}}
}
```

- `content` remains required, nonempty model-facing interim content. A consumer
  may show it, but **must not treat it as the call's final answer**.
- With `held` present, `isError` must be absent or false. `held` with
  `isError: true` is malformed.
- `reason` is an open snake_case string with exactly the `errorCode` grammar:
  lowercase letters and digits in nonempty underscore-separated words,
  starting with a letter. Unknown reasons are kept, not refused. The documented
  values are `consent`, `login_handoff`, `login_capture` and `running`.
- `detail`, when present, is a JSON object, owned by the provider and opaque
  to the role. A non-object, including explicit `null`, is malformed.
- A provider may send `held` only for a call that carried a `call_key`, and
  only if it declares the `late_results` session capability. The held reply is
  **not** the call's answer: the answer is the §7 `late_results` entry for that
  `(carrier, call_key)`, of kind `result`, `not_started` or `expired`.
  `tool.withdraw` applies unchanged (§5).
- `held` means the call's answer comes later through `late_results`. The
  reason says why:
  - `consent`, `login_handoff` and `login_capture` are the person-wait
    reasons. A person must act before the answer can arrive.
  - `running` means the call's work continues and no person needs to act. The
    interim `content` says so and says that the result will arrive later.
- The prerequisites above apply to every reason, `running` included: a
  `call_key`, the `late_results` capability, and a route whose bind declared
  both `held-reply/v1` and `tool-result/v1`.
- A consumer may show a person a prompt to act, or count the call as waiting
  on a person, only for the three person-wait reasons
  (`result::is_person_wait`). For `running` and for any reason it does not
  know, it shows the provider's interim content only. It still pulls
  `late_results` for every held reply, whatever the reason.
- With the additional `held-update/v1` bind declaration, the provider may
  re-state the reason through non-terminal `held` late entries (§7). Consumers
  apply `result::is_person_wait` to the latest stated reason, not permanently
  to the first reply. The call still needs a terminal late entry for its answer.
- Refusals no person can fix, such as busy, validation failure or unavailable
  consent, are ordinary final replies and never carry `held`.

`ToolResult` also has the optional top-level member `refused` (added in 0.15.45):

```json
{
  "content": [{"type": "text", "text": "The person declined this call."}],
  "isError": true,
  "errorCode": "approval_declined",
  "refused": {"by": "person"}
}
```

- It says that the call never ran, on purpose, and that the tool is fine. `by`
  is an open word: `person` (somebody declined the card), `no_answer` (the card
  expired, and nobody decided) or `policy` (a rule, such as a closed path or a
  command that the settings forbid). A reader takes a word it doesn't know as
  "refused".
- `refused` stands only with `isError: true`, on a direct result or on the
  `result` of a late one, and never beside `held`. Anything else is malformed.
  `content` and `errorCode` stay what they would be without it.
- A runner doesn't count such a result as a failure of the tool, for example
  toward a stop after several failures in a row. After `person` it doesn't tell
  the model to try the same call again.
- It isn't the late kind `not_started` (§7): that one means that the call never
  reached the provider, and a runner may send it again, which would put the same
  question to the person once more.
- A reader that doesn't know the member ignores it, so nobody has to go first.

`result::validate` returns typed `ResultProblem`s for held/error conflicts,
invalid reason grammar and non-object detail. It does not have route, catalog
or call context; providers enforce those prerequisites before sending.
`result::held_reasons` names the documented reasons.
`test-vectors/tool-provider-v1/held-reply-v1.json` pins the valid reasons,
malformed bodies, route-bind gating decision table and which reasons are
person waits.

## 4.2. User commands

- `CatalogAnswer.user_commands` is a list of `{name, description,
  argument_hint?}` (`user_command::UserCommand`). Empty lists are omitted:
  old catalogs keep their bytes and digests. A present list is catalog
  content covered by `catalog_digest`. Names are unique within the answer,
  1–32 bytes matching `^[a-z][a-z0-9]*(-[a-z0-9]+)*$`; descriptions are one
  line of 1–120 characters with no line break, and hints are 1–60 characters.
  The runner freezes commands alongside tools at admission. A provider must
  serve every listed command for the life of every session that froze it.
- Commands are never tools. `user_command.invoke` is a reserved op; listing
  it as a tool makes a catalog malformed (`user_command::check_catalog`).
- The request is `{name: "user_command.invoke", arguments: {command, input},
  call_key}`. `input` is the person's verbatim text after the name, possibly
  empty, at most 4,096 bytes. `call_key` is required and validated as in §4.
  A repeat of `(carrier, call_key)` returns the stored reply byte for byte
  and never runs the command twice.
- Only a session-scoped route with neither `attributes.run_id` nor
  `attributes.flow_id` is admitted (`user_command::admitted`). Authority comes
  from the daemon's route stamp, not arguments or the call-mode declaration.
  Every other route is refused `user_command_not_admitted`. An unlisted
  command is refused `unknown_user_command {command}`; malformed requests
  are refused `invalid_request {field}`.
- `UserCommandReply` is `{state, text, job?}`. Providers emit `done`,
  `accepted` or `failed`; decoders read `state` open and show an unknown
  state's text. `text` is plain text with light markdown, at most 64 KiB;
  `job` is an optional opaque id. Bad command arguments yield `failed` with
  usage text, not a refusal. The first reply arrives within 5 s.
- Longer work replies `accepted`, which requires the `late_results` session
  capability. The provider writes zero or more non-terminal `progress`
  entries with `{text}`, then exactly one `result` whose `result` is a
  `UserCommandReply` in `done` or `failed`, under the same `(carrier,
  call_key)`. Replies, progress and final results are for the person only,
  never model history. Older consumers record and ack unknown kinds without
  retrying, so the added `progress` kind is safe for them.

## 4.3. Served presets

- `CatalogAnswer.presets` lists the names of the presets the provider
  serves. It appears only in the answer to a `tool.catalog` request without
  a `preset`, and is omitted when the provider serves none. Empty lists are
  omitted: old catalogs keep their bytes and digests. A present list is
  catalog content covered by `catalog_digest`, so a `digest_only` request
  without a preset detects a change to it. A `digest_only` answer still
  carries only `generation` and `catalog_digest`.
- Names are unique within the list, 1–32 bytes matching
  `^[a-z][a-z0-9_-]*$`, and the list has at most 16 entries. Every such name
  also passes subc-protocol's `validate_preset`, so it can be sent on a tool
  call unchanged. A list in the answer to a request that named a preset is
  malformed. `catalog::check_presets` refuses a malformed list as
  `invalid_request`: `presets` for too many entries or a list in a preset
  answer, and `presets[]` with `detail.preset` for a bad or repeated name. A
  consumer refuses such an answer as `invalid_answer`, as for any other
  malformed member.
- A caller sends `preset`, on `tool.catalog` or on a tool call
  (`ToolCallRequest.preset`), only to a provider whose preset-less catalog
  answer lists that preset (`CatalogAnswer::lists_preset`).
- An absent list means the provider serves no presets, so callers send it
  none.
- A provider must serve every listed preset, on `tool.catalog` and on tool
  calls, for as long as it lists it. It keeps refusing any other preset as
  `invalid_request {field: "preset"}`, as today.
- `test-vectors/tool-provider-v1/presets.json` pins catalogs with and without
  a list (the absent one is the `user-commands.json` catalog, byte for byte),
  valid lists, and malformed ones: a bad name, a duplicate, 17 entries, and a
  list in a preset answer.

Adoption. Providers declare first. A caller relying on the list, and so
sending no preset to a provider that lists none, needs every provider that
serves presets to declare its list. Until then, a caller may keep its
existing behaviour for a provider whose preset-less answer lists no presets.

## 4.4. Call keepalives and cancellation

- **Opt-in on both sides.** A provider lists `call-keepalive/v1`
  (`CALL_KEEPALIVE_CAPABILITY`) in its manifest's `capabilities.provides`.
  Consumers discover the promise through the daemon catalog. The capability
  promises both keepalives and stopping a call's work on CANCEL. A consumer
  declares the same capability among its route-bind consumer capabilities,
  just as it declares `held-reply/v1`. A provider sends keepalives only on a bind
  that declared it:
  older consumers may hand every PUSH to their progress callback.
- **Sending.** For a declaring pair, while a call's REQUEST has been accepted,
  no terminal frame has been sent and the call's work is advancing, the
  provider sends a PUSH on that call's correlation at least every 30,000 ms
  (`KEEPALIVE_INTERVAL_MS`). Work that stops advancing goes silent instead (see
  the next rule).
  Any PUSH on the call counts, including real progress. The defined keepalive
  body is exactly `{"kind":"keepalive"}` (`keepalive_body()`). A consumer resets
  its silence timer on any PUSH for the call. It never shows a keepalive as
  progress, records it in history or logs, or passes it to the model.
  `is_keepalive` recognizes only a JSON object whose `kind` is `"keepalive"`;
  extra members are allowed and ignored when recognizing a keepalive, but
  senders use the exact defined body.
- **Keepalives reflect advancing work.** A provider sends a keepalive only from
  the call's own work as it advances, for example at the points where that work
  already checks for cancellation. It must never send keepalives from a timer
  that runs independently of the work. A call whose work is stuck must go
  silent, so the 90-second silence window can detect it.
- **Work done by a child process.** For a call whose work runs in a child
  process, the advancing-work condition in the two rules above applies to the
  provider's supervision of that call, not to progress inside the child. The
  supervision loop checks whether the child has exited and handles
  cancellation; while it keeps doing those checks, it sends keepalives at the
  required interval, whether or not the child prints output or uses CPU. A
  timer may wake that loop, but no separate timer may send keepalives without
  it. A child's lack of output or CPU use does not by itself show it is
  stuck, and these keepalives say only that supervision continues, not that
  the child is making progress. Keepalives never extend the reply deadline,
  which bounds the runner's wait for the REQUEST's terminal frame; a
  qualifying held reply may let the child's work continue under the
  late-result rules. On CANCEL a declaring provider must stop the work running
  in the child: stopping supervision, the wait or the keepalives alone does
  not satisfy that. If supervision stops and no other PUSH or terminal frame
  arrives for the call, the runner gives up after the silence window; a
  stopped supervision loop, a lost task or a frozen provider can cause that
  silence, and the runner doesn't determine which.
- **End of keepalives.** Keepalives stop with the call's terminal frame. They
  do not apply to calls held past their reply (§5, §7), which retain their own
  late-result rules. A held first reply is already a terminal frame for the
  original REQUEST, so its later work is withdrawn with `tool.withdraw`
  (§5), never with CANCEL.
- **Silence.** For a declaring pair, no PUSH and no terminal frame for
  90,000 ms (`KEEPALIVE_SILENCE_MS`, three missed intervals) means the call is
  hung. The runner gives up, records `outcome_unknown` and never re-sends,
  exactly as for an expired reply deadline. Any PUSH resets this timer, not
  the reply deadline.
- **Deadline interaction.** Under §3 rule 1, a declaring pair uses the
  86,400,000 ms ceiling for a tool without `reply`, rather than the runner's
  fallback, because keepalives prove the call is alive. A declared `reply`
  still limits the call under the existing rules, including the fallback
  floor. `reply.max_ms` bounds the time until the REQUEST's terminal frame, and
  keepalives never extend it. A long-running tool sends that frame within the
  bound: a final answer, partial if need be, or, where the call qualifies, a
  held reply (§4.1) whose work continues under the late-result rules (§7).
  Keepalives cover legitimately long work, not unbounded work. The silence
  window and deadline
  are independent; whichever expires first ends the wait. If either side does
  not declare the capability, all deadline rules remain as before and there is
  no keepalive silence timer.
- **CANCEL on give-up, for every outstanding call.** When a runner stops
  waiting for a REQUEST that has no terminal frame yet, because of a deadline,
  silence, or cancellation of the run, it sends a subc CANCEL frame on that
  call's correlation. This applies whether or not either side declares
  `call-keepalive/v1`. A declaring provider must stop the call's work when
  CANCEL arrives; other providers should stop it too. A call held past its
  first reply has no outstanding REQUEST: a runner withdraws it with
  `tool.withdraw` (§5).
- **Late frames.** A provider may still send a terminal frame after CANCEL:
  its own reply can cross the CANCEL, or it may answer with a `cancelled`
  error, as the Rust and TypeScript subc clients do for a handler they cancel. A runner ignores every frame for a call it has already recorded
  as `outcome_unknown`. A late frame never becomes a second result, and the
  call is never re-sent. At-most-once execution is unchanged.

`test-vectors/tool-provider-v1/call-keepalive.json` pins the keepalive body,
recognition and deadline interactions. `reply_deadline_ms` remains unchanged;
`reply_deadline_ms_with_keepalive` adds the opt-in rule.

## 4.5. Model-visible size limit

Each tool result has a **model-visible size** and a **model-visible line
count**: accounting measures of the content a model reads. A result must be
**at most 51,200 bytes** (`result::MAX_MODEL_VISIBLE_BYTES`, inclusive) **and
at most 2,000 lines** (`result::MAX_MODEL_VISIBLE_LINES`, inclusive). Keeping
to both is a provider duty. Both are measured on the decoded, selected model
payload before rendering. They ignore wire whitespace and escape
spellings, and they aren't the size of the final model input.

The earlier 65,536-byte discard rule (llm-runner §11.3.1) also applies only
to the selected model payload. A provider cannot make a consumer that
serializes the whole envelope safe by keeping its visible text short.

**Select the model payload before measuring it.** The 51,200-byte and
2,000-line limits protect model context, not a program's copy of a result.
They never limit, erase, stringify or otherwise change `structuredContent`.
Transport and storage limits are separate. A program (including a Codemode
program) can use its own data without adding it to the model's input.
Negotiation (§4.1) determines the decoder, not permission to expose data.

- **A `tool-result/v1` reply** (`result::model_visible_bytes`): the UTF-8
  length of each text part's `text`, plus the canonical JSON length of each
  part of an unknown type. Image parts don't count, `alt` included, and
  neither does `structuredContent`, which consumers never show a model. A held
  first reply is measured the same way, on its interim `content`; `held.reason`
  and `held.detail` don't count.
- **A legacy reply**, including an opted-in tool on a route without the
  matching declaration: first apply the adapter's ordinary model-facing
  selection, regardless of size, success or failure. For a tool envelope,
  select the visible parts of `content`, never the wrapper or its sibling
  fields. An adapter whose established legacy format selects an `output`
  string first keeps that priority, even when both fields exist. It passes
  only that selected string to the limits. This is not a fallback from
  malformed `content`: never switch fields because decoding failed, the
  reply grew or program data changed. Other adapters do not acquire an
  `output` path. Never fall back to `structuredContent`, even if
  there is no text. Preserve valid empty and media-only results. If the
  envelope has no valid model payload, report a fixed error without quoting
  the body: `Tool returned no model-facing content.` This is not permission
  to accept a malformed negotiated reply or upgrade an unnegotiated call.
  Reject a malformed or unsupported legacy part without dumping its fields.
  For parts that only the host's existing adapter supports (such as audio,
  images without dimensions or embedded resources), pass that adapter the
  `content` array, never the outer reply. Capture media as usual and apply
  both limits to all selected text together, including resource text. Do not
  serialize unsupported parts or use program data to fill a missing part.
  Measure selected parts as above. Measure a plain string as decoded UTF-8.
  Canonical JSON length applies only to a standalone value whose documented
  model representation is that JSON, never to a tool envelope.
  The adapter knows which it expects **before** reading the body. On a tool
  envelope path, `{}` and `{"structuredContent":{"matches":42}}` both lack
  model output, even without `isError`. Neither is a standalone JSON result.
- **A late result** (§7): the entry's result payload, measured by the rule for
  its format. An entry without a payload, such as `not_started` or `expired`,
  has nothing to measure.
- **A refusal** (an `ERROR` frame): the UTF-8 length of its `message`. Neither
  helper takes a refusal body.

The line count uses the same parts (`result::model_visible_lines`,
`legacy_model_visible_lines`). A text's lines are its `\n` characters, plus
one when the text is non-empty and doesn't end with `\n`. Only `\n` ends a
line: in `\r\n` the `\r` is an ordinary byte of the line, so CRLF text counts
the same lines as LF text. An empty text has no lines. A `tool-result/v1`
reply counts the lines of each text part, plus one line for each part of an
unknown type (its canonical JSON has no line breaks). Image parts and
`structuredContent` don't count. Count decoded line breaks in selected legacy
text, not the escape sequences in the wire JSON. Only an explicitly selected
canonical JSON value counts as one line. A refusal counts the lines of its `message`.

Canonical JSON length is the byte length of the value's RFC 8785 (JCS)
serialization, the canonical form `schema_digest` also uses. Its number and
string formatting match ECMAScript's `JSON.stringify`, so an implementation
in any language computes the same count.

**The provider's duty.** A provider keeps every result within both limits by
shaping large output itself: paging it, summarizing it, or saving it to a
file and returning a pointer the model can follow. Shaped output says so, and
it tells the model how to read the rest: the next page, the saved file, or the
call that continues. A provider never presents shortened output as complete,
and it keeps the recovery text inside the limits, so a consumer's cut never
removes it. `result::validate`
doesn't check this limit. It checks the reply's shape and §4.1's separate
serialized-reply bound for `tool-result/v1` bodies (strictly under 3 MiB),
which limits transport, not what a model reads.

**Consumers.** Whether and where a consumer enforces the limits is up to its
own contract: only the component that turns provider content into model input
may. llm-runner's runners cut what still exceeds them, as a backstop: they
keep the start, add one note, and keep the call's execution state (llm-runner
§11.3.1). The cut applies only where a result is handed to a model. A module
that calls another module's tool and reads the reply itself (a program, a
flow, a shim) gets the provider's payload unchanged. A consumer never sends a
call again because of its size.

One consumer case needs its own measure. A consumer that requires every reply
on its routes to be an MCP `CallToolResult`, and fails any other body as
malformed, shows a model only that result's `content`. It measures such a reply
with the `tool-result/v1` rule above, which uses the same member names. This is
size accounting only: it doesn't make the body a `tool-result/v1` body, and a
consumer that doesn't require that format measures legacy bodies by the legacy
rule.

`test-vectors/tool-provider-v1/model-visible-size.json` pins the measure for
the listed `tool-result/v1` replies and legacy bodies, including number
formatting, and the size of a single text part at, one byte past and two bytes
past the limit. It also pins the line count: LF, CRLF and lone-CR text, a
missing final newline, empty text, several text parts, an unknown part, an
excluded image, and a text at, one line past and two lines past 2,000 lines.
It doesn't cover refusals or late-result selection.

## 4.6. Handing back a waiting call: `call-yield/v1`

A provider serving `tool.yield` declares `call-yield/v1` (`CALL_YIELD_V1`)
in its manifest's `capabilities.provides` and lists the op in `role.describe`.
It tags each tool that can hand back with the catalog tag `call.yield/v1`
(`CALL_YIELD_TOOL_TAG`, §3). The tag says this tool can hand back; the
hyphenated manifest capability says the provider serves `tool.yield`.
The consumer opts in separately on each route by declaring `call-yield/v1`
in `route.open.consumer_capabilities`, beside `tool-result/v1` and
`held-reply/v1`. A yieldable call also has a `call_key`, uses
`result_format: "tool-result/v1"`, and its provider declares `late_results`.
Neither the manifest declaration nor a bind declaration alone is enough.

The request is `{name: "tool.yield", arguments: {call_key, reason}}`
(`call_yield::YieldArguments`). It has no top-level `call_key`, just like
`tool.withdraw`. `reason` is an open nonempty snake_case string;
`person_message` means the person sent a steer. `urgent_notice` means the
session's scope owner delivered a message it marked urgent (llm-runner §9.23).
A provider answers both the same way: it may hand the waiting call back and
deliver its result later as a late result. A provider that does not support a
reason answers `not_yieldable`. `parse_yield_request` reuses withdraw's envelope and
target-key checks. Malformed requests receive terminal
`invalid_request` route errors naming the field.

Only the call's carrier may yield: the attested principal that raised the
call, on that route or, for a held release (§4.6.1), on a fresh route under
the same carrier and scope. The call is looked up only under the caller's own
carrier key and the route's scope, where a later epoch is as good as the call's
own (§5); anything else answers `unknown_call`. An owner
cannot yield another carrier's call. No new caller route-error codes are added.

Answers are bare values (`call_yield::YieldAnswer`), not route errors:

- `{answer: "accepted"}` promises the call's final frame within 5 seconds of
  acceptance (`CALL_YIELD_DEADLINE_MS`). Accept only if that promise can be met.
- `{answer: "not_yieldable", reason?}` means the call cannot hand back now.
- `{answer: "unknown_call"}` means no open call under that key for this carrier
  on this route, or, for a held release (§4.6.1), no open hold under that key
  for this carrier and scope. It covers a repeat or a yield after the final
  frame and changes nothing. An accepted yield is not accepted again.
  - [pinned] A provider writes a call down before its handler waits for
    anything, so that a yield that arrives after the call on the same route
    finds it.

After `accepted`, the final frame is either the real result if ready, an
ordinary final result handing work to the provider's own background mechanism
(whose completion arrives as its own notice), or a held reply with
`held: {reason: "running", yielded: true}`. `held.yielded` is a new optional
boolean, omitted on binds not declaring `call-yield/v1`; true means this held
reply answers a yield. Such a held reply settles through `late_results` (§7)
like any other held reply. Yielding never cancels the work. There is no
`tool.cancel` operation.

### 4.6.1. Releasing a held call: `held-release/v1`

A `tool.yield` under §4.6 hands back a call its consumer is still waiting on
live. A *held* call already got its final frame, a held reply (§4.1), and its
consumer waits for its terminal late entry (§7). This subsection is an opt-in
exception to §4.6 that lets a person's message release such a call. No
existing declarer takes a new obligation.

- **Opt-in.** A provider that can release a held call declares
  `held-release/v1` (`HELD_RELEASE_V1`) in its manifest's
  `capabilities.provides`, beside `call-yield/v1`. A consumer opts in on each
  route by declaring `held-release/v1` in `route.open.consumer_capabilities`,
  beside `call-yield/v1`, `tool-result/v1` and `held-reply/v1`;
  `consumer_reads_held_release_v1` checks all four. Without both the
  provider's and the route's declarations, a `tool.yield` for a held call
  keeps the §4.6 answer, `unknown_call`.
- **Eligible call.** Its first reply was a held reply. Its hold is open: no
  terminal late entry is recorded for it and no withdrawal of it was
  answered. Its held reply did not answer a `person_message` or
  `urgent_notice` yield. A call held after accepting a `runner_restart` yield
  stays eligible.
- **Request.** `tool.yield {call_key, reason}` as in §4.6, with reason
  `person_message` or `urgent_notice`. A `runner_restart` yield for a held
  call answers `unknown_call`. Any other reason answers `not_yieldable`, as in
  §4.6. The consumer sends it on a fresh route under the call's own module,
  carrier and scope. The provider looks the call up only under the route's
  attested principal as carrier and the route's stamped scope, exactly as
  §4.6 does; anything else answers `unknown_call`. No new route-error codes
  are added. If the scope's epoch rose while the call was held, the consumer
  asks under the later one, by the rule of §5.
- **Answers** (`call_yield::YieldAnswer`):
  - `{answer: "accepted"}`: within 5 seconds of acceptance
    (`CALL_YIELD_DEADLINE_MS`), the provider durably records the call's one
    terminal late entry, of kind `result`. Its result is a plain final tool
    result, for example "still running in the background as task X", with
    **no `held` member**. The provider then publishes `late_result_ready.v1`
    as for any settled held result (§7). No later late entry follows for that
    call. The work keeps running under the provider's own background
    mechanism, and its outcome reaches the session only as the provider's own
    notice. A provider answers `accepted` only if it can deliver that notice
    to the session itself: it is a plan sender with notice authority and
    holds a session-addressed bind. Otherwise it answers `not_yieldable`.
  - `{answer: "not_yieldable", reason?}`: the call was found but can't be
    released now. Nothing changes.
  - `{answer: "unknown_call"}`: no open hold under that key for this carrier
    and scope. This covers a call never held, one already settled (its
    settled entry stays its one terminal entry), one already released, and
    one whose withdrawal was answered. Nothing changes.
- **Ordering.** Release, real completion and withdrawal are serialized per
  call, and the first to commit decides. Withdrawing a released call (§5)
  answers `completed` with the release result (`result_retained: true`) and
  stops nothing. Stopping the turn doesn't stop released work;
  `tool.stop_session` (§5.1) stops it, as it stops any background work.

`test-vectors/tool-provider-v1/held-release.json` pins the four-declaration
bind gate, the requests and answers, and an accepted release's late entry.

## 5. `tool.withdraw`

Served by a provider that can hold a call past its reply.
This includes a call whose first reply carries `held` (§4.1,
`held-reply/v1`); the marker changes neither withdrawal nor caller policy.

- The request is `{name: "tool.withdraw", arguments: {call_key, carrier?,
  scope?, reason?}}` (`WithdrawArguments`). It has no top-level `call_key`; one that is
  present is refused as `invalid_request {field: "call_key"}`. A malformed
  `arguments.call_key` is refused as `invalid_request {field:
  "arguments.call_key"}`.
- The record is keyed `(carrier, call_key)`; the carrier is the principal
  that raised the call.
- Caller rules (`resolve_carrier`, `check_record_scope`). Each failure is a
  **route error**, never an answer, and terminal for the caller:

  | Situation | Route error |
  |---|---|
  | `arguments.scope` present and not the route's stamped scope | `withdraw_scope_mismatch` |
  | a caller other than the scope's owner names a carrier other than itself | `withdraw_carrier_mismatch` |
  | the scope's owner names no carrier and holds no call of its own under the key | `withdraw_carrier_required` |
  | the record found is under a scope with another owner or ref than the route's stamp, or under a later epoch | `withdraw_not_permitted` |

  - A caller other than the scope's owner is the carrier: the record is keyed
    on the route's stamped principal, and `arguments.carrier`, if present,
    must equal it. Naming anyone else is `withdraw_carrier_mismatch`, whether
    or not the caller carries calls of its own, so `withdraw_not_permitted`
    is reached only through the record's scope.
  - The scope's owner may withdraw any carrier's call by naming
    `arguments.carrier`. An owner that is also the carrier is treated as the
    carrier: `carrier` is optional and must match if present. An owner
    naming no carrier that holds no call of its own under the key gets
    `withdraw_carrier_required`, not `unknown_call`.
  - On an unscoped route, only the carrier may withdraw, keyed on the route's
    principal.
  - [pinned] **A later epoch of the same scope may withdraw.** A scope's epoch
    can rise while a call waits for a person, for example because the project's
    folders changed. The daemon then opens no route under the call's own epoch
    any more. So a route whose stamp has the record's owner and ref and the
    record's epoch or a newer one is as good as the call's own. An earlier
    epoch is refused, and so is an unscoped route for a scoped call, and the
    other way round. The caller asks under the call's own epoch first. If the
    daemon refuses that route because the epoch has ended, and holds the same
    owner and ref live at a later one, the caller asks under that one. The call
    itself is never sent again under another epoch.
    A provider before 0.15.43 answers `withdraw_not_permitted`, which is final
    as before.
- The reply is a `RESPONSE` whose body is the answer (`WithdrawAnswer`):
  - `{answer: "withdrawn"}`: the action is guaranteed never to run;
  - `{answer: "already_started", outcome: "<code>" | "unknown"}`;
  - `{answer: "completed", result: <recorded reply>, result_retained: true}`,
    or `{answer: "completed", outcome: "<code>", result_retained: false}`;
  - `{answer: "refused", reason: "denied" | "expired" | "scope_ended" | <open>}`:
    the original call was refused before dispatch and will never run, for
    every reason including an unknown one. It does not mean the withdrawal
    itself was refused; a refused withdrawal is a route error (above). Here
    `expired` means the call's approval window passed, unlike the late entry
    kind `expired` (§7), which means an unacked result aged out;
  - `{answer: "unknown_call"}`: no record has that `(carrier, call_key)`. A
    provider answers this for a key it never held, and never refuses such a
    key (the caller checks aside). It never means "not sent".
- The answer is read from the stored record, so it is identical, byte for
  byte, for every permitted caller and every repeat.
- **Why the caller withdraws** (added in 0.15.50). `reason` is an open, nonempty snake_case word. It changes neither the
  answer nor who may withdraw, and a provider that doesn't know the member or the word acts as without it. The known word
  is `person_stopped` (`withdraw_reasons::PERSON_STOPPED`): a person stopped the agent or the run that raised the call.
  - A provider that knows it closes the question to the person that this call waits for, and says there that the person
    stopped it, not that it expired. An answer that comes afterwards allows nothing, also not the same action in a later
    call.
  - The question stays open for a call of another run that waits for the same answer.
  - Without this word, a provider may keep a question open after the call is withdrawn, so that the answer serves the
    same action in a later call. The withdrawn call itself never runs.
  - **A provider ignores a member of `arguments` that it doesn't know.** Some providers from before 0.15.50 refuse one with
    `invalid_request {field: "arguments.reason"}` and then withdraw nothing. A caller that gets exactly this refusal sends
    the same withdrawal once more without `reason`; the stop itself must never fail because of the word.
- The caller policy (`caller_verdict`):

  | Reply | Caller concludes | Retries |
  |---|---|---|
  | `withdrawn`, `refused` | the call never ran | no |
  | `completed` | the call ran | no |
  | `already_started` with an outcome | that outcome | no |
  | `already_started`, `unknown` | `outcome_unknown` | no |
  | `unknown_call` | no record exists now for that `(carrier, call_key)`; nothing about whether it was sent or ran | no |
  | any other `answer`, or a body that is not an answer | final, unclassified; recorded verbatim | no |
  | `withdraw_not_permitted` and the three errors above | terminal refusal | no |
  | `withdraw_pending {retry_after_ms?}` | withdrawal accepted, stopping not yet confirmed; withdrawal stays owed | yes |
  | a transient route refusal: `scope_not_synced`, or any code subc itself retries (`module_reloading`, `module_warming`, `target_unavailable`, `module_timeout`; `errors::is_transient`) | nothing yet | yes |
  | any other route error | terminal refusal | no |

- `errors::is_transient` is for `tool.withdraw` and for opening a route. It proves nothing about a `tool.call`
  that was already sent, because a provider can answer the same code after it started. Such a call may be sent
  again only after an error that the service itself wrote with `module_reloading`, `unknown_channel` or
  `stale_route_epoch`, after a trusted `route_busy`, or after a refusal that this contract or the provider's own
  defines as "never started". Every other error of a provider is the call's result.
- [pinned] `withdraw_pending` is a provider `ERROR` refusal for
  `tool.withdraw`: the provider accepted the withdrawal but cannot yet
  confirm the call stopped, because its task is still alive or it cannot
  check yet. `errors::is_transient` returns true. The optional
  `detail.retry_after_ms` is an unsigned millisecond delay hint. A caller
  waits at least 1,000 ms and at most 60,000 ms: clamp the hint to that range,
  or use its own backoff within the same bounds when no hint is present.
  The withdrawal remains owed until a definitive answer. A provider must
  not use this refusal for a call known to have finished or never existed;
  those keep their existing answers. Readers first: callers recognize it as
  retryable before providers send it. Older callers treat an unknown code
  as final, as before. `test-vectors/tool-provider-v1/withdraw-pending.json`
  pins the refusal and delay bounds.

## 5.1. Session-wide stop: `stop-session/v1`

A provider offering `tool.stop_session` declares `stop-session/v1`
(`STOP_SESSION_V1`) in its manifest and lists the op in `role.describe`.
This is a per-provider capability, not a catalog tag. A consumer invokes it
only on that provider's session-bound route (§1.1):
`{name: "tool.stop_session", arguments: {request_id}}`.

The request ID is 1–128 printable ASCII characters. No request body carries
session addressing or authority. A route without a session bind receives a
terminal `invalid_request` naming `route`. Every unknown argument, including
`session`, receives terminal `invalid_request` naming `arguments.<member>`.
The op is a control operation answered at once and never held. A top-level
`call_key` is refused with terminal `invalid_request` naming `call_key`.
`stop_session::check_request` validates the request; the provider must use
only the requesting route's attested key
for its work lookup. The key includes the principal as well as both bind
strings, so only the runner that started the work can stop it.

The provider stops or pauses everything it runs for that session: active and
handed-back calls, background tasks, and work started on the session's behalf,
including remote builds. It never touches another session or principal.
The operation is idempotent under that session key and `request_id`: a repeat
stops nothing new, including work started after the first request. A runner
stores its reply only once every provider has answered (llm-runner/v1
§9.22), so after a runner restart the same `request_id` can arrive again
minutes later. A provider therefore remembers each `request_id` under its
session key for at least 10 minutes after the first request. The record may
live in memory: after the provider itself restarts, a repeat is handled as a
first request.

The reply is `{items: [{kind, id?, label, outcome, reason?}], more?}`
(`stop_session::StopSessionReply`). `kind` is an open nonempty snake_case
string, for example `shell`, `remote_build`, `program`, `call`, `worker` or
`consult`. `id` is an optional work identifier. `label` is safe short display
text of at most 120 characters, never a full command line or a secret.
`outcome` is open; defined values are `stopped`, `paused` (resumable work),
`already_finished`, and `could_not_stop`, which requires a `reason`.
Return at most 64 items; when others are omitted, `more` is their count.
Unknown kinds and outcomes are preserved by consumers.

Answer promptly, never with a held reply. Work that cannot stop in time is
reported as `could_not_stop`, not allowed to hold up the reply. A runner's
session-wide operation has one total 15-second budget
([llm-runner/v1 §9.22](../cortexkit-role-llm-runner/CONTRACT.md#922-stop_all-stop-the-sessions-work)),
not a fresh budget per provider. Ordinary Stop is unchanged:
ending a turn does not invoke this operation.

## 6. Approval execution on the provider

A provider that executes approval-gated calls itself moves each through four
durable states, each synced before the step it permits: Prepared,
Authorized, DispatchStarted, Settled.

- A call that is Prepared, or Authorized without DispatchStarted, when the
  provider restarts is settled as not started and is never dispatched, even
  if it is approved later; running the action needs a new call. The provider
  reports it to the call's custodian as a `late_results` entry of kind
  `not_started` with `reason: "restart_before_dispatch"`, and `tool.withdraw`
  for it answers `withdrawn` or `refused`.
- A call that had started when the provider restarted reports what the
  provider observes of it; when it cannot tell whether the call settled, it
  says `unknown`, never a guessed success. It is never re-sent.
- **A held call whose scope ends.** This applies to every call a provider
  holds past its first reply under a scope (§4.1, §5), whatever its held
  reason, including `running`. Its dispatch boundary is DispatchStarted, the
  durable point after which sending may have begun; a provider that holds
  calls without an approval step records that point the same way.
  - **What counts as the scope ending.** Only one of these, for the call's
    scope `(owner, ref, scope_epoch)`:
    - `route.closed {reason: "scope_ended"}` on a route stamped with that
      scope;
    - a `scope.describe {owner, ref}` answer with `status: "ended"` and
      `scope_epoch` equal to the call's (subconscious `docs/scopes.md`, §5).
    A route that closes for any other reason (a restart, a rebind, a dropped
    connection), or a `scope.describe` answer of `not_live`, is not by itself
    evidence that the scope ended and does not trigger this rule. Restart
    recovery (above) still applies.
  - **Before DispatchStarted:** once the provider observes the end, it
    settles the call as not started and never dispatches it, even if the
    person approves afterwards. Running the action needs a new call. The
    provider records a `late_results` entry of kind `not_started` with
    `reason: "scope_ended"` (§7). A `tool.withdraw` request for it that
    passes the caller checks above answers `refused` with reason
    `scope_ended`; route errors for callers are unchanged.
  - **At or after DispatchStarted:** scope end never reclassifies the call
    as not started, because sending may have begun. Whether the provider
    stops the work, for example by killing it, is the provider's policy, and
    stopping does not undo effects already made. It reports what it observes
    as a terminal `result` entry, with outcome `unknown` when it cannot tell
    how the call ended, never a guessed success.
  - **Delivery.** Entries reach the call's custodian through `late_results`
    (§7), under that section's pull, retention and per-custodian rules. This
    rule adds no other delivery path, and gives no timing guarantee for work
    the provider lets finish.
  - A call held on an unscoped route has no scope to end and is unaffected.
  - This settles the call, not anything a person was asked about. A card
    filed for the call is not withdrawn by this rule. If answering it grants
    standing permission that outlives the scope, the provider may leave it
    open; an answer still never runs the settled call.

## 7. Late results

A provider that settles calls later declares the `late_results` session
capability. The custodian is always the carrier, the principal that raised
the call, including a call raised inside a run whose scope another principal
owns. For example, a runner collects late entries for calls it raises inside
a scope owned by another principal. The custodian pulls; the provider never pushes, and serves an
entry only to a caller whose verified principal is its custodian.
For a held first reply (§4.1, `held-reply/v1`), a terminal entry of kind
`result`, `not_started` or `expired`, not the interim `content` or a `held`
update, is the call's answer, correlated by `(carrier, call_key)`.

- Request: `late_results {since: cursor | null, limit?}`
  (`LateResultsRequest`). `since: null` reads from the start.
- Reply: `{entries, cursor: {provider_incarnation, seq}, more: bool}`
  (`LateResultsReply`). `more` says entries beyond `limit` are waiting.
  `provider_incarnation` is an opaque string that changes on every provider
  start; `seq` is a `u64`, `0` before any entry; `limit` is a `u32`.
- Entry (`LateEntry`): `{kind, owner, ref, scope_epoch, custodian, call_key,
  invocation_id?, event_id, settled_at, reduced, result? | outcome?}`, plus
  `reason` on a `not_started` entry or `held` on a `held` entry.
  - `kind` includes `result`, `not_started`, `expired` and non-terminal `held`, decoded open. An entry of
    an unknown kind is recorded and acked like any other, never retried.
  - `not_started` carries `{call_key, event_id, settled_at, reason}`; `reason`
    is an open string. Its defined values are `restart_before_dispatch` and
    `scope_ended` (§6); a consumer treats any other value the same way, as a
    call that never ran.
  - `reduced: true` means the provider kept only the outcome, in `outcome`,
    rather than the full result.
  - `call_key` is qualified by the carrier; `invocation_id` is present only
    for an onward request.
  - `event_id` is deterministic: the same late result always carries the same
    `event_id` across restarts and lost acks.
  - `settled_at` is milliseconds since the Unix epoch (`u64`). `reduced`
    defaults to `false`. On a `held` entry, `settled_at` is when the stated
    reason took effect, not when the call settled.
  - Every entry, of any kind including an unknown one, carries `owner`,
    `ref`, `scope_epoch`, `custodian`, `call_key`, `event_id` and
    `settled_at`, because the caller's dedupe key needs them. An entry
    missing one does not decode.
- Held-reason updates (`kind: "held"`) carry `held: {reason, detail?}` and
  all the common identity and time members above. `reason` has exactly the
  held-first-reply snake_case grammar (§4.1), remains open, and unknown reasons
  are kept. `detail`, if present, must be an object; explicit `null` and every
  other non-object are malformed. A held entry carries no `result` or `outcome`
  member, even with a null value, and must not carry `reduced: true`.
  `LateEntry::held()` exposes the payload as `result::HeldReply`;
  `LateEntry::new_held` constructs an update and `LateEntry::validate` checks
  constructed updates. Decoding refuses malformed held entries. Other kinds
  keep their existing decoding behavior.
  - **Readers opt in first.** A provider may send a held update only for a call
    whose first reply was held, and only when that call's route bind declared
    **all three** of `held-update/v1`, `held-reply/v1` and `tool-result/v1`.
    `HELD_UPDATE_CAPABILITY` names the new capability;
    `consumer_reads_held_update_v1` checks the bind declarations. Per-call
    arguments and `call_mode` do not grant support. On every other bind the
    provider sends no held updates. A decoder using the 0.13.2 `LateEntry`
    shape keeps the payload and classifies the kind as `Unknown("held")`, but
    its consumer may still treat any late entry as the answer, so open
    decoding alone is not permission to send one.
  - A held update does not settle the call. Record and ack it like any other
    entry, with its own deterministic `event_id`: restarts and lost acks replay
    the same id, while distinct updates have distinct ids. Several updates are
    allowed, including `consent`, then `running`, then `consent` again.
  - Consumers apply updates in cursor order. A call counts as waiting on a
    person only while its latest stated reason is a person-wait reason
    (`result::is_person_wait`). A `running` update moves it to plain running
    from its `settled_at`. A terminal `result`, `not_started` or `expired` ends
    the call regardless of the last reason. Time budgets are consumer policy;
    this contract prescribes no duration or budgeting algorithm.
  - `test-vectors/tool-provider-v1/held-update-v1.json` pins the sequence,
    held payloads, malformed entries and route-bind gate.
- [pinned] **Which entry belongs to a call.** The provider stamps an entry with
  the scope of the route that the call came in on, and never changes it. The
  consumer therefore records, before it sends a call, the `scope_epoch` of the
  route that it sends it on, not the one that the session or the run began
  with: a scope's epoch can rise in between, for example when a Fonso comes
  back from the archive.
  - `call_key`, `owner` and `ref` have to be those of the call, and
    `scope_epoch` the recorded one.
  - A call that an older version sent may have no epoch of its own on record,
    only the one that the session or the run began with. For such a call, an
    entry's `scope_epoch` may be any from that one up to the latest one that is
    confirmed for the same scope, both included. Confirmed means: a route that
    the consumer itself opened on this scope carries it, or the service's
    `scope.describe` says `live` with it. When the session knows its flow, run
    and agent, the stamp has to name the same ones. `ended` confirms nothing: it
    has no stamp, and a scope's name can come back for something else. Neither
    does a number that only the entry names. While neither is to be had, the consumer
    leaves the entry unacked. When the service says that the scope isn't there
    although its owner has synced, or that nobody owns it any longer, nothing can
    confirm the number any more, and the next rule counts.
  - An entry that names a waiting call of the same provider and program, but not
    its chat (`owner`, `ref` or `scope_epoch`), ends the wait as
    `outcome_unknown`: the command may have run. Its content is shown to neither
    the person nor the model, and the command isn't sent again. This holds for a
    terminal entry only. A `held` entry ends no wait, and a call that has ended
    stays as it is. A call that was handed back early (§4.6) and still owes the
    model its final notice counts as waiting: its interim result stays, and the
    notice says `outcome_unknown`.
  - An entry whose `call_key` no waiting call has is recorded and acked as
    before.
- Ack: `late_results.ack {through: cursor}` (`AckRequest`), per custodian,
  answered with an empty `RESPONSE` body `{}`.
  Each custodian has its own cursor and acks only its own entries.
- A cursor from another provider incarnation, or past the entries the
  provider has, is refused `cursor_incarnation_changed` (`check_since`). The
  caller re-reads from `null` and deduplicates on `(provider, custodian,
  call_key, event_id)` (`IntakeKey`).
- Retention: an unacked result is kept until acked or 24 h after it settled,
  and a scope ending does not delete it. On expiry an `expired` entry stays
  until acked. At most 1,000 unacked results per session and 1,000 expired
  entries per scope owner are kept, oldest dropped first.

### Late-result-ready wake-up notice

After durably recording a settled held result (`held-reply/v1`, §4.1), the
provider publishes a `late_result_ready.v1` bus notice:

- **Subject:** `event.<provider module id>.late_result_ready.v1.<reader>`.
  `<reader>` is the held entry's custodian with its `reserved:` prefix removed.
  An entry whose custodian is not a valid `reserved:<module id>` gets no notice.
- **Payload:** the raw message payload is inline compact JSON, never a claim
  check (no empty body plus digest):
  `{"call_key":"<the held call's call_key>","outcome":"<outcome>"}`.
  Producers emit exactly these two members in this order. `call_key` keeps
  the existing bounds in §4. `outcome` is `ok`, or the settled error code (the
  protocol error `code` or the tool's `errorCode`), or `unknown`. Readers treat
  `outcome` as an open string and ignore unknown members.
- **Hint only:** the notice carries no result body. The reader fetches the
  result, and acks it, through `late_results`. A reader must still reconcile
  through `late_results` when it starts, because a notice can be missed.
- **`Nats-Msg-Id`:** `<event_id>:<reader>`, where `event_id` is the provider's
  stable id for that settlement (for example its call-ledger event id).
  Republishing the same settlement reuses the id, so the stream's duplicate
  window drops repeats.
- **When:** once per settled held result, after the settlement is durably
  recorded. A failed publish may be retried. After a restart a provider may
  republish, with the same msg ids, entries the reader hasn't acked yet (`seq`
  above its `through_seq`). It must never announce an entry the reader already
  acked. Readers tolerate duplicates, and a notice whose entry they already
  consumed.

`LATE_RESULT_READY_EVENT` and `LATE_RESULT_READY_VERSION` name the event and
version. `LateResultReady` carries the two payload members; `validate()` checks
the existing `call_key` bounds and a non-empty outcome. The
`late_result_ready_reader` helper derives the reader from a custodian principal,
and `late_result_ready_msg_id` builds the message id from `(event_id, reader)`.
`test-vectors/late-result-ready-v1/` pins subjects, message ids and exact payload
bytes for success, an error code and an unknown outcome.

### 7.1. Opt-in reply custody

`reply_custody` adds no delivery path: it builds entirely on `late_results`.
The session capability requires `late_results` and `call_key` (§3); the route
opts in at bind. Nothing changes for routes that do not opt in.

- **Recording.** On an opted-in route, every keyed call's terminal outcome is
  also written as a `late_results` `result` entry for its custodian, whether
  or not a direct reply was sent. This covers immediate replies, held calls
  (as today), and refusals after dispatch. The custodian acknowledges through
  `late_results.ack` only after its own store has durably committed the
  outcome. Existing retention applies: kept until acknowledged, or 24 h,
  with §7's existing bounds and expiry rules unchanged.
- **A closed route.** If it closes for any reason other than scope end (§6),
  a keyed call on an opted-in route is not cancelled. It runs to its end
  under the provider's own limits, and its entry is written. Stop, the cancel
  operation, withdraw and scope end still apply exactly as now.
- **Provider restart.** A keyed call the provider had started when it
  restarted gets an entry with the observed outcome, or `unknown`, as §6
  already requires. It is never re-run. Prepared and Authorized calls that
  never reached DispatchStarted retain §6's `not_started` rules.
- **Dedupe.** The custodian keys terminal outcomes on `(provider, call_key)`.
  When the direct reply arrived first, it acknowledges the entry without
  applying it again. This outcome-level dedupe does not replace §7's
  event-level `IntakeKey` for cursor replay or non-terminal updates.
- **Re-dispatch under a fresh key.** Nothing forbids a runner from
  re-dispatching a call it chooses to re-run under a new key. That is a new
  call, with its own custody, and a provider never treats it as a repeat of
  the old key. The carrier never reuses a `call_key` (§4's uniqueness rule).
- **Pure tools.** A provider may leave out custody entries for direct
  replies to calls whose tool the run's frozen catalog declares
  `execution_mode: "pure"`. It may also stop such a call when its route
  closes. Omission requires a direct terminal reply actually written to the
  route before it closed, to the provider's own best knowledge; the provider
  cannot know whether the custodian committed it. Without that direct reply,
  an entry is still required, though the Pure custodian never waits for it.
  The exemption covers direct replies only: a Pure call answered as
  held still writes its late result, as today, including its stopped outcome
  if the provider stops it on route closure. `execution_mode` is read from
  the catalog as frozen for the run, never the live catalog, so a catalog
  change cannot make an outstanding call re-runnable.
  The custodian never waits for an entry for a Pure call. After a restart it
  may re-dispatch such a call at once under a fresh key, or answer
  `outcome_unknown`. If the original key's entry arrives first, it uses it
  and does not re-run. If it arrives later, it acknowledges and ignores it.

`reply_custody::entry_required` and `survives_route_close` take the frozen
catalog entry and make these decisions without I/O. A false custody decision
for a Pure direct reply permits omission, not a prohibition on keeping it.
`test-vectors/tool-provider-v1/reply-custody.json` pins the decisions and
execution-mode catalog shape.

## 8. Crash harness and kill points

Implementations supply a `cortexkit-role-harness` `Harness`. The suite calls
`kill_at` once per point in a run, each time on a module it spawned on a fresh
state root, and never kills one trigger at several points; `CrashDriver`
refuses anything else. This role's kill points (`points.rs`):

| Point | Durable state after the kill | Used by the v1 suite |
|---|---|---|
| `Prepared` | the held call and its filed question, nothing authorized or sent | yes |
| `Authorized` | the approval decision recorded, nothing sent | yes |
| `DispatchStarted` | sending may have begun | `reply_custody_restart` fixture, when declared |

A provider whose approval state lives in a store where truncation is not
meaningful (SQLite, say) reaches these points with a fault hook followed by a
real process kill, and declares that.

## 9. Conformance suite

Crate `cortexkit-role-tool-provider-conformance`. A provider runs it in its own
CI against its real module over a real route; never against a double.

| Case | Requires |
|---|---|
| `session_notices_describe` | exact `session-notices/v1` in live `role.describe.capabilities`; otherwise N/A |
| `catalog_notice_templates` | —; declarers answer the flag with a present bounded list, unasked answers omit it, and non-declarers refuse it naming `notice_templates`; no slot, composition or runner behavior checks |
| `role_describe_shape`, `role_describe_cacheable` | — |
| `catalog_schemas_flat`, `catalog_schemas_portable`, `catalog_reply_valid`, `catalog_modes_valid`, `catalog_emits_events_boolean`, `catalog_schema_digest_stable`, `catalog_digest_only`, `catalog_unknown_preset_refused` | — |
| `catalog_model_malformed_refused` | `tool-catalog-model/v1` advertised in `role.describe` |
| `catalog_tools_narrowed`, `catalog_tools_refused` | `tool-catalog-tools/v1` advertised in `role.describe` |
| `catalog_direct_narrowed`, `catalog_direct_refused` | `tool-catalog-direct/v1` advertised in `role.describe` |
| `catalog_text_override_applied`, `catalog_text_override_refused` | `tool-catalog-text-override/v1` advertised in `role.describe` |
| `catalog_listed_presets_served` | `presets` listed in the live preset-less catalog answer |
| `call_mode_matches_catalog` | `call_modes` (restricted tool probe and routes with known bind modes) |
| `system_text_digests_match_text`, `system_text_preflight_digest_stable` | `system_text` |
| `system_text_preset_optional_served` | `system_text`, `system_text_optional_preset` |
| `system_text_default_served` | manifest fact `system-text-default/v1` (subject flag `SystemTextDefault`) |
| `catalog_disabled_tool_absent`, `call_disabled_tool_refused_by_name` | `disable_tool` |
| `terminal_frame_on_success`, `terminal_frame_on_refusal` | — |
| `tool_result_v1_valid` | a catalog tool declaring `result_format: "tool-result/v1"` |
| `tool_result_legacy_route_unchanged` | a catalog tool declaring `tool-result/v1`, `legacy_reply` suite fixture |
| `tool_result_held_reply_route_gating` | `held-reply/v1` suite fixture, `held_calls`, `late_results`, `scope_stamp`, `call_key`, `approval_execution`, a catalog tool declaring `tool-result/v1` |
| `terminal_frame_on_cancel` | `cancellation` |
| `call_key_malformed_refused`, `call_key_well_formed_accepted` | `call_key` |
| `schema_pin_current_accepted`, `schema_pin_malformed_refused` | `schema_pin` |
| `withdraw_unknown_call`, `withdraw_answer_identical_on_repeat_and_owner`, `withdraw_owner_as_carrier_needs_no_carrier`, `withdraw_owner_without_carrier_refused`, `withdraw_carrier_naming_other_carrier_refused`, `withdraw_scope_mismatch_refused`, `withdraw_top_level_call_key_refused`, `withdraw_malformed_target_key_refused`, `withdraw_not_permitted_is_route_error` | `held_calls`, `scope_stamp`, `call_key` |
| `withdraw_under_a_later_epoch`, `withdraw_under_an_earlier_epoch_refused` | `held_calls`, `scope_stamp`, `call_key`, `later_epoch` (the harness can stamp the next epoch) |
| `late_results_cursor_round_trip`, `late_results_ack` | `late_results`, `scope_stamp`, `held_calls`, `call_key`, `approval_execution` |
| `late_results_incarnation_change_refused` | `late_results`, `scope_stamp` |
| `reply_custody_dependencies`, `reply_custody_immediate`, `reply_custody_route_close`, `reply_custody_restart`, `reply_custody_fresh_key`, `reply_custody_retention_ack` | `reply_custody` |
| `reply_custody_held`, `reply_custody_refusal_after_dispatch` | `reply_custody` plus the respective held/refusal fixture declaration |
| `reply_custody_pure_direct`, `reply_custody_pure_route_close`, `reply_custody_pure_held` | `reply_custody` plus Pure fixture declaration; held also needs the held fixture |
| `reply_custody_frozen_catalog` | `reply_custody` plus live-catalog-change fixture declaration |
| `crash_after_prepared_not_started`, `crash_after_authorized_not_started` | `approval_execution`, `held_calls`, `scope_stamp`, `call_key`, `late_results` |
| `held_release_accepted_single_result`, `held_release_repeat_unknown_call`, `held_release_settled_first_unknown_call`, `held_release_runner_restart_unknown_call`, `held_release_other_scope_unknown_call`, `held_release_undeclared_route_unknown_call`, `held_release_withdraw_completed` | a held-release fixture from the adapter, which promises the manifest provides `held-release/v1` (N/A without it), plus `held_calls`, `scope_stamp`, `call_key`, `late_results` |

The custody cases are opt-in by `Capability::ReplyCustody`; undeclared cases
are named skips, never passes. The kit README lists the additional fixture
declarations and lifecycle hooks. A declared but missing fixture fails its
case. All outcomes are observed over real routes. Fake providers in the kit's
own tests deliberately violate each obligation and must be rejected by name;
those tests do not claim a production provider conforms. The retention case
checks retention across reads until ack, not a 24-hour wall-clock wait.

The result cases infer their `tool-result/v1` requirement from the catalog, not
from an opt-out flag on the subject (the adapter a provider writes to run
this suite against itself). For every tool that declares `tool-result/v1`,
`tool_result_v1_valid` makes the calls the subject lists in `tool_result_v1_calls`
on a route whose bind declares `tool-result/v1`. The reply must decode and
validate, including the whole serialized body's size. The catalog must list
`result_format: "tool-result/v1"` on both routes. By default `tool_result_v1_calls`
is the subject's `quick_call`, a `(tool name, arguments)` pair that completes
promptly; a subject overrides it when other tools declare `tool-result/v1`, and
may list several calls per tool. Subjects must open the declared route through
their real route-opening path. Missing probes for a declared tool fail by
tool name. With no declared tool, the result cases are skipped by
name with missing `tool-result/v1`, never passed. Unknown result formats do not
opt in.

The subject declares `Capability::LegacyReply` and implements
`legacy_reply(tool, arguments)` to supply each probe's exact legacy rendering,
preferably from a pinned fixture or the legacy rendering code path, not a
second call to the live provider. `tool_result_legacy_route_unchanged` sends
each probe on a route without the consumer declaration and requires JSON value
equality with the supplied body. A mismatch fails by tool name and the first
differing JSON pointer (sorted object keys, array order; the empty pointer
denotes the root). A legacy reply may itself decode as `ToolResult`, including
MCP-shaped bodies with `content` and `isError`; consumers never infer the
format from a reply's appearance. The default hook returns `None`. Without the
`legacy_reply` fixture capability the legacy case is skipped by name, never
passed; the declared-route checks still run and a run with no failures is
`ConformingForDeclaredCapabilities`, not `Passed`. Declaring the capability but
not supplying a body for a probe fails the legacy case by tool name.

The `system_text` cases request full catalog answers. They check `item_digest`
against the returned text's exact UTF-8 bytes, both digests' 64-lowercase-hex
form, and that `tool_names` is present, sorted and deduplicated. Identical
requests must return the same `item_digest` and the same `preflight_digest`,
but the provider-defined `preflight_digest` need not equal the text digest.
There is no digest-only comparison of `preflight_digest`: a `digest_only`
answer carries only `generation` and `catalog_digest`, not `system_text`.

The `system_text_preset_optional_served` case runs only for a subject that
declares `system_text_optional_preset`, so a provider on an older release
skips it by name rather than failing. It sends the subject's system-text
request without the top-level `preset` and without `system_text.preset`. The
provider must answer, not refuse, with a well-formed system-text item (the
same checks as `system_text_digests_match_text`), and an identical request
must return the same `item_digest`. When the subject names the preset its
default text belongs to, the answer's `text` and `item_digest` must equal
the answer for that preset. A provider whose default is not a named preset
gets only the first checks.

The `system_text_default_served` case applies those same default-text checks
only when the subject reports the manifest fact `system-text-default/v1` as
`Capability::SystemTextDefault`. The provider route does not expose the daemon
catalog, so the adapter supplies this declaration. Without it, the case is
reported as not applicable (`N/A`), never skipped or failed. Declaring the fact
without supplying the system-text fixture fails the case rather than hiding it.

The `call_modes` case requires a restricted tool probe and a harness that
opens real routes with known bind modes. The subject supplies the call and
one known mode its tool does not list; the suite chooses a listed mode from
the catalog. The same body must be refused on the unlisted-mode route and
served on the listed-mode route. If no restricted tool fixture exists,
`call_mode_matches_catalog` is skipped with missing `call_modes`, never
passed. See the conformance crate's README for the subject hooks. The current
daemon stamps only known bind modes; unknown-mode refusal is checked in the
helper's unit tests instead.

The `catalog_model_malformed_refused` case is gated by the live
`tool-catalog-model/v1` advertisement. It sends every malformed model selector
in `catalog-model.json` on an ordinary request and requires `invalid_request`
naming `params.model`. Without that live token, the case is skipped by name;
no subject flag can opt out of an advertisement.

The `catalog_tools_narrowed` and `catalog_tools_refused` cases are gated the
same way, by the live `tool-catalog-tools/v1` advertisement. The first reads
the subject's ordinary catalog, then asks again with `params.tools` naming the
last tool and then the first and last in reverse order, and requires each
reply to hold exactly those tools in the provider's order, each entry equal to
its entry in the full answer. A subject whose catalog has one tool runs only
the first request. The second sends every malformed list in `catalog-tools.json`, plus a
list naming a tool absent from the full answer, and requires `invalid_request`
naming the field the vector gives.

The `catalog_direct_narrowed` and `catalog_direct_refused` cases run only for
the live `tool-catalog-direct/v1` advertisement. The first takes up to three
names from the ordinary catalog, then sends `params.tools` with those names
and `params.direct` with all, none, or a proper nonempty subset of them when
possible. It sends the lists in reverse order and requires the returned names
in provider order. The second sends the invalid requests from
`catalog-direct.json`, using a served tool name, and requires `invalid_request`
naming the field each vector gives.

The `catalog_text_override_applied` and `catalog_text_override_refused` cases
run only for the live `tool-catalog-text-override/v1` advertisement. The
subject supplies a configured override name, its file digest, and an
unconfigured name. The first case checks the full and digest-only answers for
the configured name. The second requires `invalid_request` with the field and
reason in `catalog-text-override.json` for the unconfigured name.

The `catalog_listed_presets_served` case is gated by the live catalog, never
a subject flag: it runs when the answer to the subject's catalog request,
sent without `preset`, `digest_only` or `system_text`, lists `presets`. The
case checks that list with `check_presets`, then requests the catalog once
per listed preset. Each must be answered, not refused, and must carry no
`presets` list of its own; a refused preset fails the case by name. A
provider that lists no presets skips the case with missing `presets`.

Caller-side rules that no live provider can be made to exercise (an unknown
withdraw `answer`, an unknown late-result `kind`, the withdraw caller policy)
are tested against the vectors in this crate.

Verdict:

- A case whose requirements the subject does not declare is skipped, with the
  missing capabilities, never passed.
- **Passed**: every case ran and passed, and at least one kill ended a real
  process.
- **Conforming for declared capabilities** (naming the skipped tags): nothing
  failed, and every skip is a capability the subject does not declare. Never
  a plain pass.
- **Failed**: a case failed, or the run killed anything and no kill ended a
  real process (a run whose kills are all simulated cannot catch a provider
  that keeps something only in memory).
