# `routing/v1`: role contract

Stability: **alpha**. This document is the role definition; the Rust types
in this crate are its wire shapes, `test-vectors/routing-v1/` holds its
vectors (they ship in the package, behind the `test-vectors` feature, with
a `SHA256SUMS` pinning every file), and the sibling
`cortexkit-role-routing-conformance` crate holds its kit (§12).

Every rule is marked **[pinned]**: the role states it. A provider or a
consumer must do it, and the other side may rely on it. Text marked
**[informative]** is guidance and adds no obligation.

A routing provider decides which model a piece of model work runs on, and
on which runner. A consumer states requirements; **what `route.select`
answers is exactly what runs**. Nothing here names a particular
implementation: "a routing provider", "a runner" and "a consumer" are roles
a module plays.

## 1. Role identity and discovery

- [pinned] A routing provider lists `routing/v1` (`PROVIDES`) in its
  manifest's `capabilities.provides`. It is a valid capability identifier
  under the capability grammar of the subc daemon (the CortexKit module
  router, in the public `subconscious` repository).
- [pinned] The provider serves `role.describe`, `route.select`,
  `route.report`, `route.account_for` and `route.account_observe`
  (`REQUIRED_OPS`), each a request `{method, params}`. A provider may serve
  older ops beside them while its consumers move.
- [pinned] A consumer finds the provider from the catalog. When the catalog
  lists none, the consumer refuses its own work as `routing_unavailable`
  and never picks a model itself. When it lists two or more, the consumer
  refuses its work as `routing_ambiguous {modules}`, naming them, and never
  picks one. These two codes are the consumer's own; a provider never
  answers them.
- [pinned] The consumer sends its work to the runner the answer names, with
  the model the answer names. It never selects a second time for the same
  work, and never substitutes another runner or model.
- [pinned] Routing grants nothing. An answer names where to run; the
  consumer opens its own route to that runner under its own principal and
  scope, and the runner's own admission applies. A routing provider never
  relays model calls.

### 1.1 Catalog declarations and consumers

The baseline rules below remain unchanged without `consumer_declarations`.
That group's additive defaults, attested namespace and selector rules are in §16.1.

- [pinned] A module may declare its consumers, its runner support, or both in its manifest's daemon slot
  `role_declarations["routing/v1"]` (`ROLE_DECLARATIONS_KEY`). The daemon
  relays this JSON object unread; this role owns its schema
  (`ConsumerDeclarations`, validated by `parse_consumer_declarations`).
  Declarations come only from the daemon catalog, never from a call.
- [pinned] The object has two optional members, `consumers` and `runner`.
  Omitted `consumers` means an empty list, so a pure runner module need not
  declare consumers. When present, `consumers` must be an array (not `null`),
  including an explicitly empty array, with the shape `[{name, eq?, context_window?,
  max_output_tokens?, tools?, tool_capabilities?, modalities?,
  structured_output?}]`. `name` is required and uses the consumer id
  grammar of §5.1. Every other member is an optional default for the
  same-named requirement in §5.1, with that requirement's type and limits.
  Unknown members of a consumer entry are ignored as specified in §16.1.
  Invalid names or supported demands and duplicate names within one
  declaration invalidate the whole declaration; the provider applies none of
  it and reports the problem on its health.
- [pinned] A declared name belongs to the module whose manifest declares
  it, keyed by that module's attested identity in the catalog, not by a
  declaration body member. A provider trusts ownership only for catalog
  entries the daemon nonce-verified. It ignores unverified entries for
  both ownership and defaults and reports them on its health; an
  unverified entry never reserves or steals a configured name.
- [pinned] If two verified modules declare the same name, the provider
  accepts neither owner's requests for it, refuses all selects for that
  name as `consumer_not_owned {consumer}`, and reports the conflict on its
  health. Operator configuration cannot bypass ownership or a conflict.
- [pinned] A select naming a declared consumer is admitted when either the
  caller's attested principal is the declaring module, or the request's
  daemon-stamped scope is owned by the declaring module. Scope ownership
  comes from the bind stamp's `owner` in `(owner, ref, epoch)`, never from
  request params; `ref` and `epoch` identify the scope, not its owner. A
  third-party caller carrying the declaring module's scope is admitted;
  a module carrying only its own scope cannot borrow another's consumer.
  Every other caller is refused `consumer_not_owned {consumer}`. This refusal
  is terminal, never timed. Until a module declares, the provider keeps
  its configuration names.
- [pinned] A name found only in operator configuration is usable by any
  caller, unless that configuration names the name's owner. A configured
  owner is a module principal, and the same two arms apply to it: the
  caller's attested principal is that owner, or the request's
  daemon-stamped scope is owned by it. Every other caller is refused
  `consumer_not_owned {consumer}`. The shape of operator configuration is
  the provider's, so how an owner is written there is not part of this
  contract. A verified declaration of the same name still decides
  ownership, as above.
- [pinned] For each demand field, the first value present wins: operator
  configuration, then the request's own requirement, then the declared
  default. Omission is not a zero or false value. The request's required
  `iq` remains required; a declaration cannot set `iq` and does not relax
  request validation. An operator may still override `iq` in configuration.

### 1.2 Runner declarations and placement

A runner says two things about itself. Its manifest slot (below) carries what
doesn't depend on the catalog: its session programs and their capabilities.
Its `role.describe` answer carries `serves`, the providers and models it can
run now (llm-runner contract §2.1), which it works out itself. Routing places
a model on a runner from those two, the vault's logins and the catalog's
facts. A runner sends no request format and no login kind.

- [pinned] `runner` has the shape `{follows_account_choice?: bool,
  tool_capabilities?: [string], harnesses?: [token], default_harness?: token,
  starts_sessions?: bool, harness_limits?: {<harness>: {starts_sessions?: bool,
  capabilities?: [token]}}}` (`RunnerDeclaration`). Unknown members in the
  slot or in `runner`, including the members 0.8.0 deleted (`pairs`,
  `requires_wire_api`, `standing_limits`), invalidate the whole declaration.
  A refusal names the offending field path, such as `runner.pairs`; no part
  is applied. The known `harness_limits` member is the exception: it is
  retained raw and validated independently, so a malformed value does not
  discard the runner.
- [pinned] Tokens match `^[a-z][a-z0-9._-]{0,63}$`.
- [pinned] **Placement.** A route `<provider>/<model>` is placeable on a
  harness (or, for a runner declaring no `harnesses`, on the runner) when all
  of these hold:
  1. the runner declares the `serves` capability, and its current `serves`
     list for that harness has an entry for the provider that includes the
     model (`"all"` minus `except`, or the listed ids), as
     `ServesEntry::includes` in the llm-runner crate computes it;
  2. the entry says `"login": "none"`, or the vault lists a usable login for
     the provider that the model's login facts admit. The model catalog documents
     a row by listing its logins (`login_methods`). A documented row admits only
     the login kinds it lists. A sign-in kind (any `auth_method` other than
     `apikey`) listed on some documented row of a provider is a documented sign-in
     for that provider, and every undocumented row of that provider refuses it.
     An undocumented row admits every other kind. The check runs on every route,
     so `"all"` never places a model the provider's login can't run.
  3. the operator's settings allow it, as before (pins, `only_for`,
     `not_for`, project runner lists).
  Routing reads no request format, login kind or endpoint address from a
  runner for placement. A model placed under `"login": "none"` gets no
  account selection and no quota or concurrency counting.
- [pinned] **Reading the lists.** Routing asks each runner declaring the
  capability with `role.describe {"serves": true}` when the runner connects,
  when the daemon's module catalog changes, when the model catalog announces
  a change, and at least every 150 seconds. An unchanged `generation` costs
  no work. A runner that has never answered has no placeable routes. A
  harness missing from the answer keeps its last good list, or none; an
  explicit empty list places nothing there. A failed or refused
  `role.describe`, or the runner briefly missing from the module catalog (a
  restart), keeps the runner's last good lists for 5 minutes from its last
  successful read. After that the runner reads as never answered, with
  nothing placed, until a read succeeds. A list `check_serves` refuses is not
  applied in part: the last good list stays, under the same 5 minutes.
- [pinned] A declaration and a list promise what the runner can drive; they
  create no credential or route and grant no authority to use one.
- [pinned] `follows_account_choice` defaults to `false`. When `true`, the
  runner module calls `route.account_for` and uses its answer. Absence or
  `false` makes no such promise; a routing provider must not infer it.
- [pinned] `harnesses`, when present, lists the exact programs the runner
  hosts sessions in: 1–16 unique tokens. Empty is refused as
  `runner.harnesses`, not read as "no program". Invalid or duplicate entries
  name `runner.harnesses[index]`. A runner that launches an agent program
  must actually host the requested program, never merely relabel a session.
- [pinned] `default_harness`, when present, is a token listed in `harnesses`;
  without that list or membership it is refused as `runner.default_harness`.
- [pinned] `harness_limits` optionally states facts per named harness:
  `starts_sessions` and `capabilities` (§16.2). A missing map, missing
  harness entry, or absent/null field inherits the runner-level value.
  `RunnerDeclaration::with_harness_limits` writes the typed map, and
  `typed_harness_limits` reads and validates the raw member.
- [pinned] The harness-limits accessor returns `HarnessLimitsError`, naming a
  missing `harnesses` list, a key outside that list or malformed fields.
  Unknown fields inside a harness entry are retained and ignored. A refused
  value means **use the runner-level values for every harness**, even
  entries that would be valid alone. Selection and head-choice construction
  log a warning naming the runner and the error; they do not remove the
  runner or apply part of the map.
- [pinned] Without `decision_harness` (§16.3), for `route.select`, resolve the
  session harness from the request, declared default, or sole declared
  harness before matching models, then place against that harness's `serves`
  list. With no resolved harness, a model is placeable when some harness of
  the runner places it. This applies to pins and reused choices as well as
  ordinary model selection; a pin cannot bypass placement.
- [pinned] `starts_sessions` defaults to `true`. When `false`, the runner is
  never answered by `route.select`, with or without a requested harness,
  including pinned requests and requests whose `runners` list only it. A
  gateway runner attaches to sessions started by a person or launcher rather
  than starting them. This flag affects no other operation: `role.describe`,
  `route.report`, `route.account_for` (including account choice for that
  runner's own turns without a select decision), and `route.account_observe`
  retain their existing authorization, ownership and admission rules.
- [pinned] `tool_capabilities` defaults to an empty list. It has at most 64
  unique names following the tool-provider role's capability-name grammar:
  role-defined unprefixed tags (such as `code.read/v1`), or
  `<namespace>:<name>/v<N>` tags. Routing uses these as the runner module's
  supported tool capabilities when matching tool capability requirements,
  not as module names. Namespaces are non-empty `-`-separated words of
  lowercase ASCII letters and digits; names are non-empty `.`-separated
  words of lowercase ASCII letters, digits and `_`; `N` is a positive
  decimal integer without a leading zero.
- [pinned] **Company gateways.** A gateway credential (`auth_method`
  `gateway`, §1.3) supplies both an endpoint and its credential; the runner
  calls that endpoint, and the gateway holds the upstream provider key. A
  runner names the gateway's own provider id in `serves`. Its routes are
  `<gateway provider id>/<model>`, borrowing the rows of the catalog
  provider the vault credential's `serves` names, never the borrowed
  provider's own route key. A provider without catalog rows borrows the rows
  of the one catalog provider its active gateway credentials' `serves`
  collectively names. If they name no provider or more than one, the
  provider stays unresolved: it gets no routes and nothing is selected from
  it. The vault sets a credential's `serves` at creation and never changes
  it. A direct key (`auth_method: apikey`) whose provider id has no catalog
  rows of its own, such as a provider's platform beside its plan, finds its
  rows through `serves` in the same way. It is still no gateway: its endpoint
  comes from the catalog, and what the person said about its cost
  (`charge_basis`) counts as for every other key.
- [pinned] Optional runner members follow §2's null-as-absence rule. Absent
  `runner`, false `follows_account_choice`, and empty `tool_capabilities` are
  omitted when serialized. Absent `harness_limits`, `harnesses` and
  `default_harness`, and true `starts_sessions`, are omitted too.
- [pinned] **0.8.0 is a clean cut.** A 0.7.x router refuses a declaration
  without `pairs`, and a 0.8.0 router refuses one carrying `pairs`,
  `requires_wire_api` or `standing_limits`. Routing and every runner switch in
  one restart window; no runner sends both shapes.

### 1.3 Shared spellings: `wire_api` and `auth_method`

Placement no longer reads these, but `route.account_for`, a runner's
`routed_accounts` and `service_tiers`, and the catalog still use them.

- [pinned] Each `wire_api` and `auth_method` value has one shared spelling.
  Decoding checks only the token shape, so accepting a new value never needs
  a validation change. The tables below are a requirement on the systems
  that produce these values, not something a decoder enforces: the model
  catalog serves and the vault reports only spellings listed there. A new
  spelling is added to its table first, in a text release, before anything
  uses it. The tables are also exported as `spellings::WIRE_APIS` and
  `spellings::AUTH_METHODS`.
- [pinned] `wire_api` names the bytes on the wire: the endpoint shape and
  the request and reply format.

  | `wire_api` | Wire format |
  |---|---|
  | `anthropic.messages` | Anthropic Messages API |
  | `openai.responses` | OpenAI Responses API, the public shape, also served by other providers |
  | `openai.chat_completions` | OpenAI-compatible Chat Completions, from any provider |
  | `openai.chatgpt_responses` | The ChatGPT backend's Responses variant, reached with a ChatGPT subscription |
  | `google.generate_content` | Gemini `generateContent` |
  | `google.code_assist` | The Code Assist envelope around `generateContent`, reached with a Google Antigravity sign-in |
  | `aws.bedrock_converse` | Amazon Bedrock Converse |

- [pinned] The model catalog serves a route's `wire_api` as a per-route fact
  named `wire.family`. It tells a runner the route's request format; routing
  doesn't use it for placement.
- [pinned] `auth_method` names how a request is authorised. The spellings
  are the vault's own names for its credential kinds:

  | `auth_method` | Credential |
  |---|---|
  | `apikey` | An API key |
  | `oauth` | A provider's OAuth sign-in, such as a Claude subscription |
  | `chatgpt` | A ChatGPT subscription sign-in |
  | `antigravity` | A Google Antigravity sign-in |
  | `gateway` | One vault credential supplies both the endpoint and its credential (§1.2, company gateways) |

- [pinned] The provider is never part of an `auth_method`: a Claude
  subscription and another provider's OAuth sign-in are both `oauth`, told
  apart by provider. A credential the vault reports without an `auth_method`
  is never routed. A spelling missing from the table still decodes, but
  nothing may use it until it is added to the table; a provider that meets
  one matches it only by exact equality, never as a near spelling of a
  listed one.

## 2. Wire

- [pinned] Every reply is a `RESPONSE` frame whose body is exactly
  `{"result": <answer>}` (`wire::reply_body`). A reader refuses a bare
  answer, and a body with any other top-level key, by name
  (`wire::read_reply`, `ReplyShapeError`).
- [pinned] A refusal is an `ERROR` frame whose body is
  `{code, message, detail}` (`errors::Refusal`). `detail` is an object and is
  omitted for `spend_check_unavailable` unless it carries `causes` (§9.1); every refusal field other
  than `code` and `message` lives in it.
  A reader decodes a `detail` sent as `null`, or left out, as an empty
  object.
- [pinned] Refusal codes are an open set (`RefusalCode`, non-exhaustive). A
  reader keeps an unknown code and treats it as a refusal that is not
  timed, whatever its detail carries.
- [pinned] Most enumerations a reader decodes are open sets: a report's
  `outcome`, `pin_unavailable`'s and `no_route`'s `reason`, an observation's
  `kind`, and an account answer's `reason.code`. An unknown value decodes and
  is kept as the string it was sent as.
- [pinned] A few are closed, because a router acts on their value and a
  guess would be a wrong fact: `ContinueAnswer.kind` (§9.1.1), a report's
  `eligibility.scope` and `refusal_class` (§8), and an observation's
  `upstream_origin` and `resets_at_source` (§9.2). In a request, a value a
  closed set doesn't name is `invalid_request` naming the member. In an
  answer (`ContinueAnswer.kind`), a caller that meets a value it doesn't name
  treats the whole answer as malformed. Adding a value needs a describe
  group, because a reader that doesn't know it refuses it.
- [pinned] An optional member is left out when it has no value. A member
  sent as `null` reads exactly as one left out.
- [pinned] Quota `pool` names in §§8–9 are opaque, 1 to 64 characters of
  `[a-z0-9._-]`, compared exactly. Absent means the account is a single
  pool. The provider keeps no pool registry: an unseen well-formed pool is
  never refused for being unseen; it has no recorded block. A malformed
  pool is `invalid_request {field: "pool"}`.
- [pinned] Rollout is provider-first: a 0.1.1 provider refuses unknown
  members. The routing provider adopts this release before any consumer
  sends the new members. A consumer sending them to an older provider gets
  `invalid_request {field}` naming the member, never silent omission.
- [pinned] Request members that belong to an optional group (§4) follow the same
  rule per provider: a provider that does not declare the group refuses
  them as `invalid_request {field}` naming the member, exactly as it
  refuses any member it does not read. A caller sends them only to a
  provider whose `role.describe` declares the group. Consumer declarations
  are catalog data, not requests, and follow §16.1 instead.

## 3. Scope comes from the route

- [pinned] `route.select` applies the scope stamp of the route it arrives
  on (project id, workdir, session, run), never a body member. A body
  member naming a project, workdir, session or run is never read as scope,
  whether the provider ignores it or refuses it.
- [pinned] A module that selects for work it runs on someone else's behalf
  selects on a route bound to that work's scope: the scope of the session or
  run that will spend the decision. When that scope doesn't exist yet, the
  module creates it first and selects under it. Where no session or run will
  exist at all, it uses a scope made for that one operation and ended after
  it. A scope that names only a project, with no session or run in it, isn't
  a work scope, so this rule never asks for one.
- [pinned] A select on an unscoped route is attributed to the calling module
  itself.
- [pinned] Per-project pins and cost attribution follow the scope of the
  route, so they follow the work, not the module that asked.
- [pinned] The caller of every op is the route's principal, never a body
  member.
- [pinned] The one settings-lookup exception is `settings` (§5.6), also on
  `route.select_panel`. Its `project_id` and `tier_consumer` choose settings,
  never scope. Pins, cost attribution and consumer ownership still follow the
  route's stamp. A stamped project different from `settings.project_id` is
  `invalid_request {field: "settings.project_id"}`.

## 4. `role.describe`

- [pinned] Params are `{}`. The answer (`describe::RoleDescribe`) is
  `{role: "routing", version: 1, ops, consumers: [{id, priced_only, title?,
  description?}], requirement_fields, detail_supported, capabilities?}`.
- [pinned] `ops` lists every op the provider serves, at least
  `REQUIRED_OPS`.
- [pinned] `consumers` lists every consumer id in the provider's
  configuration or accepted declarations, each once; conflicted names are
  not listed.
- [pinned] `priced_only: true` states that the consumer is answered only
  with routes priced per token, never with a route paid from subscription
  quota. A consumer reads the policy here instead of knowing it.
- [pinned] `title` is the consumer's own title from its accepted declaration
  (§16.1.3), passed through unchanged. Only a provider advertising
  `consumer_titles` sends it. It is left out when the consumer declares no
  title, including a dotted child whose parent declares one, and for a name
  found only in operator configuration. A reader decodes it left out as no title.
- [pinned] `description` is the consumer's own description from its accepted
  declaration (§16.1.4), passed through unchanged. Only a provider advertising
  `consumer_descriptions` sends it. It is left out when the consumer declares
  none, including a dotted child whose parent declares one, and for a name
  found only in operator configuration. Its presence does not depend on
  `title`. A reader decodes it left out as no description; older readers
  ignore the member.
- [pinned] `requirement_fields` lists every requirement member the provider
  reads. A `routing/v1` provider reads the members in `select::REQUIREMENT_FIELDS`
  except optional members it does not serve (§5.1).
- [pinned] `detail_supported` states whether a `detail: true` select is
  answered with the provider's explanation object.
- [pinned] `capabilities` lists the optional groups the provider serves
  (`capabilities::KNOWN`), each once. It is left out when the provider
  serves none, and a reader decodes it left out as empty. A name a reader
  does not know is kept and means nothing to it. For consumer declarations,
  the groups tell readers what the provider uses or returns, not what a
  module may publish in its manifest (§16.1). This version defines these groups:
  - `consumer_declarations`: consumer `iq`, `ladder`, `placement`, `selectors`
    and `kind`, including the attested module-root rule (§16.1).
  - `consumer_priority`: uses declared scheduling priority (§16.1.1).
  - `consumer_titles`: returns declared titles in `role.describe` (§16.1.3).
  - `consumer_descriptions`: returns declared descriptions in `role.describe` (§16.1.4).
  - `runner_harness_facts`: per-harness `starts_sessions` and `capabilities`
    (§16.2).
  - `decision_harness`: decisions bind `{module, harness}` in the existing
    `runner` object (§16.3); no member changes type.
  - `select_kind`: workload `kind` on selects (§16.4).
  - `select_media`: media selection, demand and catalog unit prices (§16.4.1).
  - `select_search`: search selection and per-call free allowance (§16.4.2);
    requires `select_kind` and `select_media`.
  - `select_eligible_routes`: the per-call route subset (§16.4).
  - `select_price`: value-estimate rates on select answers (§16.5).
  - `report_attempt_outcomes`: authoritative attempt statuses on reports (§16.6).
  - `account_observe_success`: successful attempts on admissions without a select
    decision (§9.2).
  - `account_head_turn`: attested runners identify head turns on
    `route.account_for`, including `continue` (§9.1).
  - `account_fork_of`: admit a fork on an earlier admission's exact account
    and credential (§9.1).
  - `service_tier`: tier-aware selection and tier metadata in report usage
    (§5.5). A caller sends these members only to a declaring provider.
  - `account_continue`: `route.account_for` reads `mode: "continue"` for a
    runner's durably paused run (§9.1.1). A non-declaring provider refuses
    `invalid_request {field: "mode"}`.
  - `account_continue_signed_out`: only together with `account_continue`,
    accepts `exhausted.limit_window: "signed_out"` for a run paused for
    sign-in (§9.1.1). Unknown capability support counts as no support.
  - `account_continue_billing`: only together with `account_continue`,
    accepts `exhausted.limit_window: "billing_exhausted"` for a run whose
    pay-per-use key has no credit left (§9.1.1). Unknown support counts as no.
  - `account_warm_credential`: `route.account_for` reads `warm_credential`
    on admission (§9.1). A non-declaring provider refuses the member by name.
  - `account_for_card`: `route.account_for` reads `card` (§9.1).
  - `cost_nothing_extra`: `route.select`, `route.select_panel` and `route.account_for` read
    `cost` (§5.7).
  - `account_for_other_key`: `route.account_for` reads `other_key` (§9.1.5). Only together with
    `account_for_card`.
  - `media_other_key`: `route.account_for` reads `other_key` for a media job that hasn't started (§9.1.5).
  - `account_first_step`: `route.account_for` reads the size of a run's first request and prices the
    placement as that step (§9.1.6).
  - `select_media_preferred`: `route.select` puts the engines first that a media
    provider lists as `preferred`, and follows `select_media.local_engine` and
    `select_media.local_bias` (§16.4.1). Needs `select_media`. Without the group a
    provider or caller may count on none of the three: such a router may treat
    `bias: true` as a requirement for every engine.
  - `select_hold_control`: `route.select` reads `hold_ok` and
    `hold_wait_max_s` (§5.1) and decides blocked entries as §5.4 says.
    A provider without it refuses both members (§2). That refusal is why
    the group exists: a caller learns from `role.describe` whether its
    hold choice will be read, and is never answered with the choice
     silently ignored.
  - `select_harness`: `route.select` reads `harness` (§5.1), matching the
    runner's declared session programs, not its providers. A provider
    without it refuses the member (§2); a caller sends it only with the group.
  - `select_prefer`: `route.select` reads `prefer` (§5.1), an ordered list of
    route keys the caller would like. A provider without it refuses the member
    by name (§2); a caller sends it only with the group.
  - `select_exclude_providers`: `route.select` reads `exclude_providers`
    (§5.1), provider ids none of whose routes the caller will take. A caller
    sends the member only to a provider that declares the group. A provider
    without the group does not read the member, so it refuses it by name as
    it refuses any member it does not read (§2): a router older than the
    group, keeping that rule, fails the select loudly rather than silently
    answering a route from a provider the caller meant to rule out.
  - `select_task_ref`: `route.select` reads `task_ref` (§5.1) for attribution,
    never selection. A caller sends it only to a provider declaring the group;
    a provider without the group refuses the member by name (§2).
  - `select_panel`: `route.select_panel`, including seat replacements (§11.1).
  - `select_panel_estimate`: read-only panel sizing; requires `select_panel`
    (§11.1.1).
  - `budget_quote`: `route.budget_quote` (§11.2).
  - `explain`: `route.explain` (§11.3).
  - `account_status`: `route.account_status` (§11.4).
  - `account_release`: `route.account_release` (§9.2.1).
  - `pool_block_runner`: `route.pool_block` also answers a verified, enrolled
    runner (§11.4.1). Needs `pool_block`. A router without the group refuses a
    runner with `account_not_authorized`.
  - `head_choices`: `route.head_choices` (§11.5).
  - `consumer_models`: `route.consumer_models` (§11.6).
  - `pinnable_models`: `route.pinnable_models` (§11.8).
  - `media_choices`: `route.media_choices` (§11.7).
  - `select_engine`: `route.select_engine` (§13).
  - `engine_reports`: `route.engine_report` (§14); requires `select_engine`.
  - `engine_evals`: `route.engine_eval` (§15); requires `select_engine`.
  - `select_pin_slot`: operator-policy slot pins (§5.6).
  - `select_pin_origin`: enrolled callers mark a person's pin for the
    subscription keep-free reserve exemption (§§5.1, 9.1).
  - `select_workload`: workload names in consumer declarations and
    `route.select` requirements (§§5.1, 16.1.2).
  - `select_harness_capabilities`: explicit per-harness capability requirements
    on `route.select` and every `route.select_panel` seat (§§5.1, 11.1).
  - `select_available_routes`: caller-reachable route restriction (§5.6).
  - `select_prefer_prompt_cache`: prompt-cache tie-breaking (§5.6).
  - `select_settings`: project and service-tier settings lookup (§5.6).
  - `resolved_limits`: resolved context and output limits on selection,
    account admission and continuation offers (§9.1.2).
  - `observe_backoff`: account-local backoff, three observation members and
    decision-owner authorization (§9.2).
  - `observe_credential_refused`: credential-wide refusal observations (§9.2);
    requires `observe_backoff`.
  - `observe_model_retired`: provider-reported model retirement observations
    (§9.2); requires `observe_backoff`.
  - `report_outcomes`: additional report outcomes and their effects (§8).
  - `report_usage_run_id`: run-attributed report usage (§8).
  - `route_fact_stream`: the whole-router route fact bus reader (§8.1).
- [pinned] Each optional op group is declared exactly when its op is
  in `ops` (`capabilities::OP_GROUPS`). `describe::check_describe` refuses
  either mismatch as `DescribeProblem::OpGroupMismatch {group}`. The five
  `REQUIRED_OPS` are unchanged; a 0.6.0 describe answer still passes. A caller
  calls a new op only on a declaring router. Whole ops have no undeclared-group
  refusal case. The `cortexkit-role-routing-conformance` cases that send a new
  operation are not applicable without its group.
- [pinned] A consumer checks the answer with `describe::check_describe`
  before routing anything to the provider.
- [pinned] Declaring `observe_credential_refused` without `observe_backoff` is
  `DescribeProblem::MissingCapabilityDependency {group: "observe_credential_refused",
  requires: "observe_backoff"}`. Declaring `observe_model_retired` without
  `observe_backoff` is the same problem with `group: "observe_model_retired"`.
- [pinned] Declaring `engine_reports` or `engine_evals` without `select_engine`
  is `DescribeProblem::MissingCapabilityDependency {group, requires: "select_engine"}`.

## 5. `route.select`

### 5.1 Request

`select::SelectRequest`, validated by `select::parse_select_request`.

- [pinned] `consumer` (required): an id the provider knows from its
  configuration or accepted declarations (§1.1). Unknown:
  `unknown_consumer {consumer}`. Operator include and exclude pins attach
  to consumer ids. A declared name used without either ownership arm is
  `consumer_not_owned {consumer}`.
- [pinned] A consumer id is a non-empty string, with no character-set or
  length restriction in this version.
- [pinned] `requirements` (required, an object):
  - For llm, `iq` (required, 0 to 100) and `eq` (optional, 0 to 100): task demand,
    which the provider maps onto its own model facts.
    For a classifier consumer, `iq` is the bar on the catalog's
    `quality.grade.decision`: the router answers the cheapest decision model
    graded at or above it, and `0` means no bar (the cheapest by input
    price). It remains required on the wire. `select_media` and `select_search` relax `iq` for
    their kinds (§16.4.1–§16.4.2); the llm request and answer are unchanged.
  - `context_window` and `max_output_tokens`: floors, in tokens.
  - `tools`: `"none"` (only runner and model pairs that run with no tools
    offered) or `"required"` (only routes that accept tool calls). Absent
    means no constraint.
  - `tool_capabilities`: tool capability tags, such as `"code.read/v1"`,
    the work's plan lists. Only runners that can reach a tool provider
    serving every one of those tags for the scoped project are answered.
    These are tags, never module names: any tool provider serving the same
    tags can stand in, so routing never keys on a module name. The
    runner's own admission still refuses a send it cannot serve
    (`tool_unavailable`), as a backstop.
  - `modalities`: input modalities the work sends (`image`, `pdf`,
    `audio`).
  - `structured_output`: bool.
  - `questions` (integer ≥ 1): the most questions any single provider
    request will carry; the model's served question limit must be at least
    this value.
  - `input_tokens` (non-negative integer): estimated total input tokens the
    decision will spend, not the largest single request. Without a cap it
    is optional, and `0` means no estimate.
  - `max_cost_usd` (number > 0): an input-spend cap. A model whose stated
    input price multiplied by `input_tokens` (converting price units to
    tokens) exceeds the cap is ineligible. A model with no stated input
    price is ineligible under a cap. A cap requires `input_tokens` ≥ 1;
    missing or zero is `invalid_requirements` naming `input_tokens`.
    These three members are usable by any consumer, but callers send each
    only to routers listing it in `requirement_fields`.
    Existing `context_window` covers the largest single request, and
    `modalities: ["image"]` covers image inputs.
  - `workload`: an optional workload name for model catalog effort policy
    (§16.1.2). Modules send it only to providers advertising `select_workload`.
    A provider without the group refuses the member by name, even if null.
    With the group, null is absent; a malformed value is
    `invalid_requirements {field: "workload"}`.
  - `harness_capabilities`: an optional array of per-harness capability names.
    A caller sends it only to a provider advertising
    `select_harness_capabilities`; without that group it is refused as an
    unread requirement, `invalid_requirements {field: "harness_capabilities"}`,
    even when null. With the group, null or omission adds no explicit names.
    The defined names are `one_off`, `fork_answer`, `output_cap`, `submit_tool`,
    `final_text` and `plans` (§16.2). A name the provider does not recognise is
    `invalid_requirements {field: "harness_capabilities"}`; it is
    never silently discarded from an explicit requirement.
  - [pinned] When `harness_capabilities` is present, routing matches the union
    of its explicit names and the capabilities it infers from the other
    requirements. It infers `one_off` exactly when `tools` is `"none"`, and
    `output_cap` whenever `max_output_tokens` is present, whatever its value.
    Nothing else is inferred; in particular, select never infers `fork_answer`.
    A runner and harness pair is eligible only when its routing/v1 declaration
    lists every name in that union. A runner declaring no capabilities for a
    harness does not satisfy an explicitly sent name. When no pair is eligible,
    routing answers `no_route` with reason `harness_unavailable` and
    `detail.missing`, an object mapping each `"runner/harness"` pair to its list
    of missing names. This refusal carries no `reset_at_ms` unless the only
    runner that would qualify is just temporarily down; that case uses the
    existing down-runner timing. The successful select reply shape is unchanged.
  - [pinned] Roll out this contract first, then declare the new names in runner
    routing/v1 slots, then enable routing's reader. Callers send
    `harness_capabilities` last, only after discovering
    `select_harness_capabilities`. Until then, leaving it absent preserves the
    existing request bytes and selection behaviour.
- [pinned] A requirement member the provider does not read is refused
  `invalid_requirements {field}` naming it as sent; it is never ignored. A
  malformed requirement (a missing llm `iq`, a demand above 100, a `tools` or
  modality value this version does not define) is refused the same way,
  naming it.
- [pinned] `pin`: `"provider/model[:variant]"`. The provider is everything
  before the first `/`; a variant is what follows the last `:` after it. A
  pin that cannot be served is `pin_unavailable`; a malformed one is
  `pin_unavailable` with reason `invalid`.
  The subscription keep-free reserve and its user-pin exemption are defined
  in §9.1.
  With no fallback, routing chooses only an account for that model and
  refuses if none can serve it; it never substitutes another model.
- [pinned] `pin_origin` (optional, only with `select_pin_origin`): the closed
  value set contains only `"user"`. Absent or null means not a user pin.
  Without `pin`, or with any other value, it is
  `invalid_request {field: "pin_origin"}`. A caller sends the member only
  after the router advertises the group; a router without the group refuses
  it as an unknown member under §2.
- [pinned] A router honours `pin_origin: "user"` only from callers enrolled
  for it in the router's operator settings. The default enrollment is
  `reserved:prefrontal-core` alone, matched as the full reserved principal,
  never a module-name suffix or a scope owner. From any other caller a valid
  marker is treated as absent, never itself refused, so the member cannot
  probe enrollment. All other authorization and validation rules still apply.
- [pinned] `pin_fallback`: `"route"` beside a pin. When the pin cannot be
  served, the provider routes normally instead of refusing
  `pin_unavailable`. Routing still decides, since only it knows why the pin
  failed, and the fallback answer is still the one selection for the work
  (§1): the caller never selects again. Any other value is
  `invalid_request {field: "pin_fallback"}`, as is a `pin_fallback`
  without a pin. Without the field behaviour is unchanged.
- [pinned] `exclude`: route keys the caller will not take. A route key is
  `provider/model`; the variant and the runner are separate from it.
  Excluding a route key excludes every variant of it. An entry that is not
  a route key is `invalid_request {field: "exclude"}`.
- [pinned] **A `:` in a route key.** Some models have a `:` in their own name,
  such as `example-provider/model:35b`, and only the router can tell that from
  a variant. So the shared validators accept every entry with both parts, and
  the router reads each one in this order (`select::read_route_key`):
  1. The whole entry is a model it knows: the entry names that model.
  2. What stands before the last `:` in the model part is a model it knows:
     the entry carries a variant (`provider/model:fast`), and the request is
     refused as `invalid_request` with the list's own field. The lists name
     models, never one variant of a model.
  3. Otherwise the router doesn't know the model. The entry is no error; it
     matches nothing.

  This holds for `exclude`, `prefer`, `available_routes` and the `exclude` of a
  panel replacement. A
  provider id may itself contain `:`. A pin of `select_search` or `select_media`
  has no variant, so its whole model part is the model's name.
  A router from before 0.10.10 refuses every entry with a `:` in the model part.
- [pinned] `exclude_providers`: provider ids the caller will not take (group
  `select_exclude_providers`). It is a member of its own beside `exclude`,
  whose meaning it does not change. A provider id is the provider part of a
  route key, everything before the first `/`: it is non-empty and has no
  `/`. No answer names a route whose provider is listed, whatever its model
  or variant (`select::check_answer`). A pin on a listed provider cannot be
  served, exactly as a pin on an excluded route key: `pin_unavailable` with
  reason `excluded`, or with `pin_fallback: "route"` a fallback that is
  itself never from a listed provider. When every route the request would
  otherwise get is from a listed provider, the select is refused with the
  same `no_route` (§5.3), under the same reason and `reset_at_ms` rules, as
  a request whose `exclude` lists each of those routes. The list has the
  limits `exclude` has: no length limit, and a repeated entry is not
  refused. An entry that is not a provider id, or a member that is not a
  list of strings, is `invalid_request {field: "exclude_providers"}`. A
  provider without the group refuses the member by that same field path
  rather than ignoring it. Null is absent.
- [pinned] `runners`: runner module ids the caller can send to. Absent: any
  session-starting runner the provider knows.
- [pinned] `harness`: optional token using §1.2's pair token grammar (group
  `select_harness`). Only runners whose own declaration lists that program
  in `harnesses` are candidates. The caller picks the program, never the pair.
  Without this member nothing is filtered by harness. A malformed value is
  `invalid_request {field: "harness"}`; a provider without the group refuses
  the member by that same field path rather than ignoring it. Null is absent.
- [pinned] `prefer`: an ordered list of at most 16 route keys (group
  `select_prefer`), each `provider/model` without a variant (see "A `:` in a
  route key"), with no duplicates. Among the routes the provider would already answer for the
  request it answers a listed one when one is adequate, in list order. It
  never admits a route the request would not otherwise get, so it is not a
  pin: a listed route that is excluded, fails the requirements, has no
  runner, or is otherwise unavailable is skipped. An entry that is not a
  route key, a list longer than 16, or a duplicate entry is
  `invalid_request {field: "prefer"}`. A provider without the group refuses
  the member by that same field path rather than ignoring it. Null is absent.
- [pinned] `affinity`: an opaque key of at most 128 characters (§7).
- [pinned] `correlation_id`: opaque, at most 128 characters, echoed in logs
  only.
- [pinned] `task_ref`: an optional opaque task reference (group
  `select_task_ref`), 1 to 128 bytes, each printable ASCII `0x21`–`0x7E`.
  Spaces, control characters and non-ASCII are invalid; punctuation such as
  `:` `_` `-` `/` `.` and `#` is allowed. A malformed value is
  `invalid_request {field: "task_ref"}`. Null is absent and an absent member
  is not serialized. A caller sends it only to a provider declaring the group;
  a provider without the group refuses it by that same field path.
  The provider stores `task_ref` with the decision for attribution and per-task
  cost profiles; its retention follows the decision row's. It never changes
  which route is answered: a select with `task_ref` is answered exactly as
  the same select without it. It never appears in any answer and is never
  returned to any other caller. `route.report` needs no new member because
  it already names its decision. `correlation_id` remains log-only.
- [pinned] `concurrency_slots`: an optional hint,
  accepted for compatibility; nothing needs to send it because the router owns
  provider concurrency caps (§5.3.1). The hint's existing shape remains
  `[{key, running, limit, queued?}]`.
- [pinned] `detail`: bool; asks for the provider's explanation object.
- [pinned] `hold_ok`: bool, default `true` (group `select_hold_control`).
  `false` asks the provider not to answer an entry the runner would have
  to hold on while another can serve now (§5.4).
- [pinned] `hold_wait_max_s`: non-negative integer seconds (group
  `select_hold_control`): the caller's own cap on a hold. `0` means no
  hold. It is valid together with `hold_ok: false`, because the fallback
  that request can take may still hold, and the cap applies to it.
  Waiting on a blocked account is worth it only while the session's
  prompt cache on that account would still be warm when the account resets.
  After that the cache is lost whichever account serves. So a runner that
  knows when its cache expires sends at most the time left until then
  (its last accepted response on that account plus the cache lifetime in
  force), and sends `0` when it has no accepted response there. The provider
  keeps no cache state; the cap is the only place this bound reaches it.
- [pinned] `hold_ok` and `hold_wait_max_s` sent to a provider that does not
  declare `select_hold_control` are `invalid_request {field}` naming the
  member, `hold_ok` first when both are sent. `prefer` sent to a provider
  that does not declare `select_prefer` is `invalid_request {field: "prefer"}`,
  and `exclude_providers` sent to a provider that does not declare
  `select_exclude_providers` is `invalid_request {field: "exclude_providers"}`.
  The validator takes the
  provider's declared groups (`select::parse_select_request_serving`);
  `select::parse_select_request` declares none.
- [pinned] Any other malformed member is `invalid_request {field}` naming
  it.
- [informative] Providers and consumers may share a tier guide that places
  demand at 30, 50, 70, 85 and 100. It is guidance only; the provider's
  own mapping decides.

### 5.2 Answer

`select::SelectAnswer`:

```
{
  decision_id,
  route: {provider, model, variant?},
  runner: {module, model: {provider, model, variant?}, auth?: {pool?, credential_id?}, harness?},
  context_window, max_output_tokens,   // tokens, the resolved limits (§9.1.2), clamped to the catalog
  limits?,                             // §9.1.2, the same numbers with their sources
  expires_at_ms,
  explanation,                         // one sentence, at most 200 characters
  detail?,                             // the explanation object, when asked for and supported;
                                       // on `fell_back` it carries `pin_reason`
  pin_outcome?,                        // `"pinned" | "fell_back"`, exactly when the request pinned
  project_settings?                    // exactly when settings.project_id was sent (§5.6)
}
```

- [pinned] `runner.module` is one of the request's `runners` when the
  request sent them, and the route is never one the request excluded nor
  from a provider it excluded (`select::check_answer`).
- [pinned] `runner.model` names the model as the runner names it.
- [pinned] `auth` is present only when the provider's policy names a key
  pool. It names the key by public id only, never secret material. The
  runner sends with that key, still under its own admission check, and a
  runner refuses a key-pool send without it, except for a sign-in method the
  runner lists in `routed_accounts` (§9.3). For a listed method, the runner
  admits the account itself; it passes `auth.pool` as `account_for.pool` (or
  omits the pool), and `auth.credential_id` only as
  `requested_account.credential_id`. The account admission answer, not the
  select hint, names the credential used. A router sends such a runner `auth.pool`
  alone, never a `credential_id` of its own choice: the runner would pass it on as a fixed account. Unlisted methods and runners without
  the group keep the original rule unchanged.
- [pinned] `runner.harness` is the exact program the answered runner hosts
  the session in. With a requested `harness`, the runner must list it in its
  declaration and the answer echoes that requested value. Without one, the
  answer carries the runner's `default_harness`, else its single listed
  harness, else leaves the member out. It is never from anything but the
  runner's declaration or the request. A caller never binds a runner session
  on an answer without it. A runner declaring `starts_sessions: false` is
  never answered, regardless of harness.
- [pinned] `context_window` and `max_output_tokens` are the answered model's
  resolved limits for the priced sign-in plane (§9.1.2): the person's
  `model_limits` rules for this consumer, project and Alfonso, clamped to the
  provider's own catalog read, so a consumer sizes its work without a second
  lookup. A router that declares `resolved_limits` also sends `limits`.
- [pinned] `expires_at_ms` is in the future when the answer is given (§6).
- [pinned] `explanation` is one sentence of at most 200 characters.
- [pinned] `detail` is non-normative; a consumer never acts on it, except that
  on `pin_outcome: "fell_back"` it carries `pin_reason` naming the pin
  refusal's reason, so the caller knows why the pin was skipped.
- [pinned] `pin_outcome` is present exactly when the request pinned:
  `"pinned"` when the pin was served, `"fell_back"` when
  `pin_fallback: "route"` routed instead (`select::check_answer`). A
  fallback answer is still the one selection for the work.

### 5.3 Refusals

- [pinned] `invalid_request {field}`, `invalid_requirements {field}`,
  `unknown_consumer {consumer}`, `consumer_not_owned {consumer}` (terminal,
  never timed).
- [pinned] `pin_unavailable {pin, reason, reset_at_ms?, cause?}`. `reason` is an
  open set: `invalid`, `unknown_provider`, `unknown_model`,
  `invalid_variant`, `excluded`, `not_available`, `credential_unentitled`,
  `credential_billing_exhausted`, `cooldown`, `quota_exhausted`, `backoff`,
  `unknown_slot` (§5.6), `deprecated_upstream` (§9.2), `costs_extra` (§5.7). For exhausted quota,
  `reset_at_ms` follows the recheck rule below, not a promise of capacity at
  that time.
- [pinned] `pin_unavailable`'s optional `detail.cause` is informative. Its only
  defined value is `"subscription_reserve"`, set when every eligible subscription
  account of the pinned model is inside the operator's keep-free reserve (§9.1).
  Such a refusal keeps `reason: "quota_exhausted"` and follows the same
  `reset_at_ms` recheck rule as any quota refusal. Readers ignore `cause` and
  key on `reason`; absent `cause` remains valid.
- [pinned] When a pinned engine of a non-llm kind is refused because it doesn't
  meet the request's `requirements`, `reason` is `not_available` and
  `detail.unmet` lists the members that it fails, by their names in the request
  and in byte order, for example `["aspect_ratio", "audio"]`. So a caller can
  tell a wish that this engine can't fulfil from an engine that is away. `unmet`
  is absent when requirements aren't the reason. It is informative like `cause`:
  readers key on `reason`, and a router before 0.10.37 doesn't send it.
- [pinned] `no_route {reason, reset_at_ms?}`. `reason` is an open set:
  `no_available_model`, `missing_capability`, `context_too_small`,
  `quota_or_cooldown`, `all_inadequate`, `accounts_blocked` (§5.4),
  `harness_unavailable`, `concurrency_full` (§5.3.1), `none_without_extra_cost` (§5.7), `project_settings` (the project's own
  settings leave no provider that could do it; not timed). When no session-starting runner lists the requested
  program, answer `no_route` with reason `harness_unavailable`, naming the
  requested harness in the message; this cause is not timed. Other existing
  refusals (including `pin_unavailable` for an unservable pin) are unchanged.
- [pinned] **A timed cause carries `reset_at_ms`**: a cooldown, a backoff, or
  exhausted quota whose reset is known. A consumer
  waits until `reset_at_ms` and asks again, rather than failing its work. A
  refusal without `reset_at_ms` is not timed. `reset_at_ms` alone decides
  whether a consumer waits.
- [pinned] `reset_at_ms` is when the consumer asks again, not a promise that
  capacity returns then. For a refusal caused by exhausted quota (for example
  `quota_exhausted`, `accounts_blocked` (§5.4) or a
  quota-caused `account_pool_exhausted` (§9.1)), it is no later than the
  earliest known reset. A router may name an earlier time when a fresh quota reading could
  free capacity sooner, and the consumer then gets a fresh answer. A quota
  refusal whose reset is unknown still carries no `reset_at_ms`. Other timed
  causes (a cooldown, a backoff, `concurrency_full`, a hold's `until_ms`) keep
  their own meaning. A reader that shows a person when an account's limit
  ends reads `route.account_status` (§11.4), not this value.
- [pinned] A quota refusal (`pin_unavailable` with `reason: "quota_exhausted"`,
  `no_route` with `quota_or_cooldown` or `accounts_blocked`, or a
  quota-caused `account_pool_exhausted`) may carry `detail.limit_window`
  (added in 0.8.4, `Refusal::with_limit_window`), naming which usage limit
  is exhausted when the router knows it from the accounts' observations
  (§9.3 `limit_window`): an open string, today `five_hour`, `seven_day`,
  `monthly` or `credit`. When the exhausted accounts sit behind different
  windows, it names the one with the earliest known reset. It is display
  information only and never decides a wait: `reset_at_ms` keeps that role.
  Absent means unknown. Other codes never carry it. A runner passing such a
  refusal on as a run error copies it to `RunError.limit_window`
  (`llm-runner/v1`). Readers ignore it until they adopt it.

### 5.3.1 Provider concurrency

- [pinned] The router owns provider concurrency caps. A cap belongs to an
  account, so capacity adds across accounts, and comes from the model catalog's
  plan row with an optional operator override. If neither states a cap, the
  cap is unknown and there is no limit. A cap is never zero and is never
  learned from rate-limit errors. This contract fixes the rules, not cap values.
- [pinned] One started run counts as one slot until it finishes or the router
  releases it for idleness (§9.2). A reserved, unstarted admission also counts
  during its validity window, so simultaneous admissions cannot all take the
  last slot. Interactive head turns count toward the cap but are never refused
  for concurrency; the router recognizes them
  from the attested caller's head scope, or from `head_turn` sent by an
  attested runner under §9.1's `account_head_turn` rules, never from a
  consumer's priority declaration.
- [pinned] `route.select` passes over a route whose every eligible account is
  at its cap for the next adequate route, without widening the candidate set.
  When every eligible account for every adequate route is full, it answers
  `no_route {reason: "concurrency_full", reset_at_ms}`. The required timestamp
  is absolute Unix milliseconds: the router's earliest expected free slot, or
  30 seconds from now when unknown. This is a wait, never a failure: the caller
  waits until `reset_at_ms`, then selects again. `refusals::retry_class` returns
  `RetryAt(reset_at_ms)`, the same wait class as other timed refusals.
- [pinned] `route.account_for` skips a full account for another eligible account
  on the same route. A conversation already holding an account keeps it and
  waits instead of moving and rewriting its prompt cache. When capacity blocks
  admission it returns the same `no_route` reason and timestamp. A runner
  receiving it mid-run pauses as it does for an account limit and resumes the
  same run on its held account at the named time.
- [pinned] The same refusal may carry `waiting_for: "saved_reset"`. Then no
  place is missing: every account that could serve is at a limit that its
  provider confirmed, and the router waits while a saved reset of one of them is
  being used. `route.select` and `route.account_for` in every mode may answer it.
  `reset_at_ms` is at least one second ahead, normally five. The router answers
  this way for at most 60 seconds per need; after that it gives an account or its
  ordinary refusal. The caller waits and asks again as for a full place. The
  member only says why: a caller that ignores it, or doesn't know its value,
  behaves the same. No account counts as used up because of this refusal, and a
  repeated question may offer other accounts than the first one did.
- [pinned] An interactive head turn gets this refusal, too, but only with
  `waiting_for: "saved_reset"`. For full places alone it is still never refused.
- [pinned] Work that nobody waits for never causes a saved reset to be used:
  neither the class `background` nor a consumer that declares no class (§16.1.1).
  While a reset is being used for somebody else, such work may get the same
  refusal and wait with the others.
- [pinned] When a slot frees, priority is `interactive`, then `blocking`, then
  `worker`, then `background`. Within a class, work is first come, first served
  by first refusal time, which the router records. A lower class is refused
  before a higher class would be left without the last slot. Consumer priority
  is declared under §16.1.1, defaults to `worker` when undeclared, and may be
  overridden by the operator by consumer name. The router does not hardcode
  consumer names for scheduling.

### 5.4 Holds

This section binds a provider declaring `select_hold_control` (§4).

- [pinned] `route.select` never waits and has no hold answer. A hold
  happens only at `route.account_for`, as `account_hold {until_ms}`
  (§9.1). What select decides is whether to answer an entry whose
  eligible accounts are all blocked, so that the runner holds there, or to
  move.
- [informative] Switching models costs a full prompt-cache rebuild, so
  staying on an entry is worth a short wait.
- [pinned] An entry is one ladder entry: one route (`provider/model`, with
  its variant) of a consumer the operator routes by ladder
  (`mode: "ladder"`), in the ladder's order. A consumer routed by demand
  (`mode: "demand"`) has no entries to hold on: a model whose eligible
  accounts are all blocked is skipped for the next-cheapest adequate one.
- [pinned] An entry's accounts are every account the provider's own
  account policy lets it use for that route and consumer. A per-token
  (metered) account counts only where that policy allows falling back to
  one when the subscription accounts are blocked; while such an account can
  serve, the entry is not blocked. An entry is
  blocked when every one of them is blocked by a window. Its reset is the
  time the first of those windows ends, and is unknown when no window's
  end is known.
- [pinned] The provider keeps, per provider, `max_hold`: a safety ceiling
  on any hold, which the operator may set. The contract fixes no number;
  a router documents its own default. The operator may also set
  `hold_when_reset_within`, which has no default. The hold limit is the
  smaller of `max_hold` and the request's `hold_wait_max_s`.
- [pinned] For a blocked entry the provider decides, in this order:
  1. `hold_ok: false`: move.
  2. The reset is unknown: move. When the operator has set
     `hold_when_reset_within` and the reset is further away than it, move
     too. Unset, it adds no threshold of its own.
  3. The wait until the reset exceeds the hold limit: move.
  4. Otherwise it answers the entry, and the runner holds at
     `route.account_for`.

  Moving is going on to the next entry in ladder order.
- [pinned] With `hold_ok: false`, the provider answers the next entry in
  ladder order that has an account usable now. If none has one, it falls
  back to the `hold_ok: true` behaviour, because work that cannot proceed
  otherwise is held rather than failed: it answers the blocked entry
  whose reset is soonest among those steps 2 and 3 let through, and the
  runner holds at `route.account_for`.
- [pinned] When every entry is blocked and none resets within the limit,
  the provider refuses `no_route` with reason `accounts_blocked`.
  `reset_at_ms` is no later than the earliest known reset across those entries,
  under §5.3's recheck rule, and is left out when none is known (§5.3).
- [pinned] The provider records the request's `hold_wait_max_s` on the
  decision. A `route.account_for` naming that decision applies it too
  (§9.1).

### 5.5 `service_tier`: provider service levels

- [pinned] A router declares the optional `service_tier` group in
  `role.describe.capabilities`. A caller sends `route.select.service_tier`,
  `route.account_for.service_tier`
  and either tier member in report usage **only** to a router declaring
  that group. A non-declaring older router does not know the select member
  and could otherwise silently answer standard. A new decoder refuses an
  undeclared select member by name. Older account-admission parsers may
  silently ignore the member and pin as though `standard` was requested;
  callers must never interpret a missing `service_tier_chosen` as confirmation
  of a requested non-standard tier. Request decoding remains lenient about
  unknown members. Report usage remains strict: 0.5.5
  accepts the two defined members, and still refuses every other unknown
  member. The capability gate protects older strict report readers.
- [pinned] The optional `service_tier` on `route.select`, `route.select_panel`
  and `route.account_for` names one of six service levels. Only the three
  speed choices allow a step down. Try the levels in the indicated order,
  stopping at the first eligible level. Do not rank levels by enum order.

  | Requested | Eligible levels, in order |
  |---|---|
  | `standard` | `standard` |
  | `fast` | `fast`, `standard` |
  | `ultrafast` | `ultrafast`, `fast`, `standard` |
  | `priority` | `priority` |
  | `flex` | `flex` |
  | `spot` | `spot` |

  `priority` changes queue order, `flex` allows longer waits, and `spot`
  allows interruption. None is a speed. If no eligible route can serve an
  exact choice, return no selection. Do not silently select Standard, retry
  at another level or substitute a different choice on admission, replay,
  resume or a move. A bound decision keeps its chosen level, whichever it is.
- [pinned] With no request level, selection may use the person's explicit
  setting for the consumer (§5.6). Without a choice, automatic selection
  uses Standard only. Exclude interruptible routes, including standalone
  interruptible model IDs. `route.account_for` without a level uses the
  bound decision's choice, or Standard without a decision.
- [pinned] A non-standard offer requires the runner to support it on the
  actual provider and request format. Sharing a format is not evidence of
  support. A pay-per-token account requires a published rate for the level,
  not a subscription plan. A subscription requires plan eligibility. Offer
  one choice per distinct provider request: when Fast and Priority would
  send identical requests, offer only Fast. A catalog-paired model ID is a
  way to send a level, not another automatic selection candidate.
- [pinned] A decision or account admission records top-level
  `service_tier_chosen`. An explicit tier request carries
  that value in the answer, including a fallback to standard. Without a tier
  request, standard may be omitted to retain existing answer bytes. A runner
  receiving the decision applies the chosen level, never the original level
  that the router fell back from; account admission for the decision also
  honours that level's plan eligibility.
  `service_tier::fallback` supplies the table for `route.select`,
  `route.select_panel` and unbound `route.account_for`.
  A request carrying a `decision_id` continues to honour that decision's
  recorded chosen tier instead of deciding twice (§9.1).
  An `account_for` carrying `decision_id` returns `service_tier_chosen` equal
  to the decision's chosen tier when that tier is non-standard, whether or
  not the request repeats `service_tier`.
- [pinned] On an unbound `route.account_for` request for Priority, Flex or
  Spot, return `account_unservable` with exactly
  `detail: {"reason":"requested_tier_unavailable"}` only when the eligible
  candidate set is nonempty and complete evidence rules out the requested
  level on every candidate. This is not a quota wait. Keep existing refusals
  for unknown levels, disjoint or empty candidate sets, missing information
  and temporary holds on otherwise supported accounts. A decision-bound
  request keeps its separate `bound_tier_unavailable` reason.
- [pinned] Report usage gains optional `service_tier_applied` and
  `service_tier_served`. Applied is the abstract level actually requested,
  present for non-standard and omitted for standard. Served is present only
  on a reported wire: a runner discovery entry with `served: "reported"`,
  permitting metadata only when that response states it (runner CONTRACT §9.3.2).
  Map known values to the six levels above; preserve unmapped values verbatim.
  Never copy applied into served. A reported level determines pricing. Without
  a report, use the level requested from the provider (labelled requested),
  except that Flex and Spot reserve and price at Standard until reported. First
  verify the requested level has a published rate. Missing prices stay unknown:
  Standard is not a substitute for an unpriced level. A reservation changes
  neither the request nor the applied or served fields.
  Both new members are omitted when absent, preserving today's report bytes.

- [pinned] Requests use routing's local `ServiceTier` enum. Unknown tier-aware select or account-for
  levels are refused `invalid_request`, detail
  `{field: "service_tier", reason: "unsupported_tier"}`, not as a generic
  decode error. All tier values in records, including `service_tier_chosen`
  and report usage, are strings: readers preserve unfamiliar levels. Producers
  use `ServiceTier::as_str()` and producer-side validation of the known level
  set; applied usage permits only the five non-standard levels, with standard omitted.
  `select::check_answer` is stricter than record decoding: it also refuses an
  unrecognised `service_tier_chosen` with `AnswerProblem::ServiceTier`, as well
  as a missing or ineligible choice on an explicit request. Strict report
  member names remain unchanged; accepting a new level is not accepting a new
  member. Drift tests compare request spellings and the wire API list against
  the runner contract, which is a dev-dependency only.
  `account::parse_account_for_request_serving` validates tiers with the same
  named-field refusal helper when `service_tier` is declared. Without it,
  `parse_account_for_request` and the serving parser keep legacy behaviour:
  that member is ignored. Shared `service_tier::check_chosen` validates a
  produced chosen tier against the table above. Without a request the helper
  checks spelling only; the router must enforce the explicit setting or the
  automatic Standard rule. An `account_for` producer passes standard, or the
  decision's chosen tier, as the effective request. Record decoding preserves
  unfamiliar tier strings.

### 5.6 Independently gated select members

- [pinned] Each member below is sent only with its named group. A 0.7.0
  serving parser without the group refuses `invalid_request {field}` naming
  that member; null means absent. `select::parse_select_request_serving`
  takes the declared groups; the legacy parser supplies none.

| Member | Group | Meaning and validation |
|---|---|---|
| `pin_slot` | `select_pin_slot` | A §1.2 token naming an operator-policy slot. Sending both `pin` and `pin_slot` is `invalid_request {field: "pin_slot"}`. |
| `pin_origin` | `select_pin_origin` | Only `"user"`, beside `pin`; other values or a missing pin are `invalid_request {field: "pin_origin"}`. Caller enrollment and the reserve exemption are defined in §§5.1 and 9.1. |
| `available_routes` | `select_available_routes` | Non-empty list of `provider/model` route keys reachable by the caller's runners. Malformed entries or an empty list are `invalid_request {field: "available_routes"}`; repeated entries are allowed. |
| `prefer_prompt_cache` | `select_prefer_prompt_cache` | Boolean; breaks ties among adequate routes only, never admits a route. |
| `settings` | `select_settings` | `{project_id?, tier_consumer?}`; any other member is `invalid_request {field: "settings.<member>"}`. |

- [pinned] `pin_fallback` requires `pin` or `pin_slot`, otherwise it is
  `invalid_request {field: "pin_fallback"}`. `pin_fallback: "route"` and
  `pin_outcome` apply equally to both pin forms. `pin_outcome` is present
  exactly when either was sent, and `fell_back` carries `detail.pin_reason`.
  A `pin_unavailable` refusal names the slot as `pin`; its reason is
  `unknown_slot` for an unknown slot, otherwise the reason pinning the slot's
  route would get.
- [pinned] `available_routes` narrows routes independently of `runners` and
  `exclude`. The answered route key must be in the list.
- [pinned] `settings.project_id` is an identity-service project id, not a
  folder. The router finds the project's settings itself. A different project
  stamp is refused as §3 says. `tier_consumer` is 1–128 bytes and changes only
  whose service-tier settings are looked up, not the selecting consumer.
- [pinned] `SelectAnswer.project_settings` is present exactly when the request
  sent `settings.project_id`. It is an open set: `applied`, `none` (no project
  settings), `unresolved` (the project could not be found). An unresolved project
  never refuses selection: select as if it had no settings.
- [pinned] Settings that can't be read right now are something else (added in
  0.10.21): the service's project list or the project's folder doesn't answer in
  time. With a saved copy of the project's settings the router selects with that.
  Without one it refuses a delegated request, whose stamp names the project, with
  `routing_not_ready` and `reason: "project_settings"`, because the work would otherwise
  run where the project doesn't allow it. That holds for `route.select` and
  `route.select_panel` in every mode. The refusal may carry `retry_after_ms`. Any other request goes
  on as `unresolved`. A project named by the stamp can be missing from the list
  because it is new. It counts as `unresolved` only when the service has said so for
  30 seconds without a gap, from its first such answer on. When it didn't answer in
  between, the 30 seconds start anew with its next such answer.
- [pinned] `select::check_answer` holds the reachable-route, pin and
  `project_settings` presence rules. Prompt-cache tie-breaking is router policy
  and cannot be checked from an answer.

### 5.7 `cost: "nothing_extra"` — group `cost_nothing_extra`

An automatic task, such as the summary of a long chat, whose usual model has reached a spending limit
goes on with a model that costs the person nothing extra: one on a plan that is paid anyway, or one on
this computer. If there is none, the task waits and names the limit that stopped it. A model that a
person chose is never replaced.

- [pinned] `cost` (optional, added in 0.10.28) is an open string with one defined value,
  `"nothing_extra"`; `null` means absent and any other value is `invalid_request {field: "cost"}`. It
  stands on `route.select`, on `route.select_panel` with and without `estimate`, and on a
  `route.account_for` that names no `decision_id`. A caller sends it only to a router that declares the
  group. A router without it refuses the member by name, and the caller then waits at the limit, as before.
- [pinned] **What counts as nothing extra:** a subscription sign-in within its allowance (also a plan's own
  key, if the vault marks it `subscription_included`), and a model that runs on this computer. Never a pay-per-use key, also not a free tier that can start to cost, and never a
  plan's sign-in that would pay beyond the plan (`paid_credits`, §9.1.3). What the router doesn't know counts
  as a cost. A language model at an address of the person's own counts when its catalog row says
  `billing.costs_nothing: true`, which only the person's answer sets ("Nothing, it's my own server"), and only where
  the person put it: in the order of models for that consumer, or as the model named for it. The router never picks it by
  grade for such a request. A price of 0 without that answer doesn't count, because public lists also use 0 for trial models.
- [pinned] **It only narrows.** Requirements, exclusions, policy, project settings and the quality floor hold as
  without it. An order of models that the person set for a consumer holds, too: only those models count, each on a covered
  sign-in. A model isn't left out because it was refused before: it may have a covered sign-in, too.
- [pinned] **A pin stays a pin.** A model that is pinned, by the caller or by the person's settings for that
  consumer, is used on a covered sign-in or not at all: `pin_unavailable` with `reason: "costs_extra"`, also with
  `pin_fallback: "route"`.
- [pinned] **None:** when no route that meets the request could ever be free of extra cost,
  `no_route` with `reason: "none_without_extra_cost"`, not timed. When there is one, but it is used up or busy
  right now, the ordinary refusal with its `reset_at_ms`. The caller then waits until that time or until
  its limit no longer holds, whichever comes first.
- [pinned] **The restriction belongs to the decision.** Only a request that itself carries `cost: "nothing_extra"`
  gets the echo: the select or admission answer, or the panel answer and each seat's selection. An answer to such a
  request without the echo doesn't count as restricted. Admissions under a decision, renewals, reassignments,
  continuations and panel replacements inherit the restriction but don't echo it. The caller starts no work on an answer
  missing a required echo, waits as with a router without the group, and
  doesn't ask again in a loop. The router stores the restriction with the decision and with every admission under it. Whatever
  derives from them keeps it, also after a restart of either side and also when the request names only the expected
  pin: admission, renewal, reassignment, continuation, recovery. None of these ever gives a pay-per-use key or
  `paid_credits`. A decision that the router no longer has is refused `unknown_decision`, as always, and never answered as if there
  were no restriction. A runner can't see the restriction before routing's first answer. So a caller starts a run under
  such a decision only at a runner that declares `decision_accounts_only` (llm-runner §9.3.3), which then takes no account that routing hasn't granted. At another runner the work waits. An `account_for` with both `cost` and `decision_id` is `invalid_request {field: "cost"}`,
  because the decision says it already. Where no covered sign-in is left at admission, the refusal is
  `account_unservable` with `reason: "none_without_extra_cost"`, or `account_pool_exhausted` when one comes back at a known time.
- [pinned] **Panels:** the restriction holds for every seat, for `replaces` and for later refills. Number, diversity and quality of
  the seats stay as without it. When they can't all be filled, the answer is the ordinary shortfall
  (§11.1), and the caller starts no smaller review because of it. Seats that already work go on and never start again
  for another model.
- [pinned] **When a caller sends it:** after a run was refused by a spending limit (`spend_limit_reached`) before anything of it
  was sent, and only when CortexKit chose the model. Only the caller knows that; nobody infers it from
  a consumer's name or from `on_spend_limit`. A run that has begun never changes its model for this reason: it waits or ends. Whether
  its caller then starts a new run that builds on the finished part, on a model selected with `cost`, is up to the caller's own contract.
- [pinned] **No card first.** A caller that would select again this way sends its run with `on_spend_limit: "refuse"`
  (llm-runner §9.33), so that nobody gets a card about a model that is about to be replaced. For a limit with `scope: "sign_in"` it needs `keys_exhausted: true`
  (`budget/v1`), because otherwise another key may still have room. It never sends it because a check went
  unanswered or said `wait`. It keeps the restriction for this one piece of work, such as one summary, one run
  of a nightly task or one job of a worker, also after a restart: until the limit's `resets_at_ms`, or until it learns that the
  limit no longer holds, for example because the person raised it. The next piece of work may be selected without `cost` again.

## 6. Decisions

- [pinned] A decision is bound to the selecting `(principal, consumer)`.
  Only that caller may report it; any other caller gets
  `unknown_decision`, answered exactly as for a decision that never
  existed, so it never reveals that the decision exists.
- [pinned] After `expires_at_ms` a report on the decision is still
  accepted, but running on the decision is the caller's risk and it is not
  current routing.

## 7. Affinity

- [pinned] `affinity` is a preference keyed by `(principal, consumer,
  affinity)`. The previous decision for a key is the last decision answered
  for it, pinned or not.
- [pinned] While the previous decision's route still meets the request and
  is not fenced (the provider has stopped answering it for now: a cooldown,
  a backoff, exhausted quota, or a failure it recorded), the provider
  answers it again, so successive calls keep a warm prompt cache.
- [pinned] A failure report on that decision (§8) ends the preference.
- [pinned] Affinity is never a hard pin: a route that no longer meets the
  request is not answered because of it.

## 8. `route.report`

`report::ReportRequest`, validated by `report::parse_report_request`:
`{decision_id, outcome, runner_code?, credential_id?, reset_at_ms?, usage?,
pool?, eligibility?, request_input_tokens?, refusal_class?}`.

- [pinned] `route.report` has no `limit_window` member: an account limit wall
  (a quota window or a `credit` wall) is reported only through
  `route.account_observe` with `account_limit_exhausted` (§9.3), and a runner
  does not report it through `route.report`.
- [pinned] `outcome` is an open set: `completed`, `refused`, `failed`,
  `timed_out`, `cancelled`. `refused`, `failed` and `timed_out` are
  failures; `completed` and `cancelled` are not. An unknown outcome is kept
  and counts as a failure, so a provider never keeps preferring a route on
  a report it cannot read (`Outcome::is_failure`).
- [pinned] With `report_outcomes`, four additional values are named:
  `contract_error` (a pre-send refusal naming an invalid caller field),
  `session_error`, `interrupted`, and `launch_failed` (the run never reached
  the provider for another reason, such as runner admission or setup failure).
  A provider's refusal at launch is `failed` with its `runner_code`, not
  `launch_failed`. Failures before a provider send must not burn candidates.
  `Outcome::effect()` pins this matrix; `is_failure()` equals its availability
  penalty:

  | Outcome | Availability penalty | Affinity (§7) |
  |---|---|---|
  | `completed`, `cancelled` | no | kept |
  | `refused`, `failed`, `timed_out` | yes | ended |
  | `contract_error`, `session_error`, `interrupted`, `launch_failed` | no | kept |
  | unknown string | yes | ended |

- [pinned] `report::parse_report_request_serving(params, capabilities)` decodes
  those four strings as named variants only with `report_outcomes`; without
  it they remain `Outcome::Other` and failures as in 0.6.0. The legacy parser
  supplies no groups. Callers send `cancelled` instead of these four values
  to non-declaring routers. Declaring routers apply the effect matrix for
  availability and affinity; unknown strings retain the old failure effect.
- [pinned] `runner_code`: the runner's typed refusal or error code,
  verbatim, so the provider can tell "this route cannot serve this" from
  "this attempt failed". It is a record, not a vocabulary a router must
  parse: a refusal the router must act on travels as `refusal_class`.
- [pinned] `refusal_class` (`report::RefusalClass`), with `report_outcomes`:
  what kind of refusal this is, mapped by the runner from its provider's own
  wording. A closed set:

  | Value | Meaning | Router use |
  |---|---|---|
  | `credential_refused` | The provider refused this credential for any use: an entitlement or attestation refusal, or billing, credit or quota exhausted on the account. A subscription's spending wall reported as §9.3's `credit` is not this. | Blocks the credential. |
  | `request_too_large` | The request was over the provider's size limit. Requires `request_input_tokens`. | Records a refusal for that request size, not for the account. |

  It goes only with outcome `refused` or `failed`, and never with
  `eligibility`; either combination is `invalid_request {field:
  "refusal_class"}`. `request_too_large` without `request_input_tokens` is
  `invalid_request {field: "request_input_tokens"}`. Without the group it is
  `invalid_request {field: "refusal_class"}`. When `refusal_class` is
  present, the router acts on it and on nothing it might infer from
  `runner_code`. When it is absent, anything a router infers from
  `runner_code` is its own policy, outside this contract.
- [pinned] `credential_id` and `reset_at_ms`: when the runner reported them.
- [pinned] `pool`: the pool the refused or served model drew from (§2).
- [pinned] `eligibility`: `{scope: "model" | "account", code: string}`,
  sent instead of exhaustion when the model provider says the account
  cannot serve this model (`model`) or cannot serve at all (`account`).
  `scope` is a closed set (§2): any other value is
  `invalid_request {field: "eligibility"}`, never read as `model`. Routing
  never treats eligibility as exhaustion and never holds on it.
- [pinned] Eligibility with an exhaustion `runner_code` or with
  `reset_at_ms` is `invalid_request {field: "eligibility"}`. Exhaustion
  codes are `account_limit_exhausted` (§9.2), `account_pool_exhausted`
  (§9.1), `quota_exhausted` and `credential_billing_exhausted` (§5.3), when
  relayed as `runner_code`. A reset time implies a hold.
- [pinned] `request_input_tokens`: non-negative integer, the request's
  input size in tokens. A size-shaped refusal fences only that request-size
  class, not smaller requests that can pass.
- [pinned] `usage`: `{run_id?, input_tokens?, cached_input_tokens?,
  cache_write_tokens?, output_tokens?, reasoning_tokens?, duration_ms?,
  first_token_ms?, cost_usd?}` (`report::Usage`). The token field names and their meaning
  match `cortexkit-role-llm-runner`'s usage: `input_tokens` never includes
  cache reads or writes, which are the separate `cached_input_tokens` and
  `cache_write_tokens` counts; `reasoning_tokens` is a breakdown of
  `output_tokens`, never an addition to it; an absent count means unrecorded,
  never zero. `duration_ms` is the wall-clock
  run time and `first_token_ms` the time to the first output token, both in
  milliseconds. Every present count is a non-negative integer up to 2^53-1
  (`report::MAX_USAGE_COUNT`); `cost_usd` is the caller's own claim, a
  non-negative finite JSON number. The provider may ignore it, since it prices usage
  from its own catalog. An unknown member is refused as
  `invalid_request {field: "usage"}`. `usage` is part of the report body for
  idempotency: without `run_id`, a repeat with different usage is a different
  report and conflicts with the first, as specified below.
- [pinned] `usage.run_id`, with group `report_usage_run_id`, is an opaque id:
  1–128 characters, with no control characters. Without the group, a report
  carrying the member is `invalid_request {field: "usage.run_id"}`, never
  silently ignored. With the group, an invalid id is refused by that same
  field path. Absent means the existing per-decision reporting rule below.
  For routers that keep usage per run, different run ids on one decision each
  count, including when one decision carries several runs. A repeated
  `(decision_id, run_id)` counts once: the first report stands; later reports
  for that pair are accepted and ignored, even if their body differs. Among
  a decision's reports that carry `usage`, either all carry `usage.run_id` or
  none do: once one of each kind would exist, the later one is
  `report_conflict`. A report without `usage`, such as an outcome-only
  `cancelled` after runs that reported usage, takes no part in that rule and
  never conflicts with run-attributed reports. Reports without `usage` keep
  the per-decision idempotency rule below among themselves.
- [pinned] Where a router's usage comes from. A decision owner's report
  `usage`, when it sends one, is the only per-decision token and timing total
  this contract gives a router. Statistics meant to cover every run, such as
  per-task or per-workload token profiles, are built from it. A decision with
  no report, or a report without `usage`, is unrecorded, never zero. This
  contract doesn't oblige a decision owner to report usage. With `run_id`, the
  totals are attributed per run as above instead of treating the decision as
  a single run.
- [pinned] Token totals never establish that an account is exhausted or when
  it resets. That evidence comes from account observations (§9.2), the
  router's own provider readings, and this section's report members: an
  exhaustion `runner_code`, `refusal_class`, and `reset_at_ms`.
- [pinned] A router may also read the live step hints of runners that
  declare `step_events` (`cortexkit-role-llm-runner` §14.3). A hint may carry
  `route_decision_id` and the model call's content timings, each only when
  the runner knows it. Hints aren't stored or replayed on the bus, so a router
  that isn't listening never receives the ones it missed, and this contract
  gives it no other read of them. A router therefore uses hints only for its
  own statistics where missing some hints lowers precision without making a
  result wrong, such as a speed estimate, and never in place of report usage.
  This contract defines no speed estimate and no use of one in selection.
- [pinned] A report with `outcome: failed` and a future `reset_at_ms` fences
  only that decision's route on that decision's account until the reset:
  never the whole provider, never other accounts, never other routes. A
  caller-supplied reset further than 24 hours away is capped at 24 hours
  from now (`report::RESET_FENCE_CAP_MS`). A reset already in the past is
  not refused: the report is recorded as a failure with no fence, because a
  "retry in 5 s" landing 6 s later is a normal race. Only the decision's
  own consumer may report, as §6 says.
- [pinned] The answer (`report::ReportAnswer`) is
  `{decision_id, report_id, outcome}`: the provider's id for the recorded
  report and the outcome recorded.
- [pinned] Without `usage.run_id`, a report is idempotent on `decision_id`:
  the same body again returns exactly the first answer; a different body after the first is
  `report_conflict`. Bodies are compared as decoded, so key order, and a
  member sent as `null` instead of left out, never make bodies differ.
  `pool`, `eligibility`, `request_input_tokens` and `usage` are part of the body.
- [pinned] Refusals: `invalid_request {field}`, `unknown_decision`,
  `report_conflict`.

### 8.1 Route fact stream — group `route_fact_stream`

- [pinned] `route_fact_stream` is a whole-router `role.describe` capability.
  A router advertises it only while its bus reader is bound and its durable's
  filters cover every `route_fact.v1` subject.
- [pinned] A publisher sends a route fact as a `route_fact.v1` event. While it
  last saw the capability present, it sends the fact only as an event, subject
  to the unacknowledged-publish fallback below. It re-reads `role.describe` at
  most every 60 seconds. When the capability is absent, or no capability list
  was answered, it also sends the fact directly as `route.account_observe` or
  `route.report`. While the router is unreachable, the publisher keeps its
  last answer.
- [pinned] If a publish is not acknowledged, the publisher also sends that fact
  directly. A bus that is down never loses a fact.
- [pinned] The durable `m_striatum` belongs to the bus, owned by ck-bus. A
  router that stops its reader leaves the durable in place and reads it when
  the reader is bound again. Facts published in the up-to-60 seconds before
  publishers see the capability gone therefore arrive late, never lost. The
  event stream keeps unacknowledged messages for up to seven days within its
  size limits.
- [pinned] A fact sent both ways is applied once. The router deduplicates on
  the fact body's own keys: an observation's `event_id`; a report's
  `decision_id` plus its delivery key, `run:<usage.run_id>` when present,
  otherwise `usage` for usage without a run id, otherwise `outcome`. It never
  deduplicates on `Nats-Msg-Id`, which only deduplicates within the stream.
  Application is order-independent: a late fact, including a start arriving
  after its finish, is applied correctly.

## 9. Runner ops

- [pinned] `route.account_for` and `route.account_observe` are called only
  by attested runner modules or §13's attested media providers, except the decision-owner arm of §9.2's
  observation authorization. A caller is an attested runner module when its
  route carries a principal the daemon verified itself (`reserved:<module>`,
  proven by the launch secret the daemon handed that module), and the
  provider knows that module as a runner. Outside the §9.2 exception, any other
  caller, a `direct` client included, is refused `account_not_authorized`.
  They are separate from select, with
  their own refusals, so a consumer that only selects never depends on
  them.
- [pinned] The calling runner comes from the route; neither op carries a
  `caller` member.
- [pinned] `select_engine.media_admission`: An attested media provider has a
  daemon-verified route principal and a valid, nonce-verified
  `media-provider/v1` catalog slot. It may call `route.account_for` and
  `route.account_observe`. Its `account_for` is limited to the `(provider, model)`
  of a remote engine in that slot; any other pair is `account_not_authorized`,
  checked before decision lookup. Within the slot, an admission without
  `decision_id` is allocated by the router itself, as for a runner.
- [pinned] Accounts and credentials are named by public id only, never
  secret material.

### 9.1 `route.account_for`

The account a runner uses for a model call on a provider whose accounts
the routing provider allocates (subscription logins).
`account::AccountForRequest`, validated by
`account::parse_account_for_request`:

- [pinned] The `account_head_turn` capability group means the router reads
  `head_turn`. Runners send the member only after the router advertises the
  group: readers come first. Without the group, the member is unknown and
  refused by name under §2.
- [pinned] `head_turn` (optional boolean, default false) is valid in every
  mode, including `continue`. Absent or false means not a head turn; false
  serializes as absent.
- [pinned] A runner sets `head_turn: true` only when the session's
  daemon-stamped scope, as stamped on the owner's route to that runner, is
  a head scope. It never derives from a session class, a consumer declaration
  or any other request field.
- [pinned] A router honours `head_turn` only when the caller's attested
  principal is `reserved:<module>` and that module is in the router's runner
  set. From any other caller the member is ignored, not itself refused, and
  does not make the call a head turn. The other authorization and refusal
  rules still apply. A call whose route carries a head scope remains a head
  turn independently of the member.
- [pinned] A head turn counts toward the provider concurrency cap but is
  never refused for concurrency (§5.3.1). `head_turn` changes only that
  refusal: it never raises priority, widens eligibility, changes account
  choice or affects any other refusal.
- [pinned] `provider`, `model` (required, non-empty): the route about to be
  called, as routing names it (§2), never the runner's own name for the
  vendor. A runner acting on a select answer sends exactly that answer's
  `route.provider` and `route.model`. The route's provider owns the accounts
  (the answer's `account.provider`), and `decision_id` binds to it below. On a
  key-pool route that provider is routing's pool owner, which can differ from
  `runner.model.provider`. `runner.model` names what the runner sends the
  model call with (§5.2) and never goes in this request.
- [pinned] `service_tier` (optional): one of the six levels in §5.5.
  Sent only to a router declaring `service_tier`, with the eligibility,
  fallback and named refusal rules of §5.5. Only an eligible account is
  pinned. With a
  `decision_id`, the decision's already chosen level is honoured, not
  independently replaced. Without a tier request, standard may be omitted
  from the answer to preserve legacy bytes.
- [pinned] `card` (optional, added in 0.10.12), the one value `"never"`: the
  router asks the spending owner with `card: "never"` (`budget/v1`, "No card"),
  so that a spending limit answers `spend_limit_reached` without `card_id` and
  nobody gets a card. A runner sends it when nobody waits for the answer: a
  side question, a classification, an extraction or a one-off call. A turn of
  an agent or a worker leaves it out. Without it a card is filed for a call
  that has already failed for good; the person allows it, and nothing runs. Any
  other value is `invalid_request {field: "card"}`. It never changes which
  account is chosen, and it isn't part of what makes a repeated `admission_id`
  a conflict. Runners send it only to a router that declares
  `account_for_card` in `role.describe.capabilities`.
- [pinned] `affinity_model` (optional, defaults to `model`): the model the
  conversation's account affinity is bound to.
- [pinned] `conversation_key` (required, non-empty, at most 256
  characters): the runner's stable conversation id. One key stays on one
  account while that account is healthy, keeping the provider's prompt
  cache warm.
- [pinned] `parent_conversation_key` (optional): the same string rules as
  `conversation_key` (`CONVERSATION_KEY_MAX_CHARS`). The provider prefers an
  eligible account the parent conversation is not on, and falls back to
  the parent's account when no other is eligible. The parent conversation
  is on an account while its conversation key holds a live pin there: the
  account answered by the latest `admit`, `renew` or `reassign` for that
  key, whether or not `admission_started` has been observed. For this
  preference, an unstarted admission stops counting as live at
  `admission_valid_until_ms`, and a started one at `lease_valid_until_ms`.
- [pinned] `pool` (optional): the quota pool the requested model draws from,
  as the runner names it (§2).
- [pinned] `admission_id` (required, non-empty, at most 128 characters):
  the idempotency key. The same id and body from the same runner returns
  exactly the first answer; a different body is `admission_conflict`.
  One exception, for a run moved by `account_continue` (§9.1.1), on a router
  that declares `account_continue_resume` in `role.describe.capabilities`
  (only together with `account_continue`): once an offer for that admission
  is used, an `admit` repeating the started admission's id (a runner resuming
  the paused run) answers the run's current account, the last used offer, not
  the stored first answer, which names the original account the run paused
  on. An admission never moved replays its first answer byte for byte. A
  runner relies on this only with a router that declares it; against any other
  router it keeps the moved account from its own durable record.
  Bodies are compared with defaults applied
  (`AccountForRequest::same_body`): a member left out and the same member
  sent with its default value are the same body.
  `pool`, `parent_conversation_key`, `service_tier`, `head_turn`, `warm_credential`
  and `fork_of` are
  part of the body; an absent tier and explicit `standard` compare equal.
  The same id with a different hint is `admission_conflict`. Omitting
  `warm_credential` or `fork_of` leaves existing request bodies and fingerprints
  unchanged. A different `fork_of` under the same `admission_id` is
  `admission_conflict`.
- [pinned] `mode`: `admit` (the default), `renew` (extend the shared pin's lease)
  or `reassign` (a different account after the current one failed).
  `renew` and `reassign` require `expected_pin {id, generation}`; without
  it the request is `invalid_request {field: "expected_pin"}`, and a stale
  generation is `pin_generation_conflict`. Any other mode is
  `invalid_request {field: "mode"}`.
- [pinned] `renew` answers the pin's own account and credential, or refuses. It
  never answers another one. A pause or limit recorded after the admission doesn't
  refuse it, because the work already runs there and the vendor decides whether it
  goes on. A credential that is gone or needs a new sign-in refuses it, and so does
  a spending limit.
- [pinned] `initial_input_bytes` (default 0) and `initial_input_estimated`
  (default false): the input's size, so the allocator avoids an account
  whose window cannot take it.
- [pinned] `candidates` (optional): `{view_digest, accounts: [{account_id,
  credential_id}]}`, the accounts the runner can use now. When present, the
  provider picks only from this list.
- [pinned] A router never admits a fresh run onto a credential the vault
  reports as needing sign-in. Affinity, an explicit pin or a warm hint cannot
  override this eligibility rule.
- [pinned] `requested_account` (optional): `{account_id?, credential_id?}`,
  a hint from an explicit pin; `account_id` wins when both are present.
  It's a caller's or a person's fixed choice, and a later `account_continue` answers `caller_pinned`.
- [pinned] `warm_credential` (optional): a public vault credential id, using
  the non-empty opaque string rule of §9.2's `credential_id`. It is valid
  only in `mode: "admit"` (including the default mode); in any other mode it
  is `invalid_request {field: "warm_credential"}`. A runner sends it only to
  a router declaring `account_warm_credential` in `role.describe.capabilities`.
  A non-declaring router refuses it as an unknown member with that same
  named refusal: v1 refuses unknown members (§2).
- [pinned] The router reads `warm_credential` only when it holds no affinity
  for `conversation_key`, in practice the conversation's first admission.
  The hint never overrides an existing affinity, an explicit pin, a hold or
  a reserve. The hinted credential must pass the same hard filters and quota
  check as a cold pick. Otherwise the router ignores the hint and records
  its rejection; an unknown or ineligible hinted credential is never itself
  a refusal. When honoured, the hinted account becomes the conversation's
  affinity exactly as a cold pick would.
- [pinned] The subscription keep-free reserve is an operator setting that
  keeps a share of each subscription pool free for agents' own models. It is
  the same reserve that `warm_credential` never overrides. An agent's own
  model, and a model the operator pinned in the router's settings, are exempt
  from that reserve. Operator pins include a consumer, project or slot pin,
  a ladder step, or a request pin equal to one of those.
- [pinned] `fork_of` (optional): `{admission_id}`, with no other members.
  Its `admission_id` uses the same string rules as the request's own
  `admission_id`. It is valid only in `mode: "admit"` (including the default);
  any other mode is `invalid_request {field: "fork_of"}`. Combining it with
  `requested_account`, `warm_credential`, `parent_conversation_key` or
  `candidates` is also `invalid_request {field: "fork_of"}`.
  Runners send it only to a router declaring `account_fork_of` in
  `role.describe.capabilities`. A non-declaring router refuses it as an unknown
  member with `invalid_request {field: "fork_of"}`: v1 refuses unknown members
  (§2).
- [pinned] The parent is an earlier admission this router granted to the same
  attested caller principal, for the same provider, whether pending, started
  or finished. Every granted admission remains resolvable for `fork_of` for at
  least one hour after its pin lapses: `admission_valid_until_ms` if never
  started, otherwise `lease_valid_until_ms`. Unknown, expired, refused,
  other-principal and other-provider admissions all answer the identical
  `invalid_request {field: "fork_of"}`, without a message or other detail that
  distinguishes those cases. This does not reveal another principal's admissions.
- [pinned] A fork is admitted on the parent's exact account and credential.
  There is no grant-list lookup or score comparison, and the parent's own load
  is not counted against the fork's account choice. The subscription keep-free
  reserve does not apply, as for an agent's own model. Hard eligibility still
  applies: a credential the vault reports as needing sign-in, or an active
  refusal-backed block on that account or its pool for the requested model,
  refuses `account_hold` with `detail.reason:
  "fork_parent_account_unavailable"`. The router never falls back to another
  account. `until_ms` is always present and is a recheck time, following §5.3's
  quota-recheck rule introduced in 0.7.33: the earlier of the block's retry time
  and now plus 15 minutes, or now plus 15 minutes when no retry time is known
  (including a credential needing sign-in).
- [pinned] The fork counts as an in-flight run on its account under the
  existing concurrency rules (§5.3.1), and carries `head_turn` when the runner
  marks it under `account_head_turn` above. The fork's own `conversation_key`
  gets the parent's account as its affinity exactly as a cold pick would.
- [pinned] For an honoured `pin_origin: "user"` (§5.1), the reserve does not
  limit the pinned model's subscription accounts, exactly as for those.
  This changes only whether the reserve applies to the pinned
  model, not route choice: eligibility, holds, concurrency caps, exclusions
  and the pin's own validity apply unchanged. Without an honoured user marker,
  a request pin gains no exemption of its own; the agent-own and operator-pin
  exemptions still apply.
- [pinned] `hold_wait_max_s` (optional, default 900): the longest the
  runner waits out a short hold instead of being refused. When the
  request's `decision_id` names a decision that recorded a caller's
  `hold_wait_max_s` (§5.4), the provider holds only within the smallest of
  its `max_hold`, that recorded cap and this member.
- [pinned] `decision_id` (optional): with it, the provider honours its own
  selection instead of deciding twice. It is honoured only from the runner
  module that decision named, and only for that decision's provider and
  model. A `decision_id` that names a different runner, or a different
  provider or model, is refused `unknown_decision`, so it never reveals
  that the decision exists.

Informative runner guidance: pass the credential the host or plugin last used
for the session when the runner has no routing history for the conversation,
typically when a plugin first starts asking routing for accounts.

The answer (`account::AccountForAnswer`):

```
{
  admission: {id, state},                          // id is the request's admission_id
  account: {provider, account_id, credential_id, method},
  pin: {id, generation, affinity_expires_at_ms, admission_valid_until_ms,
        lease_valid_until_ms, mode},
  reason: {code, decision_id, policy_version, quota_fetched_at_ms?, quota_age_band},
  service_tier_chosen?: string,
  budget_hold?: {hold_id, expires_at_ms, owner?, first_step_nanos?},   // first_step_nanos: §9.1.6
  paid_credits?: true,                                 // §9.1.3
  cost?: "nothing_extra",                              // only when the request sent cost (§5.7)
  limits?: {context_tokens?, output_tokens?, source}   // §9.1.2
}
```

- [pinned] `admission.state` is an open string for logs, chosen by the router;
  neither `admitted` nor any other state word is required. Successful admissions
  are identified by the matching admission id, account provider, and decision id
  when the request carries one.
- [pinned] Renewal for LLM runs is optional. The two-minute lease, which ends
  at `lease_valid_until_ms`, only controls whether a started admission counts
  as live for `parent_conversation_key` and whether the shared pin's lease is
  current. It does not control how long a run counts toward concurrency or
  how long account affinity lasts (§9.2).
- [pinned] A runner that sends `mode: "renew"` uses a fresh `admission_id`.
  The answer echoes that id; the runner still sends observations, including
  `run_finished`, under the run's original `admission_id` (§9.2).
- [pinned] The runner reassigns after the account fails.
- [pinned] Top-level `service_tier_chosen` records the admitted tier, as an
  open string like select's record, not an additional pin member. An explicit
  tier request always receives it, including fallback to `standard`. A
  caller applies the chosen tier, never the original tier when it stepped
  down. With no tier request, absence still means standard on a declaring
  router; absence on a non-declaring router does not confirm a tier request.
  `AccountForAnswer` and `AccountPin` are non-exhaustive Rust types in 0.6.0;
  construct both types with `new` instead of literals.
  `with_service_tier_chosen` is available on `AccountForAnswer` only.
- [pinned] `reason.decision_id` is the request's `decision_id` when it
  carried one, and otherwise the provider's own id for this allocation.
- [pinned] `reason.code` is an open set, for logs; a reader never acts on
  it. This version names `affinity`, `decision`, `requested_account`,
  `headroom`, `renewed` and `reassigned`.
- [pinned] **Spend limits (`budget/v1`).** When the offered sign-in is
  pay-per-use, the router asks the budget owner (`budget.verdict`, kind
  `model`, `request_id` = this `admission_id`, `decision_id` =
  `reason.decision_id`, and `agent_id` or `on_behalf_of_agent` from the
  request's route stamp) before it
  answers, bounded and with the absent-owner rule of `budget/v1`. A
  subscription sign-in is checked only for a choice that pays beyond the plan
  (§9.1.3). On `allow` with a hold, the answer
  carries `budget_hold {hold_id, expires_at_ms, owner?}`: the runner records it with
  the run and extends it with `hold_id` before each step on that sign-in.
  `owner` (added in 0.10.21) is the module id of the budget owner that gave the hold.
  The hold goes to no other module, and the run doesn't go on at one: when another module
  serves `budget/v1` by then, the runner ends the run (`budget/v1`, "Holds"). Without
  `owner` it is `astrocyte`'s. A present `owner` that is `null`, empty or otherwise no
  module id makes the answer malformed (since 0.10.24). `budget_hold`
  is absent when no hold was placed, and a runner never reads its absence as
  "no limit". On `refuse` or `pending` the router refuses
  `spend_limit_reached` with `budget/v1`'s detail `{limit, card_id?, keys_exhausted?}` (§9.1.5).
  `card_id` means a card is open: the runner pauses the run (`spend_limit`,
  llm-runner §6) and asks again with the same `admission_id`, which returns
  the card's outcome; it never treats this refusal as final. The code is
  never used for quota; quota stays `account_pool_exhausted`.
- [pinned] **While nobody can check a limit** (added in 0.10.18). When the budget owner is
  away and `budget/v1`, "When the owner is absent or slow", says to wait, the router doesn't
  wait itself. It refuses with the error `spend_check_unavailable`, transient, not timed and
  without a `detail` member, or with one that holds only `causes` (since 0.10.38), such as the
  `database_damaged` of a budget owner that refuses with `store_damaged`. It does so only on a route that named `spend-check-wait/v1` in its
  `consumer_capabilities`. An older runner doesn't know the code and may end the run for good,
  so for it the router goes on as before.
  - A caller that names `spend-check-wait/v1` names `account-final-on-resume/v1`, too (added in
    0.10.23). After a wait the account or its price may have changed, and only a caller with both
    ends the work on `spending_placement_changed` (§9.1, `account_unservable`). The router reads both
    words when the route opens, and a route with the first one alone counts as one without it.
  - What a route has named stays as it is while the route is open. The router doesn't drop the wait
    because the budget owner is away or has changed, or because the service's list of programs is
    incomplete.
  - One bounded attempt may need more than one question, such as finding the hold again and
    then extending it. All of them share one deadline, and if one gets no answer, nothing is granted.
  - The refusal is no decision. The router records no answer, and the same question under the same
    `admission_id` is judged anew. The router can't know whether a lost answer
    left a hold or a card at the owner; asking again with the same id finds it.
  - It counts for `route.account_for` in every mode. With `mode: "continue"` it's an error
    beside the three answers of §9.1.1, not one of them: nothing is stored as the first
    answer, and the runner repeats the same question with the same `selection_id`.
- [pinned] **While earlier spending isn't added up** (added in 0.10.19). The owner answers `wait`
  only to a spender that reads it (`budget/v1`, "When earlier spending isn't added up yet"). The
  router asks for that answer only for a caller that named `spending-unsettled/v1` and may be
  asked to wait at all (the bullet above): its route names `spend-check-wait/v1` and
  `account-final-on-resume/v1`, too. For every other caller it asks as before. On `wait` it doesn't wait itself. It refuses with the error `spending_unsettled`, transient, not timed, with the
  detail `{retry_after_ms, choice}`. `retry_after_ms` is the owner's. `choice` is the router's own
  text for the account, the model and the price that it asked about: 1 to 256 printable ASCII
  characters without a secret, and nobody else reads anything out of it.
  - `wait` is no reason to pass over an account: the router doesn't go on to the next one, neither to
    another key nor to a plan.
  - The refusal is no decision, and the router records nothing. The caller keeps the time. It repeats
    the same question under the same `admission_id` (with `mode: "continue"`, `selection_id`) and
    sends the `choice` back in the request's member `choice`. That holds for every mode; a `renew` or
    `reassign` repeats with the id that it was first asked with. The member isn't part of what makes a
    repeated id the same question, and it isn't logged. On a route without the three words it is refused
    with `invalid_request {field: "choice"}`.
  - A question with `choice` is judged by the usual rules, and it's granted only when the router comes
    to the same choice and the owner then answers `allow`. The router compares first: about another
    choice it doesn't ask the owner at all, because the question alone can set money aside or file a
    card. When it comes to another one, or the owner gives
    no answer or isn't there any more, the router refuses `spending_unsettled` again, with the
    `choice` that the caller sent and one second as `retry_after_ms`. Any other refusal stays what
    it is, and a grant that is recorded already under the id is repeated. That holds after a restart
    of the router, too, because the caller brings what counts.
- [pinned] The router passes a limit on in two places: `detail.limit` of that
  refusal, and `result.detail.limit` of a continuation offer (§9.1.1). In both
  it keeps `held_nanos`, and any later member that `budget/v1` adds, only for a
  runner whose `route.open` named `open-spend-limit/v1` in its
  `consumer_capabilities`, and leaves them out for every other one. The route
  that asks decides, also when the router repeats an answer that it recorded
  for another route. `causes/v1` and `account-final-on-resume/v1` have no part
  in it.
- [pinned] Refusals: `invalid_request {field}`, `unknown_decision`,
  `account_not_authorized`, `auth_required`, `account_hold {until_ms}`
  (timed), `no_route {reason: "concurrency_full", reset_at_ms}` (§5.3.1)
  (timed), `account_quota_unknown`, `account_pool_exhausted
  {reset_at_ms?}` (timed when the reset is known; for exhausted quota, the
  recheck time follows §5.3),
  `account_pool_reserve_limited`, `account_selection_disabled` (not timed),
  `account_selection_unavailable` (transient, not timed),
  `account_unservable {reason, ...}` (permanent, not timed),
  `admission_conflict`, `pin_generation_conflict`,
  `spend_limit_reached {limit, card_id?}` (a spending limit the person set;
  see the spend-limits bullet above), `spend_check_unavailable` and `spending_unsettled
  {retry_after_ms, choice}` (both transient, only to a caller that knows them; see the same bullets).
- [pinned] `account_selection_disabled` means account selection is off on
  this router; use your own credential. The switch is module-wide, never
  per provider or per pool. The refusal is untimed and carries no
  `reset_at_ms`. A caller must not treat it as exhaustion or a hold, and
  must not retry against another provider expecting a different answer.

### 9.1.1 `account_continue`: continuing a paused run

- [pinned] A router opts in by declaring `account_continue` in
  `role.describe.capabilities`. A runner sends `route.account_for` with
  `mode: "continue"` only to a declaring router. A non-declaring router
  refuses `invalid_request {field: "mode"}`, as for an unknown mode, never
  as a continuation answer. Legacy account requests, replies and their parser
  remain unchanged. The additive `account_continue::ContinueRequest` and
  `parse_continue_request(params, describe)` handle only this mode.
- [pinned] A router opts into sign-in continuation by also declaring
  `account_continue_signed_out`, only together with `account_continue`.
  A runner sends a `signed_out` continuation only to a router declaring both;
  unknown support counts as no. A router without the additional capability
  refuses `invalid_request {field: "exhausted.limit_window"}`, exactly as for
  any unknown window.
- [pinned] A router opts into continuation after an empty key by also declaring
  `account_continue_billing`, only together with `account_continue`. A runner
  sends a `billing_exhausted` continuation only to a router declaring both;
  a router without it refuses `invalid_request {field: "exhausted.limit_window"}`.
- [pinned] Only the runner itself, on its own routing route, sends this
  request, for a run it has durably paused on an account usage limit,
  under `account_continue_signed_out`, for sign-in, or, under
  `account_continue_billing`, for a key without credit. The
  session's owner and plan composer never send it; the router answers it.
  The route authenticates the runner under §9; no body member supplies
  caller identity.
- [pinned] Sign-in continuation requires a definite signal: the vault reports
  that the credential needs sign-in, or the provider refuses with an
  authentication-class 401 or 403 after a freshly loaded token. These are
  the same signals that pause a run for sign-in. An unreachable vault,
  transient error or timeout never triggers it. A run already paused for
  sign-in may ask once per pause, with a new `selection_id`, when the runner
  next re-checks that pause; transport retries still keep the same id.
- [pinned] Billing continuation requires proof that the prepaid balance of a
  pay-per-use key is used up: the same exact evidence of the provider that
  allows `credential_refused` for used-up billing (§9.3). And the refused
  request must be certain to have done nothing: the provider answered it with
  that refusal, before any content, tool call or usage. These never trigger it:
  a subscription's `credit` wall (§9.3), a refusal because this one request is
  too large or too expensive for what is left, a spending cap that somebody set
  at the provider or in CortexKit, and any request whose outcome is unknown.
- [pinned] For an empty key the runner sends the `credential_refused`
  observation, durably records that the run stopped at this step, and asks at
  once, without a pause that a person sees. With an `offer` it sends the refused
  step again on the new account, from the stored history. Tools that finished
  are part of that history and never run again. With a `hold` that has
  `until_ms` it pauses the run, as `spend_limit` for `spend_limit_reached` and
  as `account_limit` otherwise, and asks again then. With any other `hold`, and
  with `refuse`, the run ends with the provider's `billing_exhausted`, as it
  does under a router without this capability. The switch itself asks nobody;
  the spending check of the new key may, as for any request.
- [pinned] `card` (optional, `"never"`) counts here as in §9.1, for every reason
  to continue. A runner sends it for a run that doesn't wait at a spending limit
  (llm-runner §9.33), and only to a router declaring `account_for_card` and
  `account_continue_billing`; another one refuses it by name. The router then
  answers a limit without a card, and the runner ends the run with
  `spend_limit_reached` instead of pausing it. `card` isn't part of the question
  that a `selection_id` stands for.
- [pinned] The request is `{mode: "continue", run_id, admission_id,
  conversation_key, previous_decision_id, exhausted, selection_id, card?}`.
  `admission_id` always stays the original admission, not a new one.
  A lapsed lease does not prevent continuation.
  `previous_decision_id` names the decision the run is currently using:
  the admitted select decision, or, after an earlier switch, the offered
  decision it switched to. For a run admitted without a select decision,
  it initially names the account decision from the admission's
  `route.account_for` answer (`reason.decision_id`); after a switch, it names
  the account decision that continuation offered.
- [pinned] The router resolves `previous_decision_id` in both select decisions
  and account decisions. An account decision is accepted only if it belongs
  to the same `admission_id`; an account decision from another admission is
  refused with `kind: "refuse", routing_code: "unknown_decision"`, exactly
  like an unknown id. The router binds the decision to the paused run and
  keeps everything the admission fixed: provider, model, auth method, owner
  scope and harness. Only the account may change, whether the predecessor
  is a select decision or an account decision.
- [pinned] Resolving account decisions adds no wire member or capability.
  A router that does not implement it answers `unknown_decision` as before.
  The runner handles that continuation refusal by keeping the run paused on
  its original account: for quota exhaustion, resume only after that account's
  own reset; for `signed_out`, wait for a person to renew sign-in. It does not
  ask again for this pause; a later pause may ask with a new selection id.
- [pinned] Owner scope is the owner derived under §3 and stamped on the
  previous decision, together with that decision's scope stamp. An offered
  decision must keep the same owner and an exactly equal scope stamp: the
  same present or absent project id, workdir, session and run values.
  Unscoped selection keeps the selecting module as owner (§3); the runner's
  request body never replaces the stamped owner or scope.
- [pinned] The spending attribution of the original admission counts to the
  decision like its scope: the agent, or `on_behalf_of` with its project, where
  an absent value is a value of its own. The router compares it exactly before a
  new spending check and before it repeats a saved offer. Another attribution,
  or one that it has no record of, is answered `kind: "refuse",
  routing_code: "unknown_decision"`, as for a decision of another admission,
  and starts no spending and no card.
- [pinned] `exhausted` is `{credential_id, account, limit_window, pool?,
  resets_at_ms?, retry_after_s?, observed_at_ms}`. `account` is the public
  account id, with the meaning and string type of §9.2's `served_account_id`;
  `credential_id` likewise uses that report's public string id. Window and
  pool are strings and times are unsigned integers, reusing §9.2's evidence
  types. `limit_window` must be `five_hour` or `seven_day`, `signed_out`
  under `account_continue_signed_out`, or `billing_exhausted` under
  `account_continue_billing`; `observed_at_ms`
  is the original observation time in Unix milliseconds. `resets_at_ms` is
  Unix milliseconds, and `retry_after_s` is a duration in seconds. The router
  records this evidence too, not merely the selection request. `signed_out`
  and `billing_exhausted` are not usage windows: they name why the account
  cannot serve. With either, `resets_at_ms`, `retry_after_s`
  and `pool` must be absent, not even `null`; a present member is
  `invalid_request {field: "exhausted.<field>"}`. `observed_at_ms` remains
  required. While the vault lists that credential as unusable, the router never
  selects or offers it, with no time limit and not until a reset. If the vault
  never reports it unusable, the router may apply its own bounded fence and
  then probe the credential once, so a single refusal the vault disagrees
  with cannot bar a working sign-in. The run that reported it is never
  offered that credential again.
  `billing_exhausted` belongs to the credential and has no time: outside this
  run the credential is blocked as §9.3 says for `credential_refused`. No
  continuation of this run offers it again, nor any other credential that was
  refused to the run before, also not after somebody added credit, after a
  restart of either side, or under a later admission with the same `run_id`,
  for example after a change of the model in the middle of a turn. That later
  admission itself follows the ordinary rules: it may name such a credential
  once the router knows that it has credit again.
  This record is only for quota exhaustion, the definite sign-in signals and the
  proof of an empty key above, not arbitrary observations: a `credit` wall
  (§9.3) still does not trigger continuation.
- [pinned] Required ids are non-empty opaque strings. `selection_id` has
  the same syntax as `admission_id`: at most 128 characters, no parsing or
  case folding. `admission_id` and `conversation_key` retain §9.1's bounds.
  Pools retain §2's syntax. Malformed requests are `invalid_request` naming
  the field (nested evidence uses `exhausted.<field>`).
- [pinned] `selection_id` is stable across transport retries of the same question,
  scoped to the calling runner. A new id means a fresh eligibility check.
  A transport failure is not any continuation answer; retry it with the
  same id.
- [pinned] The same question means equal parsed `run_id`, `admission_id`,
  `conversation_key`, `previous_decision_id` and `exhausted`
  (`ContinueRequest::same_question`). Reusing a selection id with any of
  these different is refused before replaying a cached answer, using the
  ordinary refusal envelope: `invalid_request {field: "selection_id"}`.
  The first answer stands and is not replaced. Comparing after parsing means
  absent and `null` optional quota evidence members are equal (§2); those
  members are forbidden for `signed_out`. A different `limit_window` is a
  different question, including changing a usage window to `signed_out`.
- [pinned] A valid, authorized continuation request has exactly one of three
  `account_continue::ContinueAnswer` outcomes. The wire tag is `kind`:

  ```json
  {"kind":"offer","credential_id":"credential-b","account":"account-b","decision_id":"decision-b","valid_until_ms":1900000000000}
  {"kind":"hold","routing_code":"account_pool_exhausted","detail":{},"until_ms":1900000000000}
  {"kind":"refuse","routing_code":"account_selection_disabled","detail":{}}
  ```

  The `offer` shape also has `limits?: {context_tokens?, output_tokens?, source}` (§9.1.2)
  and `paid_credits?: true` (§9.1.3).

- [pinned] A continuation onto a pay-per-use sign-in is checked against the
  person's spend limits like `route.account_for`: the router extends the
  run's existing hold (`hold_id` from the run's admission, the new decision id as
  `decision_id`, and a `request_id` made from the continuation and the sign-in it
  would offer, for example `<admission_id>:<selection_id>:<credential_id>`).
  The same offer asked again uses the same `request_id`; another sign-in another
  one, so a question that is open for one sign-in never counts for a different
  one. (Until 0.10.13 the `request_id` was the continuation's admission id alone.)
  If the router lost the hold's id, for example in a restart, it asks the budget
  owner for the placement again without a `credential_id`, and extends the hold it
  gets back. An extension that was granted for an offer that never went out stays
  reserved until the run's hold is settled or released. At a limit it answers `{"kind":"hold","routing_code":"spend_limit_reached",
  "detail":{limit, card_id?},"until_ms":<limit.resets_at_ms>}`. The runner
  pauses the run as `spend_limit` (llm-runner §6), not `account_limit`. Because
  the first answer to a `selection_id` stands, the runner asks again with a
  fresh `selection_id` to learn whether the limit was raised or the card
  approved before `until_ms`.
- [pinned] For `billing_exhausted`, the router offers another pay-per-use key
  that the run was allowed to use: never one outside the caller's candidates or
  pin, never another service tier. A key whose balance was read as empty isn't
  offered. One without a reading may be, after those with credit; a missing
  reading is never reported as credit. The spending check above is asked for the
  new key before the offer is stored. A stored offer is repeated unchanged, as for
  any `selection_id`; a question that got no stored answer is checked again, for
  the key that would be offered now. When the budget owner can't check the new
  key at all, for example because it is too old, the answer is a `hold` without
  `until_ms`, and the run ends. When it only doesn't answer, the rules for an
  unanswered check hold.
- [pinned] An `offer` authorizes switching only this run to that credential
  and account pair. It always has the same provider, auth method, model and
  owner scope and harness as the previous decision, including when that is
  an account decision from a select-less admission or an earlier continuation.
  Never cross API-key/subscription boundaries, providers, models, owner scopes
  or harnesses; never change the run's
  frozen session plan (the llm-runner contract's §10.1), tool set or renderer.
  Never offer the exhausted account while its limit holds. For quota exhaustion
  that is until its reset, or until a later reading proves an earlier one (next
  paragraph); for `signed_out` and `billing_exhausted`, follow their rules
  above. Never offer an account under a known hold for the relevant
  window or pool.
- [pinned] The exhausted account is open again before the reset it named when a
  reading taken after the refusal shows that window at most half used. After a
  confirmed limit only a reset does that: the provider's own, or a saved one that
  was used. A reading just below the limit is no proof, because readings lag
  behind. The router may then offer that account to the same run, also when it is
  the only account, so an `offer` can name the account that the run is already on.
  A runner accepts it like any other offer.
- [pinned] While a saved reset is being used (§5.3.1), the answer is
  `{"kind":"hold","routing_code":"account_pool_exhausted",
  "detail":{"waiting_for":"saved_reset"},"until_ms":<at least one second ahead>}`.
  The runner keeps the run and asks again at `until_ms` with a new
  `selection_id`. A runner that doesn't know the member treats the hold as any
  other.
- [pinned] Reserve an offer once per `selection_id`. A retry with the same
  id returns the identical offer, including its decision and expiry, and
  never reserves twice. The offered `decision_id` links to
  `previous_decision_id`, so pricing and per-task records follow the switch.
  This link is the same for a select or account predecessor; the offered
  account decision belongs to the original `admission_id` and can be named
  by the next continuation.
- [pinned] The runner validates that `valid_until_ms` has not passed and
  that it can load the offered credential for the decision's provider and
  auth method, then durably records the switch before any send. The runner
  must not use an expired offer, and asks again with a new id instead.
- [pinned] The runner marks the offer used in one of three ways, and the
  router treats the first one it receives before `valid_until_ms` as use:
  - a `route.report` under the offered `decision_id`;
  - a `route.account_observe` `admission_started` under the run's original
    `admission_id` and `run_id`, naming the offered `credential_id` and
    `served_account_id`, sent after the switch is durably recorded and
    before any `attempt` observation on the new account;
  - as a backstop for a lost frame, the first `attempt` observation under
    that admission and run naming the offered account.
  Marking used is idempotent. An `admission_started` or `attempt` naming an
  account with no open offer for that admission and run (expired, released
  or superseded) is recorded as an observation only. It never creates or
  revives a reservation, and never marks a released offer used. An offer
  not used by `valid_until_ms` is released.
- [pinned] Observations after a move stay under the original `admission_id`
  and name the account in use; they carry no decision id. One `run_finished`
  under the original admission frees the run's concurrency slot and releases
  every reservation the run holds, the original one and each used offer alike.
- [pinned] `hold` is not an error: no compatible account is available right
  now. It carries `{until_ms?, routing_code, detail}`. The run stays paused;
  the runner asks again at `until_ms` or on its own wake, with a new selection
  id for a fresh check. Absent `until_ms` means unknown, never "now".
  `ContinueAnswer::wait_until_ms` preserves that distinction.
  For `signed_out`, the run waits for another compatible account, never for
  the signed-out account; it asks again at `until_ms` with a new id.
- [pinned] `refuse` carries `{routing_code, detail}`: the router will not
  offer a switch for this pause. Examples are a caller-pinned account—an
  admission whose `requested_account` came from an explicit pin—
  (`routing_code: "pin_unavailable"`, `detail.reason: "caller_pinned"`),
  router policy forbidding failover (`"pin_unavailable"`, `"failover_forbidden"`),
  an unknown or mismatched previous decision (`"unknown_decision"`), or
  selection disabled (reuse `"account_selection_disabled"`). These are
  continuation outcomes, not the legacy refusal envelope. The run stays
  paused on the original account. For quota exhaustion it resumes only after
  that account's own reset passes; for `signed_out` it stays paused for
  sign-in, waiting for a person as before; for `billing_exhausted` it ends, as
  said above. The runner does not ask again for this pause. A later
  pause of the same run may ask again with a new selection id.
- [pinned] The permanent causes in §10's `account_unservable` refusal answer
  `kind: "refuse", routing_code: "account_unservable"`, never `hold`:
  disjoint candidates, a bound service tier unavailable on every eligible
  account with no known hold time, unreadable stored tier state, an allocator
  invariant failure, or the legacy `no_eligible_account` condition. These
  causes do not start a sign-in pause. `account_selection_unavailable` is only
  for temporary conditions that a later retry can fix, never these causes.

### 9.1.2 `limits`: resolved context and output limits

A router that declares the `resolved_limits` capability group answers every
admitted `route.account_for` (every mode, including `continue`, §9.1.1) and
every `route.select` with the context window and output cap the run must use,
resolved from the person's limit rules and clamped to the catalog. Readers
come first: a router declares the group only after the runners that freeze
`limits` are placed.

- [pinned] `limits` is `{context_tokens?, output_tokens?, source}`
  (`limits::ResolvedLimits`). Both numbers are `u64` tokens for the admitted
  model on the admitted account's sign-in plane (for `route.select`, the
  priced plane). A number is absent only when the catalog has no figure and
  no rule sets one; a reader then keeps its catalog behaviour.
- [pinned] `source` is `{context_tokens?: Source, output_tokens?: Source}`,
  one entry per present number, where `Source` is `{from, level?, key?,
  workload?}`: `from` is `catalog`, `rule` or `fallback`; for a rule, `level`
  is `alfonso`, `project`, `workspace`, `computer` or `all_computers`, `key`
  the rule's `<provider>` or `<provider>/<model>` key and `workload` the
  consumer prefix that matched. All are open strings; unknown values are
  ignored. `source` is for display only: a reader never branches on it.
- [pinned] **Resolution belongs to the router alone.** The most specific
  matching rule wins (Alfonso, then project, workspace, this computer, all
  computers; within a level a model key beats a provider key, and the longest
  workload prefix beats the key's own values), and the result is clamped to
  the catalog: a rule can only lower a limit. An Alfonso rule applies only to
  a call with a daemon-attributed Alfonso. The catalog's `limit.output` counts
  as unknown when it is null or at or above the context window; the router
  then answers `output_tokens: 32000` with `from: "fallback"`. Runners never
  re-derive any of this.
- [pinned] **Runners freeze it.** A runner freezes `limits` into the run when
  the run is admitted, requests exactly `output_tokens` from the provider, and
  sends the same number as the run's output reserve wherever it reports one.
  On an account move within a run (`continue` or a switch) it takes, per
  number, the lower of the frozen value and the move's `limits`, recorded
  before the next request. A run with no routing answer uses the catalog. A
  caller's own `context_limit` or `max_output_tokens` only lowers further.
- [pinned] **Fit.** When a `route.select` request states a `context_window` or
  `max_output_tokens` floor (§5), a candidate whose resolved limit is below
  it is not eligible, exactly as a smaller catalog figure would make it.
  Requests without a floor are unaffected.
- [pinned] Vectors: `limits.json` in `test-vectors/routing-v1/` (an admitted
  answer where a project rule wins, a placeholder fallback, a `continue` that
  lowers on a plane change, and a select), recorded from a router's real
  handlers.

### 9.1.3 `paid_credits`: a plan's sign-in that pays extra

Some plans let a person go on after the included amount is used up, and charge for it: credit
bought for a ChatGPT plan, extra usage on a Claude plan. (Added in 0.10.15.)

- [pinned] `paid_credits: true` stands on an `AccountForAnswer` or an `offer` when the router
  chose a plan's sign-in and, by what it knows, this work is paid on top of the plan. It is the
  router's estimate and no bill: what the provider itself says about one request counts more.
  The member is `true` or absent; a reader takes `false` for absent. Absent means that nothing speaks for a paid extra. It doesn't
  say that the plan pays, and no reader infers a mark from a balance.
- [pinned] The mark belongs to this one choice, not to the account. Each answer, renewal,
  reassignment, offer and side question has its own, also for the same sign-in, and a new choice
  replaces the old mark whole, so absence clears it. The same question asked again gets the
  recorded mark back. A refusal and an offer that isn't used change nothing.
- [pinned] The runner keeps the mark with every attempt that it sends on that choice, through a
  retry, a pause and a restart, and reports it with the attempt's usage. It never finds one by
  looking for the last choice with the same sign-in, and a side question never takes its parent's.
  Where it goes on with an earlier choice, because routing doesn't answer or because it only
  keeps a cache warm, it keeps that choice's mark, for exactly that sign-in.
- [pinned] A marked choice is money. The router asks the budget owner before it answers, as for a
  pay-per-use sign-in, with an estimate at the rate of the extra, and without an estimate when it
  knows none: never at the plan's rate, never zero. The runner asks before each step on it, also
  when the answer has no `budget_hold`.
- [pinned] When a running admission's choice turns from unmarked to marked on the same sign-in,
  that is a new charge with its own question to the budget owner, never a renewal of an earlier
  one.
- [pinned] A runner that doesn't know the member ignores it and counts such work as the plan's,
  as before.

**Whose sign-in paid.** Two bills for the same extra can look alike, and a sign-in's name says
nothing: a person may call it anything. So the record of an attempt says what was chosen.
(Added in 0.10.27.)

- [pinned] A runner that keeps a record per attempt for the spending owner adds
  `sign_in: {provider?, auth_method?}` (`sign_in::AttemptSignIn`) to it when the attempt can be
  paid on top of a plan. `provider` is the sign-in provider that was matched when the credential
  was selected; `auth_method` is what the vault said of that same credential at that moment
  (§1.3).
- [pinned] The first provider of a list, a label, a catalog alias and a gateway are no
  `provider`. A credential's id is evidence of neither member.
- [pinned] Both are fixed when the credential is selected and go with the record through a
  refresh of the token, a fork, and a request that is built or sent again. Nobody fills them in
  later from today's accounts or today's vault. What isn't known is left out, and older records
  have neither. An empty object isn't written.
- [pinned] A continuation (§9.1.1) keeps both only when the router was held to the same provider
  and the method was known; otherwise its record has none, until a credential is selected anew.
- [pinned] They are evidence beside the attempt's identity: two records that differ only in them
  are the same attempt. The spending owner uses them only when that credential is the one that
  the charge names.

### 9.1.4 `pool_reset`: when the first of several accounts can go on

A chat shows a person when its account's limit ends. With several accounts that is the wrong
time: another one may be free days earlier. The router knows them all, so it says so, for a
person to read. Nobody plans a retry by it.

- [pinned] `pool_reset` is `{accounts, resets_at_ms?, limit_window?}` (added in 0.10.25). It
  may stand in two places of a `route.account_for` answer, in every mode:
  1. in the `detail` of a refusal, when that is a quota refusal (§5.3) or one for an account's
     reserve;
  2. beside `until_ms` in a continuation's `hold` (§9.1.1) for one of these two causes. The
     hold's own `detail` stays as it is.
  It needs no group: a reader that doesn't know it ignores it. No other answer carries it.
- [pinned] `accounts` is the number of different accounts, at least 1, that could serve this same
  request if none of them were at a limit: after its candidates, payer, method, service tier, model
  and failover rules, and with the account that has just reached its limit. Two sign-ins to one
  account count once. A pin leaves one. An account whose sign-in or payment doesn't work isn't
  counted. When the router isn't sure of the number, it leaves out the whole object: a guessed 1
  would let an app name the wrong date.
- [pinned] `resets_at_ms` and `limit_window` stand together or not at all. For each of these
  accounts the router takes the last reset among the windows that block it now, a reserve's window
  included, and then the earliest account. It uses only resets that the provider stated (§9.2:
  `header` or `body`), never a retry time, a probe, a cooldown or a time worked out from the
  percentage used. An account with a blocking window whose reset isn't known is left out of the
  comparison, so the time is the earliest one that is known. `limit_window` is the winner's
  window, spelled as in §9.3, and open.
- [pinned] It is a snapshot from the moment of the answer, made from what the router has in memory
  for this decision: no added request and no added read. It changes neither the choice of an account
  nor `reset_at_ms`, `retry_after` or `until_ms`, and nothing is decided by it.
- [pinned] What an app shows (`llm-runner/v1` §6.8 says where it reads it):

  | `pool_reset` | The app shows |
  |---|---|
  | with a time | this time |
  | `accounts` above 1, no time | no date, and never the failed account's |
  | `accounts` 1, no time | the failed account's own reset, if there is one |
  | absent (older parts) | the failed account's own reset, worded as that account's |

### 9.1.5 Another key at a key's own limit — group `account_for_other_key`

`budget/v1`, "Another key at a key's own limit", says when work goes on with another key, that nobody
is asked, and what a key's own limit and a wider one are. The router looks for the key, and the runner decides whether a step
may be sent on it.

- [pinned] **Which keys:** pay-per-use keys of the same provider that serve the same model at the same service tier,
  among the caller's candidates, and not blocked (§9.3). Never another key than a pinned one, never a
  plan's sign-in, also not one that would pay extra (§9.1.3), and never another provider or model.
- [pinned] **At admission** (added in 0.10.28; every router of this version does it, declared or not): when
  the budget owner refuses the placement for a pay-per-use key by the key's own limit, the router asks
  for the next key, in its usual order, before it answers. It asks for every key with `card: "never"`, the last
  one included. The first key with an `allow` is the answer. When every key was refused by its own limit, it asks once more, without the
  member, for the first key; when a wider limit ended the search, for the key that this limit refused. That answer counts. A request that says `card: "never"` itself
  gets the refusal of that same key instead, without another question.
- [pinned] The router searches only while the budget owner lists `budget-strict-placement/v1`, and sends `strict_placement: true` with every question of a
  search. At an older owner the first key's answer counts, as before 0.10.28.
- [pinned] All these questions name the same `request_id`, this `admission_id`. **The question about the first key needs no write before it is sent.** The
  router starts storing when the answer to it is a definite refusal, by the key's own limit or by a wider one. From then on it stores before every further
  question, the last one included, which key it names and whether a card is allowed.
- [pinned] After a lost answer or a restart the router first repeats exactly the question that is open, an unsettled one with its `choice` included. With
  nothing stored that is the question about the first key. If the router can't build that one again exactly, it doesn't go on to another key: it
  answers by the rules for an owner that isn't settled (§9.1). Once a search is stored, it never begins again with the first key under the same id.
- [pinned] **The same `admission_id` again after every key was refused by its own limit** (added in 0.10.39): a runner whose message waits for money repeats
  it about once a minute, and the person may have raised the limit of any of the keys. The router first repeats the last question, the one about the first key.
  If its own limit refuses it again, the router asks for each other key once more, in the usual order and with `card: "never"`. The first `allow` is the answer;
  without one, the refusal that it has just got for the first key is. A wider limit or a card in that first answer ends it there. It stores each question before
  it asks, as above.
- [pinned] **During a run** a step can be too much for the run's key although the admission wasn't. The runner then
  asks `route.account_for` as for any admission, with a new `admission_id`, the same `conversation_key`, provider, model, service tier
  and `decision_id`, and with `other_key: {admission_id, limited_keys}`:
  - `admission_id` is the run's present admission. The router keeps to what that one fixed; an expired decision doesn't matter here.
    If it belongs to another runner or conversation, has ended before this `admission_id` was first asked about, or fixed another provider, model or tier, the refusal is
    `invalid_request {field: "other_key.admission_id"}`. If the caller has no admission of this id, or the router doesn't know it any more, `no_other_key`; it never looks among other callers' admissions.
  - `limited_keys` are the `credential_id`s whose own limit refused this very step, the run's present key among them: 1 to 64, each once, none
    empty; anything else is `invalid_request {field: "other_key.limited_keys"}`. The router doesn't offer them here. It
    blocks them for nobody else and remembers nothing of the list beyond this admission.
  - The member is part of what makes a repeated `admission_id` the same question. The router looks for a recorded answer to it first, before it checks
    any of this. So a repeat gets the same grant, also when the earlier admission has ended since, and never starts a second search.
- [pinned] For a request with `other_key` every question to the budget owner carries `card: "never"`, the last one, too. The router files no
  card and asks no last question for the first key; that is the runner's.
- [pinned] **Its answer** is a grant like any other, or a refusal:
  - `no_other_key {keys_exhausted?: true}` (transient, not timed): there is no key to offer. The member is present exactly when each key that the run
    could use is on the list or was refused by its own limit during this search. The router names no limit, because it doesn't know the one that
    refused the step. Without the member something stayed open, for example a blocked key.
  - `spend_limit_reached {limit}`: a wider limit ended the search. Never with `keys_exhausted`.
  - The refusals for an owner that is away or not settled (§9.1), as for every admission.
- [pinned] A grant of this kind is **provisional**. The conversation stays on its present account, and its pin doesn't move, until the runner reports
  `admission_started` for the new admission, and then only if the active pin is still the one of the grant's time, renewed or not. Otherwise the newer pin stays, and the run goes on with its key. It doesn't end or replace the earlier one. The runner that doesn't use it releases first the new
  hold (`budget.release`) and then the admission (`route.account_release`); the router releases it by itself only when it lapses.
- [pinned] The step's cost isn't in the request. The router's own question reserves what it always does; the runner extends
  the new hold by the whole step before it sends (llm-runner §9.41). So a key can be granted here and
  still be refused for the step. The runner then asks again, with a new `admission_id` and one more entry.
- [pinned] **At admission, too, `keys_exhausted: true`** stands beside `limit` in `spend_limit_reached`, on a route that named `spend-keys-exhausted/v1`, when
  each usable key was refused by its own limit. If the request could use only one key, that one refusal is complete. The `limit` is the first
  key's.
- [pinned] **For a media job that hasn't started — group `media_other_key`** (added in 0.10.30, needs `select_media`). The media provider asks the
  budget owner itself and files the card ("No card" of `budget/v1`), so the search is its own; the router only names the next key. After a `refuse` by the
  key's own limit it sends `route.account_for` with a new `admission_id`, the same decision and engine, and `other_key` as above, with these differences:
  - Only the module that got the admission named in `other_key.admission_id` may ask, and only before it reports `admission_started` for it and before it sends
    anything to the engine's provider. Later the refusal is `invalid_request {field: "other_key.admission_id"}`: a job that has begun never changes its key.
    The named admission must still be held: one that was released or has lapsed is refused in the same way.
  - A repeated `admission_id` comes first, as above: the router answers it from the recorded grant or refusal before it looks at the named admission again.
  - `limited_keys` are the keys whose own limit refused this very job.
  - The router asks no budget owner, and no hold comes with the grant. It grants the next usable key of the same provider and engine that isn't on the list, in its
    usual order. If there is none, it answers `no_other_key`, with `keys_exhausted: true` exactly when every key that the job could use is on the list.
  - The media provider releases the admission that it doesn't use (`route.account_release`). On `pending` and `ask` the card stands, and it asks for no other key.
  - The grant has a pin of its own, with its generation and lease times, from the start. Renewing it (§9.1) prolongs it and keeps it provisional; the affinity of the
    conversation moves only with `admission_started`, and only if the active pin is still the one of the grant's time, renewed or not. Otherwise the newer pin stays, and
    the job goes on with its key all the same.
  - As in §9.1, a renewal has a fresh `admission_id` only for its own repeats. `admission_started`, `run_finished`, `route.account_release` and the next `other_key` go
    on naming the grant's original admission.
  - Releasing the new admission before its start, or losing it, ends only its own reservation.
  - The group stands alone: a router with `media_other_key` and without `account_for_other_key` reads the member for media decisions, and refuses it for a run by name.
    A media provider that meets a router without the group keeps its first key, and the refusal of that key stands.

### 9.1.6 The first step's price — group `account_first_step`

Added in 0.10.40. Until then a router didn't know how big a run's first request is. It asked the budget owner with a tiny guess, and the runner asked again for the same
step with the real price. At a limit that asks the person, one message got two cards, and near a limit the placement reserved far too little for a long chat. With this group
**the router's question is the question for the first step**, and nobody asks twice.

- [pinned] **The runner sends**, with `mode: "admit"` and only to a router that declares the group:
  - `request_input_tokens` (1 or more): the tokens of the run's first model request, all of it: system text, tools, history and the new message, cached parts
    included. It is an estimate. In a chat that has an answer already, the best one is what the provider measured for the last request, plus that answer and the new message.
  - `expected_cache_read_tokens` (optional, needs `request_input_tokens` and is at most that): how many of them the runner expects the provider to read from its cache. Left out
    when the runner doesn't know it, or when the cache may have expired. Zero says that it expects none.
  - `run_id` (optional, needs `request_input_tokens`): the runner's own id of this run, exactly the one that it names to the budget owner on every step ("An approval for a run" in
    `budget/v1`, with the same bounds). The runner sends it only if it names its run on every step and the id is final by now: the same after a restart in between and after a card that stayed open for
    hours. With it an approval at the placement can cover the run. The router never makes one up, also not from `admission_id`.

  A value outside these rules is `invalid_request`, naming the member. A router without the group refuses each by name. `other_key` and the three members exclude each other,
  because there the runner extends the new hold by the step itself (§9.1.5): `invalid_request {field: "request_input_tokens"}`.
- [pinned] The members are part of what makes a repeated `admission_id` the same question. The runner stores them with the question and repeats them as they were, also when
  it could estimate better by then.
- [pinned] Beside `request_input_tokens` the router doesn't read `initial_input_bytes`. The size is an estimate, so by itself it never refuses a request and never leaves
  a sign-in out. A sign-in that a provider has refused for a request of this size stays out as before (`request_too_large`).
- [pinned] **The router's price** for a placement without `est_covers: "run"` is the whole first step on the sign-in it asks about: the input that isn't expected from the cache at the input
  rate, the rest at the rate for cache reads (without such a rate at the input rate), and an expected output. Where the price depends on the length of the prompt, the whole `request_input_tokens` decide the rate band for all three. The expected output is what this model usually writes in a step on this computer; if nothing is known, the
  smaller of the model's own maximum and a fixed reserve of the router. It is asked without `max_cost_nanos`. In a search among keys (§9.1.5) each question has its own key's price.
- [pinned] With `run_id` the router passes the run on in its question, as `run: {runner, run_id}`: `runner` is the module that sent the request, as the service attests it. It does so only while the owner
  lists `budget-run-approval-placement/v1` and never beside `est_covers: "run"`, whose hold makes room for the later steps by itself; otherwise it leaves the member out. Every question of a search among keys names the run, too, so that they differ only in key, price and `card`.
- [pinned] **The answer:** `budget_hold.first_step_nanos` is the amount that the router asked the owner about. It stands exactly when the request had `request_input_tokens`, the owner
  answered with a hold, and the question was asked with `strict_placement: true` and for the first step alone: not with `est_covers: "run"`, and not when the input or the output rate wasn't known. A repeat gives the same number again.
- [pinned] The router asks a `request_input_tokens` placement with `strict_placement: true` when the owner lists `budget-strict-placement/v1` and the route names `account-final-on-resume/v1`. Without the
  member an owner answers a second question with the hold it gave for the first, whatever this one names. After a restart the hold could then be smaller than the number, and the runner would leave out a check that it needs.
- [pinned] **A runner that gets `first_step_nanos` doesn't ask the owner about the run's first step.** The hold covers it, also when the runner's own estimate is somewhat higher: the number is
  an estimate and not a ceiling, and the real usage is counted afterwards. That holds for the step and for its repeats after a failed attempt on the same sign-in, also after a restart. It asks in two cases:
  - The first request goes to another sign-in, model or service tier than the granted one: as for any other step, with the whole price. The hold's amount counts for the old sign-in.
  - Its input is more than twice `request_input_tokens`, for example because messages were added meanwhile: only for the part of its price above `first_step_nanos`. The hold already
    reserves that number, and an extension comes on top. With the whole price the step would count twice until its bill comes.
  From the second step on nothing changes.
- [pinned] Without the member the runner asks about its first step as before. So older routers and runners work together as they did, with two questions at worst.

### 9.2 `route.account_observe`

What a runner saw on an account, so the provider's headroom stays current.
`observe::AccountObserveRequest`, validated by
`observe::parse_account_observe_request`:

- [pinned] `event_id` (required, non-empty): the idempotency key, per
  calling principal (per runner without `observe_backoff`). A runner uses a
  stable id for each event, such as a position in its own log.
- [pinned] `kind` (required): an open set, `admission_started`,
  `run_finished`, `attempt`, `scoped_not_found`, `account_limit_exhausted`.
  An unknown kind is kept as advisory.
- [pinned] Optional: `admission_id`, `run_id`, `served_account_id`,
  `credential_id`, `view_digest`, `observed_at_ms` (the original
  observation time, never a forwarding time), `upstream_origin`,
  `limit_window`, `resets_at_ms`, `resets_at_source`.
- [pinned] For `account_limit_exhausted`, `limit_window` can name a quota
  window (for example, `five_hour` or `seven_day`) or `credit`, an
  account-level spending or credit wall (§9.3). For `credit`,
  `resets_at_ms`, `resets_at_source` and
  retry hints (such as Retry-After) remain optional; quota-window reset
  evidence rules are unchanged. Observation readers must accept `credit`
  before runners send it (readers first); it is not a continuation window.
- [pinned] `upstream_origin` (`observe::UpstreamOrigin`) is a closed set
  naming where the observation's headers came from. The router uses it for
  one decision: whether a header reading counts as evidence that the account
  is exhausted.

  | Value | Meaning | Evidence |
  |---|---|---|
  | `upstream` | The provider's own response headers, as the runner received them, whatever the transport. Send it when the runner can't say more. | yes |
  | `direct` | The provider's response, received straight from its HTTP API. | yes |
  | `http_relay_upstream` | The provider's response, passed through unchanged by an HTTP relay or proxy in front of the provider. | yes |
  | `ws_response_start` | The headers on a WebSocket stream's response-start frame. | yes |
  | `optimistic_wrapper` | Headers a relay or wrapper made up itself, such as a placeholder sent before the real response. | never |

  For a genuine origin, a utilization reading of 1.0 or more can confirm the
  window is exhausted. Without `upstream_origin`, header readings are
  recorded but can't confirm anything. The value names a kind of source,
  never a URL or host.
- [pinned] `resets_at_source` (`observe::ResetsAtSource`) is a closed set
  naming where `resets_at_ms` came from.

  | Value | Meaning | Router use |
  |---|---|---|
  | `header` | The provider stated the window's reset time in a response header. | The reset that ends the block. |
  | `body` | The provider stated an absolute reset time in a refusal body. | The reset that ends the block, like `header`. |
  | `retry_after` | Worked out from a relative delay, such as a Retry-After value or a body's seconds-until-reset. | Only a hint for when to try again. It never starts a short hold or ends a block. |

  Without a source, the router reads `resets_at_ms` like `retry_after`.
- [pinned] Both sets are closed: a value the set doesn't name is
  `invalid_request` naming `upstream_origin` or `resets_at_source`, so a
  runner learns at once. A runner building the request with this crate's
  types can't send one. Adding a value needs a describe group, because a
  router that doesn't know it refuses it.
- [pinned] `pool` (optional): the quota pool the observation is about (§2):
  for a reading, the pool its headers describe; for
  `account_limit_exhausted`, the pool that ran out.
- [pinned] `headers`: the upstream provider's rate-limit headers, names
  lowercased, values raw, unknown names included. Absent means none were
  received. A name that is not lowercase is
  `invalid_request {field: "headers"}`.
- [pinned] In `headers` and `limit_window`, a disabled usage window is left
  out of a reading, never sent with a stale fraction.
- [pinned] For LLM runs, `attempt`, `account_limit_exhausted`,
  `transient_backoff` and `run_finished` bind to the run's original
  `admission_id` even after the lease lapses. Keep sending these observations
  under the original id after a renewal, not under the renewal's id.
- [pinned] For an LLM run, `run_finished` under the original admission frees its
  concurrency slot. Without that finish, a started run counts until 30 minutes
  after its last observation. Observations bound to the original admission
  keep the run live without renewal. Finishing only the renewal id leaves the
  original run counted until that idle release. The conversation's account
  affinity pin lasts for 7 days after the last accepted admission, independent
  of the lease or the run's finish.
- [pinned] The answer (`observe::AccountObserveAnswer`) is
  `{observation: {id, duplicate, bound, effects}}`. `bound` says whether
  the observation matched an admission; `effects` lists, in the provider's
  own words, the changes it applied: an account it stopped allocating for
  now, or a change to an account's remaining headroom.
- [pinned] The same `event_id` from the same calling principal again applies
  nothing and answers the first observation's `id` with `duplicate: true` and
  empty `effects`.
- [pinned] Refusals: `invalid_request {field}`, `account_not_authorized`,
  `account_selection_unavailable`. The last one is transient: the router can't
  answer yet whether this caller may report, for example because it hasn't
  read the module list since its start, or because its store can't be read. It
  never answers `account_not_authorized` for such a cause. The caller keeps
  the report and sends it again with the same `event_id`; a lost
  `run_finished` leaves the run counted as running.

- [pinned] `observe_backoff` adds `kind: "transient_backoff"` and optional
  `decision_id`, `retry_at_ms` (Unix ms), and `provider_code` (1–128 characters,
  verbatim). `retry_at_ms` is required for `transient_backoff`, allowed for
  `account_limit_exhausted`, and refused for every other kind, including
  `credential_refused`, by that field.
  `observe::parse_account_observe_request_serving(params, capabilities)`
  refuses each new member by name without the group, keeps the new kind as
  advisory `ObserveKind::Other`, and applies no retry rule. The legacy parser
  supplies no groups. A 0.6.0 parser ignores unknown observe members instead;
  callers send none of these members or the new kind to either non-declaring
  router.
- [pinned] `transient_backoff` fences the admission's account when an
  `admission_id` is sent, otherwise `served_account_id`. With neither, refuse
  `invalid_request {field: "admission_id"}`. New admissions on that account
  stop for every runner until `retry_at_ms`. Past times are recorded with no
  fence; times over 24 hours out are capped at 24 hours (`RESET_FENCE_CAP_MS`).
  Backoff does not finish the run or clear its account affinity pin.
- [pinned] `observe_credential_refused` adds `kind: "credential_refused"`, with
  the same meaning as report `refusal_class: credential_refused` (§8). It names
  `credential_id`, or else the admission's credential through `admission_id`;
  with neither, refuse `invalid_request {field: "admission_id"}`.
  `provider_code` is allowed verbatim; `retry_at_ms` is refused by that field.
  The serving parser keeps the kind as advisory `ObserveKind::Other` without
  the group and applies nothing; the legacy parser supplies no groups.
  It blocks that credential for every runner until an operator clears it or
  a router-chosen, bounded re-probe horizon passes. The router documents the
  horizon; the next selection after it may try the credential again. A later
  `credential_refused` for the same credential extends the block and never
  shortens it. A refusal such as an exhausted prepaid balance or a revoked
  key does not clear by waiting, so it is never treated as a resettable
  limit. A subscription's spending or credit wall, which renews on the same
  credential, uses `account_limit_exhausted` with `limit_window: "credit"`
  instead (§9.3).
- [pinned] `observe_model_retired` adds `kind: "model_retired"`: the provider
  said explicitly that the model a run attempted is retired. It adds the
  members `provider` and `model` (required for this kind: the attempted
  target in this contract's route spelling, after the runner's own provider
  mapping, never an alias or the provider's own model name), `status`
  (optional, the HTTP status, 100 to 599) and `replacement` (optional, a model
  id in the same spelling). `admission_id` and `provider_code` are required
  for this kind; each missing one is `invalid_request` naming it.
  `retry_at_ms` is refused by that field. There is no member for the
  provider's message text: it can quote a user's input, so it never leaves
  the runner.
- [pinned] A runner sends `model_retired` only from the provider's structured
  error that names retirement (a code or type, sent as `provider_code`), or
  from a fixed retirement message under one structured type and status,
  matched as §9.3's credential rule allows (the whole message, an exact
  string or a fixed template, never a substring). Never on a bare 404 or 410,
  an unknown-model error, or a region, plan or entitlement refusal.
  `provider` and `model` name the target the failing attempt actually used:
  when the runner fell back to another model inside the admission, it names
  the fallback, never the decision's first choice. When no admission it holds
  matches that exact target, it sends nothing. It sends `replacement` only
  when the same strict match names a successor that is a valid model id.
  Each observation has its own `event_id`, distinct from the attempt's own
  `attempt` observation.
- [pinned] The serving parser keeps `model_retired` as advisory
  `ObserveKind::Other` without the group and refuses `provider`, `model`,
  `status` and `replacement` by name; the legacy parser supplies no groups.
  Callers send the kind and its members only to a declaring router.
- [pinned] A bound `model_retired` whose `provider` and `model` equal the
  admission's route blocks that route for every account and runner. The
  block is stored and survives a restart. A select pinned to that route
  refuses `pin_unavailable` with reason `deprecated_upstream` (§5.3), and an
  unpinned select never places the route. With `select_panel`, the panel
  candidate cause is `deprecated_upstream` (§11.1), the same as for the model
  store's deprecated status. The block ends when the model store marks the
  route deprecated or absent (the store then excludes it on its own), or
  when an operator clears it. Another report for a blocked route changes
  nothing. `replacement` is diagnostic only and never changes routing. An
  unbound observation, or one whose `provider` and `model` don't match the
  admission's route, applies nothing, answers empty `effects`, and the
  router logs it. The router shows each block in its diagnostics with the
  route, the observation time, `provider_code`, `status` and `replacement`,
  so the model store's owner can mark the row.
- [pinned] `account_observe_success` adds optional
  `attempt_outcome: {status}` to `kind: "attempt"`, reusing §16.6's status
  vocabulary. A router holding an account or credential behind a block lets
  one test request through (every fifteen minutes for quota without a fresh
  reading, and at most once an hour for other blocks), and that test needs a
  way to report success when its run carries no select decision.
  This version admits only `served` and `served_empty`; the other known
  statuses (`quota`, `throttled`, `credential`, `unavailable`, `rejected`) are
  `invalid_request {field: "attempt_outcome.status"}`, because failures already
  have their own observe kinds. An unknown status decodes and counts nothing,
  as in §16.6. `retry_after_ms` is refused as `invalid_request
  {field: "attempt_outcome.retry_after_ms"}`. On any kind other than `attempt`,
  `attempt_outcome` is `invalid_request {field: "attempt_outcome"}`.
  With the member, `admission_id`, `served_account_id` and `credential_id`
  are required; each missing companion is `invalid_request` naming that field.
- [pinned] A served outcome bound to an admission ends only the block that
  admission was retesting. A quota block belongs to that account and quota pool
  and is shared by every credential on the account, with one retest slot. A
  credential-scoped block (credit, refused credential or backoff) belongs only
  to that account and credential. A served outcome never ends a block recorded
  after the admission started, another credential's credential-scoped block on
  the same account, or any block on another account. An unbound observation
  (`bound: false`) changes nothing. The existing duplicate `event_id` rule
  applies: no effect on replay. `effects` names the block ended, in the
  provider's own words, like other observe effects. Served outcomes on
  unblocked accounts are observational only.
- [pinned] Readers first: `parse_account_observe_request_serving(params,
  capabilities)` refuses `attempt_outcome` by name without
  `account_observe_success`. The legacy parser supplies no groups; a 0.6.0
  parser ignores unknown observe members instead. Callers send the member
  only to routers advertising the group, never to either non-declaring router.
- [pinned] On a declaring router, resolve `ObserveArm` from trusted state and
  call `observe::check_observe_authorization(arm, request)`:
  - `Runner`: the caller holds the admission or is otherwise authorized by
    §9's runner rule. All kinds are allowed. `decision_id` is informative and
    never refused: it may belong to another consumer or be an `account_continue`
    offer the admission never carried. Authorization follows the admission,
    not decision ownership, so the runner can still send `run_finished`.
  - `DecisionOwner {decision_id: D, admission_id, carried}`: the caller owns
    a select or panel decision D. Only the kinds that block allocation
    (`account_limit_exhausted`,
    `transient_backoff`, `credential_refused`) are allowed, only naming D and
    that admission, and only if the admission's `account_for` carried D. A
    decision owner cannot finish the run or reshape a runner's pin, and
    cannot send `model_retired`, which only the runner holding the attempt
    can see.
  - `Other`: neither arm, including foreign or non-select decisions from a
    non-runner; refused.
  Every authorization refusal is `account_not_authorized`, never
  `unknown_decision`. Non-declaring routers retain runner-only authorization.
  The key is the calling principal and `event_id`, never the role. So a
  runner and a decision owner that are different principals don't collide
  on the same `event_id`, but one principal acting in both roles must use a
  different `event_id` for each observation, or the second is a duplicate.

### 9.2.1 `route.account_release` — group `account_release`

A run that was refused or paused before it started, and is then cancelled,
leaves things behind at the router: a spending card that asks about nothing, a
place under a concurrency cap, a budget hold. This operation takes them back
(added in 0.10.12).

- [pinned] The request is `{admission_id}`, from the runner whose
  `route.account_for` carried this id. It means: the run behind this question
  ends without having started. Unknown members are refused as
  `invalid_request {field}`; the caller rule is §9's.
- [pinned] The router withdraws the spending cards that the question filed,
  frees the place of an admission that never started, and gives its hold back.
  It never touches an admission that has started: the end of that run stays
  `run_finished` (§9.2).
- [pinned] The answer is `{release: {admission_id, state, released, lease_ended}}`.
  `state` is the admission's state as the router knew it, or `null` when no
  admission exists, which is the usual case after `spend_limit_reached` with a
  card. `released` says whether anything was withdrawn, freed or given back, and
  `lease_ended` whether an unstarted admission's lease ended by this call. An
  unknown id is no error, and asking twice changes nothing.
- [pinned] A release clears up. It never makes the id free for another question: a yes to a
  card can arrive before the withdrawal does, and a repeated release would take back what
  belongs to the new question. A runner whose question has changed asks with a new
  `admission_id` (runner contract §9.35).
- [pinned] A runner sends it once its `route.account_for` is answered or given
  up. A release that arrives before the question finds nothing and doesn't stop
  a question that arrives after it, so a runner that gave up on an answer sends
  the release again after its own time limit for that question.
- [pinned] "Before" and "after" mean the order in which the requests reached the
  router, not the order in which it works them off. A question that arrived first
  is answered first, also when it still waits in a queue, on another channel of
  the same runner. The release waits for it and then takes back what it left.
- [pinned] Runners send it only to a router that declares `account_release` in
  `role.describe.capabilities`. Without it, a card ends by its own time and an
  admission by `admission_valid_until_ms`.

### 9.3 Pooled API keys and runner-owned account routing

- [pinned] Pooled API keys need no second lease mechanism. The select answer's
  `runner.auth` (`select::RunnerAuth`) carries pool and credential hints, never
  an account lease pin. The runner uses the existing operations to admit and
  finish its own runs and, optionally, renew the shared pin's lease:

  | Account action | Routing request |
  |---|---|
  | acquire | `route.account_for`, `mode: "admit"`, with `pool` |
  | renew (optional) | `route.account_for`, `mode: "renew"`, with `expected_pin` |
  | finish | `route.account_observe`, `kind: "run_finished"` |
  | block (stop allocating an account or credential) | `route.account_observe`, `account_limit_exhausted` or, with their groups, `transient_backoff` or `credential_refused` |
  | block a retired model (every account) | `route.account_observe`, `model_retired`, with its group |

- [pinned] `account_limit_exhausted` with `limit_window: "credit"` reports
  a subscription account's spending or credit wall with no known reset. It
  clears when credits renew or the user tops up, using the same valid
  credential. An exhausted prepaid API-key balance is not this; it stays
  `credential_refused`. Routing treats it as a non-quota account fence for at most one hour, then
  allows one probe. A quota reading never lifts this fence: a credit wall
  can coexist with an unused quota window. It is never a credential refusal,
  since the credential remains valid. Readers must accept `credit` before
  runners send it (readers first).
- [pinned] A runner declaring `routed_accounts` in its runner-role describe
  lists the sign-in methods whose account admissions it manages itself. Entries
  use §1.2's `auth_method` spelling and token grammar. The list is non-empty,
  unique, and at most 64 entries (`check_routed_accounts` in the runner
  contract). Any listed method requires `follows_account_choice: true` in the
  routing runner declaration. That flag without the group keeps its 0.6.0
  meaning.
- [pinned] A runner declaring `routed_accounts` that learns the provider refused
  the admitted credential for any use sends `credential_refused`, naming the
  admission, before sending `run_finished`. It sends it only to a
  router declaring `observe_credential_refused`, and only from the provider's
  structured error (a code or type), never inferred from message text, which
  can quote a user. When a provider signals the case only by a fixed message
  under one structured type, the runner may match that message, provided the
  match is checked only under that type (and HTTP status), covers the whole
  message as an exact string or a fixed template whose variable parts are
  provider-generated values (a reset time, a key prefix) parsed strictly, and
  never searches for a substring or keyword. A message that does not match
  exactly yields no blocking observation. Limits that reset stay
  `account_limit_exhausted` or `transient_backoff`. For an API key, an authentication refusal that
  persists after the runner's own retry (the key is invalid or revoked)
  counts as refused for any use. For a sign-in method such as OAuth, the same
  refusal means the sign-in must be renewed: the runner pauses for sign-in and
  does not send `credential_refused`. Under `account_continue_signed_out`,
  the runner may instead move the paused run via §9.1.1's continuation
  exchange, only on that section's definite sign-in signals.
- [pinned] Blocking outcomes are reported by the party holding the admission.
  A runner that holds an admission (through `routed_accounts`, or by calling
  `route.account_for` itself) sends `transient_backoff` and
  `account_limit_exhausted` for it, and `credential_refused` as above. When the
  provider's structured error gives no retry time, `retry_at_ms` for
  `transient_backoff` is the final attempt's receipt time plus 5,000 ms. The
  runner contract's `admission_reports` describe group (llm-runner 0.8.28)
  tells a session owner which runners do this. For their runs the session
  owner sends no observation of the runner's outcome and keeps no local account
  block of its own; the `DecisionOwner` arm (§9.2) remains for what only the
  decision owner observes.
- [pinned] For listed methods the runner forwards the select pool and
  credential hint as §5.2 specifies, loads the public-id credential answered by
  `account_for`, and sends with it. For unlisted methods, or without the group,
  the caller keeps naming the account as the runner accepts it today and §5.2's
  original key-pool requirement applies. No credential secret travels here.

## 10. Refusal codes

| Code | Answered by | Detail | Timed |
|---|---|---|---|
| `invalid_request` | every op except `role.describe` | `{field}` | no |
| `invalid_requirements` | `route.select` (§5.1), `route.select_panel` (§11.1), `route.select_engine` (§13) | `{field}` | no |
| `unknown_consumer` | `route.select`, `route.select_panel`, `route.select_engine` | `{consumer}` | no |
| `consumer_not_owned` | `route.select`, `route.select_panel` (§1.1), `route.select_engine` | `{consumer}` | no (terminal) |
| `pin_unavailable` | `route.select` (§5.3) | `{pin, reason, reset_at_ms?}` | when `reset_at_ms` is present; quota rechecks follow §5.3 |
| `no_route` | `route.select` (§5.3), `route.account_for` (capacity, §5.3.1) | `{reason, reset_at_ms?, waiting_for?}` | when `reset_at_ms` is present; required for `concurrency_full`; quota rechecks follow §5.3 |
| `no_engine` | `route.select_engine` (§13) | `{filter}` | no |
| `engine_not_declared_by_caller` | `route.engine_report`, `route.engine_eval` | `{}` | no |
| `unknown_decision` | `route.report` (§6), `route.account_for` (§9.1), panel replacement (§11.1), `route.budget_quote`, `route.explain` (§11) | `{}` | no |
| `report_conflict` | `route.report` (§8) | `{}` | no |
| `account_not_authorized` | `route.account_for`, `route.account_observe`, `route.account_release` (§9) | `{}` | no |
| `auth_required` | `route.account_for` (§9.1) | `{}`; `{cause: "login_condition", reasons, credential_ids}` when a condition of the login itself stands in the way; `{cause: "keys_withheld", categories}` (added in 0.10.12) when the vault doesn't let routing list a group of keys that the work could use (§11.5) | no |
| `account_hold` | `route.account_for` (§9.1) | `{until_ms, reason?}`; fork parent unavailable: `reason: "fork_parent_account_unavailable"` | yes, by `until_ms` |
| `account_quota_unknown` | `route.account_for` (§9.1) | `{}` | no |
| `account_pool_exhausted` | `route.account_for` (§9.1) | `{reset_at_ms?, retry_after_s?}`; the time comes first when both are there | when `reset_at_ms` is present; quota rechecks follow §5.3 |
| `account_pool_reserve_limited` | `route.account_for` (§9.1) | `{reset_at_ms?, retry_after_s?}`: hints when to ask again, not when the reserve is free; the time comes first when both are there | no |
| `account_selection_disabled` | `route.account_for` (§9.1) | `{}` | no (module-wide; use your own credential) |
| `account_selection_unavailable` | `route.account_for` (§9.1), `route.account_observe` (§9.2) | `{retry_after_s?}`: seconds, only a hint | no (transient) |
| `account_unservable` | `route.account_for` (§9.1, including continuation) | `{reason, offered_credential_ids?, eligible_credential_ids?, offered_credential_count?, eligible_credential_count?}` | no (permanent; no sign-in pause) |
| `no_other_key` | `route.account_for` with `other_key` (§9.1.5) | `{keys_exhausted?: true}` | no (transient) |
| `admission_conflict` | `route.account_for` (§9.1) | `{}` | no |
| `pin_generation_conflict` | `route.account_for` (§9.1) | `{}` | no |
| `catalog_withdrawn` | every op that chooses a model, an engine or an account, lists choices, or quotes a price | `{state: "withdrawn"}` | no (transient) |
| `routing_not_ready` | the same ops | `{reason?, retry_after_ms?}` (added in 0.10.21); the time is only a hint | no (transient) |
| `routing_unavailable` | a consumer, for its own work (§1) | `{}` | no |
| `routing_ambiguous` | a consumer, for its own work (§1) | `{modules}` | no |

- [pinned] `catalog_withdrawn` means the model list routing works from is no
  longer trusted. Routing then chooses nothing, places no admission and no
  spending hold, and names no time. Reports, observations, renewals and
  releases of what was already admitted are answered as always, so finished
  work is still settled. A runner passes it on as its own `catalog_withdrawn`
  (runner contract §14.8) and never retries by itself; any other consumer asks
  again on its own backoff.
- [pinned] `routing_not_ready` means routing can't answer yet but expects to
  shortly, for example while it starts, or when the list is trusted again and
  routing hasn't read it yet. It is never an answer about models, accounts or
  prices. A caller asks again after a few seconds, or after `retry_after_ms`
  when the detail names it. `detail.reason` is an open set and says what routing waits for:
  `project_settings` (§5.6); without it, routing itself is starting. A computer whose first
  trusted list hasn't arrived answers this code, never `catalog_withdrawn`.
- [pinned] `account_unservable` means retrying the request cannot fix its
  cause. `detail.reason` is an open set: `candidates_disjoint` (well-formed
  runner candidates do not intersect the credentials eligible for the
  requested provider), `bound_tier_unavailable` (the decision's bound service
  tier is unavailable on every eligible account, with no known hold time),
  `requested_tier_unavailable` (no candidate supports an unbound exact-level
  request, as specified in §5.5),
  `stored_state_invalid` (stored tier state cannot be read),
  `allocator_invariant` (an internal allocator invariant failed),
  `spending_placement_changed` (the budget owner answered `placement_mismatch`: the
  spending check made earlier under this admission was for another sign-in or cost;
  see the budget contract's "Strict placement"),
  `none_without_extra_cost` (no covered account can serve the restricted admission, §5.7), and
  `no_eligible_account` (the legacy no-eligible-account condition). Unknown
  reasons mean plain unservable. The code is always permanent and untimed,
  never a sign-in pause. `account_selection_unavailable` is only for temporary
  conditions that a later retry can fix.
- [pinned] After `spending_placement_changed` neither routing nor the runner gives
  the earlier hold back or withdraws its card: they may be in use. The runner sends
  nothing, also not with an account that it kept from before a pause, and asks no second
  time by itself. A new request, started by the person or the caller, is checked afresh.
  Routing asks for the strict placement, and so can answer this reason, only on a route whose
  `consumer_capabilities` name `account-final-on-resume/v1` (runner contract §12.1). On any
  other route it places holds as before, and where that isn't safe it answers a wait.
- [pinned] For `candidates_disjoint`, both `offered_credential_ids` and
  `eligible_credential_ids` and their unsigned integer totals
  `offered_credential_count` and `eligible_credential_count` are required.
  Each list contains credential ids only, never credentials or secrets, and
  at most 64 entries. To construct this detail, sort each full list in
  ascending string order, keep its first 64 ids, and record its full length
  in the corresponding count. The decoder rejects a list longer than 64 or
  a count smaller than its list's length. Malformed detail does not change
  refusal handling: treat it as plain `account_unservable` without diagnostic
  lists. Other reasons need no lists or counts.
- [pinned] Routers may emit `account_unservable` immediately, with no new
  capability: readers already treat unknown untimed codes as terminal.
- [pinned] `refusals::retry_class(code, detail)` classifies an answered
  refusal as `RetryAt(t)` exactly when `Refusal::wait_until_ms` returns
  `Some(t)`: every timed row in the table above retries at the time it names,
  an absolute Unix timestamp in milliseconds. A missing or malformed
  timestamp is untimed and permanent. `account_selection_unavailable`,
  `catalog_withdrawn` and `routing_not_ready` are `Transient`; every other
  untimed refusal, unknown codes included, is `Permanent`. Both helpers use the same timed-code logic.
- [pinned] `Refusal::wait_until_ms` reads the time a timed refusal names,
  and `None` for every other refusal, an unknown code included.
- [pinned] `test-vectors/routing-v1/refusals.json` holds one body for every
  code in this table.
- [pinned] `select_engine.no_engine_code`: `no_engine` has the §10 row above
  and a body in `test-vectors/routing-v1/refusals.json`; it is never timed.

## 11. Optional selection and inspection operations

- [pinned] Each operation below requires its own §4 group. New wire records
  are non-exhaustive with constructors; open sets keep unknown strings.
- [pinned] `route.budget_quote` and `route.explain` accept only decision ids
  minted by `route.select` or `route.select_panel`, replacement seats included.
  An `account_for` allocation's own `reason.decision_id` without a caller
  decision, and an `account_continue` offer's `decision_id` even after switching,
  are `unknown_decision`. This changes no id accepted by a 0.6.0 operation.
- [pinned] Ownership follows §6's selecting `(principal, consumer)`. Unknown,
  foreign and past-retention decisions are answered alike as `unknown_decision`.
  Retention is independent of `expires_at_ms`: expired but retained decisions
  can still be explained, quoted, and replaced through their panel. Displaced
  seat decisions are retained like any other decision.

### 11.1 `route.select_panel` — group `select_panel`

New-panel params (`panel::SelectPanelRequest`):

| Member | Meaning |
|---|---|
| `class` | Required open string naming the kind of review, mapped to router policy. Named values: `audit`, `design_review`, `evaluate`, `diagnose`, `explain`, `spec`, `lab`; they fix the spelling, and each router's own policy says what a class selects. `role.describe` doesn't list the classes a router serves: one it has no policy for is `invalid_request {field: "class"}`. |
| `consumer`, `runners?`, `available_routes?`, `exclude?`, `harness?`, `service_tier?`, `correlation_id?`, `task_ref?`, `settings?`, `cost?` | As on select, under the same groups, applying to every seat. |
| `requirements?` | `PanelRequirements {context_window?, modalities?, harness_capabilities?}`: each seat has a known window at least the floor, accepts every modality, and uses a runner/harness pair meeting the capability union in §5.1. No `iq`; class policy owns quality. The capability member requires `select_harness_capabilities`; an unknown name is `invalid_requirements {field: "requirements.harness_capabilities"}`. |
| `temperatures?` | At most 8 finite numbers in `0..=2`, indexed by slot; otherwise `invalid_request {field: "temperatures"}`. |
| `package_tokens?` | Unsigned evidence-package size; every seated route's package ceiling (§11.2) must cover it. Absent means unconstrained. |
| `seed?` | String of at most 256 bytes. Random draws depend only on seed and candidates, so identical seed and candidates give the same panel. |
| `estimate?` | Boolean under `select_panel_estimate` (§11.1.1); true sizes the panel without creating decisions or reservations. False, null or omission selects normally. |

- [pinned] Other members, including select's `pin`, `pin_slot`, `prefer`,
  `prefer_prompt_cache` and `affinity`, are `invalid_request {field}` naming
  them. Unknown requirements, including `iq`, are `invalid_request
  {field: "requirements.<member>"}`. A non-unsigned window or undefined
  modality is `invalid_requirements {field}` naming it, as on select.
- [pinned] Router policy owns size (1–8), ranking, extra draws and quality
  floor. Never seat the same `provider/model` twice, nor two models of one
  family; models without a known family count as one family.

Ordinary answer (`SelectPanelAnswer`, without `estimate: true`):

| Member | Meaning |
|---|---|
| `panel_id` | Router-minted id used for replacement; only the panel's caller may replace. |
| `policy` | `{size, top, extra}`, size in 1–8, `top + extra = size`; policy counts, not seated counts. Slots below `top` have phase `top`, others phase `extra`. Optional `ranking`, `extra_ranking`, `floor`, `seed` are arbitrary informative JSON, never parsed for decisions. |
| `seats` | `[{slot, phase, answer, family?, temperature?}]`, ascending distinct slots below size, gaps allowed. `phase` is open (`top`, `extra`). `answer` is a full `SelectAnswer` with its own decision and report. Temperature equals `temperatures[slot]`, absent beyond that list. |
| `cost?` | Echoes `"nothing_extra"` when requested, even with zero seats; each seat answer echoes it too (§5.7). |
| `shortfall?` | `{code, detail?}`, present exactly when fewer than size seats were seated, including zero seats (an answer, not a refusal). Open code: `package_unmeetable`, `floor_unmeetable`, `diversity_unmeetable`, otherwise `size_reduced`. |

- [pinned] Shortfall `detail` remains arbitrary JSON on the wire and
  `Option<serde_json::Value>` in Rust for compatibility. The typed evidence
  shape is `PanelShortfallDetail {message, package_tokens?, causes}`: `message`
  is prose, `package_tokens` is an unsigned request package size (absent or null
  when unconstrained), and `causes` is an array of `PanelRejectedCandidate
  {model, reason, detail?, reset_at_ms?}`. `model` names a route or model pin;
  `reason` is an open string, not a decision discriminator. `reset_at_ms` is an
  optional unsigned Unix timestamp in milliseconds for quota/backoff causes.
  Readers ignore unknown fields in all typed evidence records.
- [pinned] Known candidate reasons emitted today are `package_too_large`,
  `package_exceeds_ceiling`, `excluded` (caller exclusion),
  `excluded_by_operator`, `unscored_awaiting_placement`, `unavailable`,
  `quota_exhausted`, `backoff_active`, `capability`, `below_iq_floor`,
  `missing_fact`, `family_unlabeled`, `family_duplicate`, and
  `deprecated_upstream`. `below_iq_floor` means the route's quality grade is
  under the router policy's quality floor for the seat (see the policy rule
  above). `family_duplicate` also covers a family held by a standing seat, and
  sibling collapse: two routes serving the same canonical model (one model
  offered by several providers or accounts) count once, and the others are
  rejected with this reason. `capability` covers context
  window or modality requirements; `unavailable` also covers routes absent from
  `available_routes` or unserved by the requested runners. Availability and
  final admission retain the exact refusal code as the reason, including
  `accounts_blocked`, `account_hold`, `auth_required`, or any other route
  refusal code, and retain its diagnostic payload; they must not be relabeled
  as diversity failures. Shortfall codes
  summarize the panel; they are not a closed vocabulary for candidate reasons.
- [pinned] Candidate `detail` remains arbitrary JSON: older package causes use
  prose strings, typed package causes use `PanelPackageFit`, and final admission
  may carry a full refusal object `{code, message, detail}`. `PanelPackageFit`
  has unsigned `package_tokens`, `budget_tokens`, `context_window`,
  `output_reserve_tokens`, `prompt_reserve_tokens`, boolean
  `context_window_known`, and nullable unsigned `catalog_max_output_tokens`.
  The window is the effective window, including the conservative 128,000-token
  default when not known. A missing or zero catalog output ceiling is unknown
  (`null`); output reserve is `min(catalog_max_output_tokens or 32,000, 64,000)`
  and prompt reserve is 16,000. The existing half-window rule is
  `budget_tokens = context_window.saturating_sub(output_reserve_tokens +
  prompt_reserve_tokens) / 2`, using integer division: the other half of the
  remaining window is reserved for panel discussion. Evidence reports the
  package calculation; it does not change seat eligibility.
- [pinned] `PanelShortfall::with_typed_detail(PanelShortfallDetail)` stores typed
  evidence in the existing JSON slot. `typed_detail()` returns
  `Option<Result<PanelShortfallDetail, serde_json::Error>>`, distinguishing
  absence from malformed or differently shaped evidence. The same pair on
  `PanelRejectedCandidate` stores/reads `PanelPackageFit`. Prose package detail
  from older providers decodes as a candidate but returns an error from the
  fit accessor; readers must treat that as no typed fit, not an invalid cause.
  All three typed records are non-exhaustive and have constructors.

Replacement params and answer:

| Body | Shape |
|---|---|
| Request (`PanelReplacementRequest`) | `{replace: {panel_id, slot}, exclude?}`, where `exclude` holds route keys as in `route.select`'s `exclude` (§5.1), read in the same way; any other member is `invalid_request {field}`. |
| Answer (`PanelReplacement`) | `{panel_id, slot, seat?, cause?, detail?}`, exactly one of seat or cause. Seat is the same shape as above with a decision id never answered by this panel. Cause is open: `no_candidate`, `package_unmeetable`. `detail` is allowed only with a cause and uses the same `PanelShortfallDetail` evidence shape; its Rust slot is `Option<serde_json::Value>`, omitted when absent. A replacement either seats a member or explains why not, never both. |

- [pinned] A replacement with a seat and non-null detail is invalid even without
  a cause. Older replies without detail decode unchanged; replacement readers
  ignore unknown fields so older readers can ignore the added detail member.
- [pinned] Unknown, foreign and past-retention panels all get `unknown_decision`.
  `replace.slot >= policy.size` is `invalid_request {field: "replace.slot"}`.
  Any lower slot may be replaced, even if never seated or last answered a cause.
- [pinned] A replacement has the slot's original phase and temperature. It
  uses a route the panel never seated before, excludes the original plus new
  exclusions, shares no family with standing seats in other slots, is available
  now, has a runner, and covers `package_tokens`. Original `runners`,
  `available_routes`, `requirements`, `harness`, `service_tier`, `settings`,
  class and package size still apply. A displaced route is never seated again.
  Keep the panel replaceable at least as long as its decisions remain explainable.
- [pinned] New-panel refusals are `invalid_request`, `invalid_requirements`,
  `unknown_consumer`, `consumer_not_owned`; replacement adds `unknown_decision`.
  Insufficient candidates produce a shortfall or cause, not `no_route`.
- [pinned] Caller helpers are not wire members:
  `SelectPanelRequest::seat_request(extra_exclude)` copies the common select
  constraints, merges exclusions, uses `Requirements::iq(0)` plus the panel
  window/modalities, and sends no pin or preference. The inert IQ is not checked
  by `select::check_answer`. `PanelState::new(request, answer)` records the
  original request, standing slots, and every seated route and decision id;
  `apply(&PanelReplacement)` installs a checked seat and extends both histories.
  A cause changes nothing. Validate before constructing or applying state.
- [pinned] `check_panel_answer(request, answer)` checks policy bounds, slot
  order/phase, temperature, unique decisions/routes/families (at most one unknown
  family), exact shortfall presence, all seat answers against `seat_request([])`,
  equal project-settings results, and package ceilings. When a window floor
  was sent, both panel helpers require non-zero seat windows at least that
  floor; modalities cannot be checked from answers.
- [pinned] `check_panel_replacement(state, replace, answer)` checks the echoed
  panel and slot, exclusive seat/cause and detail only with cause,
  phase/temperature, combined exclusions,
  no historically seated route or decision id, family diversity with other
  standing slots, and the seat answer against `seat_request(replace.exclude)`,
  window floor and package ceiling.

#### 11.1.1 Read-only sizing — group `select_panel_estimate`

- [pinned] This group requires `select_panel`. Following §16's reader-first
  rule, callers send `estimate` only to advertising routers. A non-advertising
  router refuses that member by name (`invalid_request {field: "estimate"}`),
  even for false or null. Advertising routers refuse a non-boolean non-null
  value with the same field. Omission leaves existing requests unchanged.
- [pinned] For `estimate: true`, return `panel::SelectPanelEstimate`: the same
  policy, seat selection facts, shortfall detail and per-candidate package
  limits as today's panel answer, but omit `panel_id` and every seat answer's
  `decision_id`. The router issues no decisions and reserves nothing: no
  admissions, recovery reservations or probe reservations. The estimate is
  never valid input to a decision operation, including replacement, reporting,
  account admission, budget quoting or explanation. Call ordinary selection
  when ready to run; an estimate never grants later admission.
- [pinned] Separate `PanelEstimateSeat` and `PanelEstimateSelection` types
  preserve the ordinary answer's required ids and validation. The three
  estimate records reject unknown members, including ids, rather than silently
  accepting an ordinary decision as an estimate. Seat facts retain the other
  `SelectAnswer` members; `expires_at_ms` describes snapshot freshness only.
  Evidence records continue to ignore unknown members. The distinct
  estimate answer is chosen by the request flag, not inferred from missing ids
  on a malformed ordinary answer.
- [pinned] `cost: "nothing_extra"` is echoed on the estimate and in each seat's
  selection facts when the request carries it, as for an ordinary panel answer.

### 11.2 `route.budget_quote` — group `budget_quote`

| Body | Members |
|---|---|
| Request (`BudgetQuoteRequest`) | `{decisions, prompt_tokens?}`. 1–16 distinct decisions; empty, repeated or longer lists are `invalid_request {field: "decisions"}`. Prompt tokens must be unsigned, otherwise `invalid_request {field: "prompt_tokens"}`. |
| Answer (`BudgetQuote`) | `{package: {tokens, limiting: {decision_id, route_key}, context_window, context_window_known}, seats: [{decision_id, route_key, package_tokens, output_limit?}]}`; seats in request order. |
| `output_limit` | `{status: "send", tokens, catalog, suspect}` or `{status: "unknown", reason}`, present exactly when prompt tokens were sent. Status and reason are open sets. |

- [pinned] Refusals: `invalid_request {field}`, `unknown_decision` for the
  entire request if any decision is unknown, foreign or past retention (§11).
  Only the decisions' selecting owner may quote them.
- [pinned] Use capacities recorded in each select answer, not a fresh catalog
  read. `context_window` and `max_output_tokens` are required u64 fields; 0
  means unknown. `budget::quote(seats, prompt_tokens)` is the pure shared
  arithmetic helper, taking `{decision_id, route_key, context_window,
  max_output_tokens}` in request order. It also validates the decision list.
- [pinned] With saturating arithmetic, window is the known context window or
  128,000. Output reserve is min(max output or 32,000 when unknown, 64,000).
  For this reserve, a max output at or above the known context window is unknown.
  Seat package ceiling is floor((window − output reserve − 16,000) / 2).
  Panel ceiling is the smallest seat ceiling. A limiting tie takes the
  bytewise-smaller route key, then earlier decision in request order. Package
  context window and known flag are that limiting seat's window and whether
  its capacity was known.
- [pinned] When prompt tokens are present, room is window − prompt tokens −
  4,096, saturating at zero. The first matching unknown-output reason wins:
  `no_output_limit` (unknown max output), `no_context_window` (unknown window),
  `placeholder` (max output at least the window), `no_room` (room zero).
  The caller sends no limit and the runner applies its own. Otherwise send
  min(max output, room), record max output as `catalog`, and always include
  `suspect`, true exactly when max output exceeds 131,072. A suspect limit
  is still sent. Package ceilings do not depend on prompt tokens.
- [pinned] `check_budget_quote` requires exact equality with `budget::quote`
  over the capacities the caller received for those decisions.

### 11.3 `route.explain` — group `explain`

| Body | Members |
|---|---|
| Request (`ExplainRequest`) | `{decision_id}` |
| Answer (`ExplainAnswer`) | `{decision_id, route, runner, serving: {provider, account_id?, credential_id?}, policy_version, reason_code, note?}` |

- [pinned] Only the selecting owner may explain (§11); refusals are
  `invalid_request {field}` and `unknown_decision`.
- [pinned] `serving.provider` is the route provider. Account and credential
  bindings come from the latest `account_for` admission carrying this decision,
  otherwise select's auth; unbound members are absent. An `account_continue`
  switch does not move the binding: it carries `previous_decision_id`, not
  this decision, and its offer is not explainable. Serving stays as admitted.
- [pinned] `policy_version` is a string; `reason_code` is open (`pinned`,
  `fell_back`, `affinity`, `ranked`), for logs only. `note` is informative,
  never parsed. `check_explain(select_answer, request, answer)` checks the
  decision echo, route and runner equality, and serving provider equality.

### 11.4 `route.account_status` — group `account_status`

| Body | Members |
|---|---|
| Request (`AccountStatusRequest`) | `{provider, account_id}` |
| Answer (`AccountStatusAnswer`) | `{provider, account_id, limit_state, reset_at_ms?}` |

- [pinned] Any module may ask on its own connection, and the person. A router
  may refuse an agent's scope, also through another module, with
  `account_not_authorized`: an account's id can be an email address. The answer
  contains only ids and times.
  Unknown accounts get `limit_state: "unknown"`, never an existence refusal.
  Malformed params get `invalid_request {field}`.
- [pinned] `limit_state` is open: `available`, `limited`, `unknown`. Reset is
  Unix ms, only with `limited`, absent there when unknown.
  `check_account_status(request, answer)` checks both id echoes and that reset
  rule, preserving unknown states as strings.

### 11.4.1 `route.pool_block` — group `pool_block`

- [pinned] Agent Coordination (`reserved:prefrontal` with its own claim
  on an unscoped routing binding) may ask, and with the group
  `pool_block_runner` a runner, as below. Refuse scoped, helper and relay
  callers. Use the bound principal, never a request-supplied
  caller. Refuse unauthorized callers with `account_not_authorized`.
  The strict params object contains exactly two nonblank strings, `provider`
  and `model` in routing names. Reject malformed, duplicate or extra fields
  with `invalid_request`. No session, account list, runner or sign-in required.
- [pinned] This is a read of existing routing and quota facts. It makes no
  admission, selection, reservation, probe, spending call or state change.
  Return `blocked:true` only with fresh, authoritative evidence of an active
  quota block on every path selectable for this pair, across all eligible
  tiers and billing paths. A different provider is not an alternative unless
  actually selectable on this route. A percentage alone is not a block.
  Account for sticky sessions and due probes without claiming one.
- [pinned] Return `blocked:false` if any path might work, the set is empty,
  keyless, ambiguous or incomplete, or decisive evidence is missing or stale.
  False means no proof of a universal block, never permission to run.
  No account identifiers or account-specific details in the answer.
- [pinned] The strict result contains boolean `blocked` and, only when true,
  optional `retry_after_secs` (positive integer seconds until the next check,
  not a promised reset). Reject nulls, unknown or duplicate result fields and
  malformed replies. Transport or decode failure is not a negative answer.
  Check discovery before calling. While waiting, recheck silently on failure;
  never use a chat turn to check quota. Normal admission and holds still apply.

- [pinned] `pool_block.runner`: (added in 0.10.12) a router that declares
  `pool_block_runner` beside `pool_block` also answers a runner: a currently
  verified, enrolled `llm-runner` on its own unscoped binding, under its own
  claim. So a runner can ask before it puts a message into a chat's history.
  The request, the proof and every refusal above stay the same. The answer is
  no admission: the runner still handles a refusal when it sends.
- [pinned] `pool_block.reset`: (added in 0.10.12) only in an answer to a runner,
  and only with `blocked: true`, the result may also carry `resets_at_ms`, the
  provider's reset in Unix ms, with `limit_window` (`five_hour` or `seven_day`).
  Both are present or both are absent. For each path take the latest reset of the
  windows that are proved to block it, then the earliest of all paths, and the
  window that this time belongs to. Leave both out when the time isn't known or
  has passed. They are for showing to a person: only `retry_after_secs` says when
  to ask again. `limit_window` is open: a reader that doesn't know the word shows
  the time without it. Agent Coordination always gets the answer without them,
  because its reader may be older and refuses unknown members.

Example request and alternative responses:

```json
{"method":"route.pool_block","params":{"provider":"example","model":"model-a"}}
```

```json
{"result":{"blocked":true,"retry_after_secs":900}}
```

To a runner:

```json
{"result":{"blocked":true,"limit_window":"five_hour","resets_at_ms":1790000003000,"retry_after_secs":900}}
```

```json
{"result":{"blocked":false}}
```

### 11.5 `route.head_choices` — group `head_choices`

| Body | Members |
|---|---|
| Request (`HeadChoicesRequest`) | `{runner_module, harness?}` |
| Answer (`HeadChoicesAnswer`) | `{catalog_version, runner_module, models: [{provider, model, variants, default_variant?, service_tiers, pin_only?, billing?}], empty?: {reason}}` |

- [pinned] Any caller may ask. Malformed params are `invalid_request {field}`;
  unknown runners and runners declaring `starts_sessions: false` get empty
  models, not a refusal, unless a harness was explicitly requested as below.
  The answer is unranked; empty models is valid.
- [pinned] Optional `harness` uses the same token validation and hosted-program
  check as `route.select`. A named harness not hosted by the requested
  session-starting runner is `no_route` with reason `harness_unavailable`, and
  the refusal message names the harness. A known harness uses its own
  `serves` list (§1.2). Absent/null `harness` means every model some harness
  of the runner places, not its default harness. Use routing 0.7.11 or later
  when relying on harness-specific choices; earlier parsers ignore the member
  and continue to return runner-level choices.
- [pinned] Models are bytewise sorted by `(provider, model)`, each pair unique.
  Variants and tiers are bytewise sorted and unique; a default variant must be
  in variants. `default_variant` is the effort that the router suggests for a
  new session: the one at which the model's quality was measured, else the
  vendor's default. It doesn't say what the model does when a request names no
  effort (that is `HeadModel.default_variant` of the runner contract), so a
  caller that wants it sends it as the chosen variant. Absent means that the
  router has no suggestion. Every pair is a route the named runner runs. Listing once under
  a preferred provider or once per provider is router policy; callers assume
  neither.
- [pinned] `catalog_version` identifies the catalog used. Variants and tiers
  are the router's admitted subset at that version. Limits and prices still
  come from the catalog. `check_head_choices(request, answer)` checks the
  runner echo, sorting, uniqueness and default-variant membership.
- [pinned] `pin_only` absent means false. True means the router uses the model
  only when a caller pins it explicitly, never by its own choice.
- [pinned] `billing` is the closed set `subscription` or `per_token`
  (`billing::Billing`); absent means unknown, not a refusal. An answer with
  another value is malformed. Billing is checked when decoding the answer
  before `check_head_choices`; unknown answer members remain tolerated.
  Both optional members are omitted when not set; no new group is required.
- [pinned] `empty: {reason, categories?}` may say why `models` is empty, so that an app can tell its
  person what helps. It never stands beside a model (`check_head_choices`). The reasons:

  | `reason` | Means | What helps |
  |---|---|---|
  | `program_not_installed` (0.10.12) | The harness can't start, because its program isn't on this computer (`serves.absent` of the runner contract: `not_installed`). | Installing the program |
  | `program_switched_off` (0.10.12) | The same, because a person switched it off (`switched_off`). | Switching it on |
  | `list_pending` | The program is known, but hasn't said yet which models it can run. | Asking again |
  | `no_login_fits` | The program is ready, and no saved login works with it, or only one that has to be signed in to again. | Another sign-in or key, or signing in again |
  | `keys_withheld` (0.10.12) | No login fits among those that routing may see, and the vault doesn't let it list a group of keys that a chat could use. | Giving routing that permission back |
  | `switched_off` | A saved login would work, but the settings leave no model for chats. | The routing settings |

  The two `program_…` reasons come before every other one, since without a program neither a
  login nor a setting helps. For a request without a harness they come only when every harness that
  a new chat could take is absent; where the words differ, `program_not_installed` is given,
  because installing one is enough. A word in `serves.absent` that routing doesn't know gives no
  reason. `keys_withheld` comes only where the answer would be `no_login_fits`. Beside it, and only
  there, stands `categories`: the vault's names of the groups, at least one, an open set. Routing
  doesn't know whether such keys exist, so the sentence for a person says only that routing may not
  look there.

  `list_pending` promises that a later answer differs. A router therefore doesn't give
  it for a program that is ready and still has sent no list after several minutes; it
  leaves the member out. Absent means that the router doesn't say why. A reader treats
  a reason that it doesn't know as absent. No new group is required.

### 11.6 `route.consumer_models` — group `consumer_models`

| Body | Members |
|---|---|
| Request (`ConsumerModelsRequest`) | `{consumer}` |
| Answer (`ConsumerModelsAnswer`) | `{catalog_version, consumer, models: [{provider, model, elo?, eq?, excluded, billing?}]}` |

- [pinned] The request refuses unknown members as `invalid_request {field}`;
  `consumer` has the non-empty string grammar of §5.1. Admission is exactly
  select's §1.1 rule: a declared consumer is admitted from its declaring module
  or under a scope owned by that module. A name only in operator configuration
  is usable by any caller unless configuration names an owner. Other callers
  get `consumer_not_owned {consumer}`; unknown consumers get
  `unknown_consumer {consumer}`. Callers send this operation only to routers
  declaring its group; like the other whole optional operations, it has no
  undeclared-group refusal case (§4).
- [pinned] The answer echoes `consumer`; `catalog_version` identifies the
  catalog used. Models are bytewise sorted by `(provider, model)`, each pair
  unique. An empty list is valid. `elo` and `eq` are optional finite `f64`
  numbers, the router's own stored scores for this consumer; absent means no
  score, not zero. `excluded` is true when operator configuration excludes the
  model for this consumer. `billing` has §11.5's closed set and absence rules;
  any other value makes the answer malformed. Unknown answer members are
  tolerated. `check_consumer_models(request, answer)` checks the echo, sorting,
  uniqueness and finite scores; decoding enforces the billing set.
- [pinned] This read carries the router's own judgments only. Prices, context
  windows, modalities and model lifecycle come from the model catalog, and a
  caller reads them there.

### 11.7 `route.media_choices` — group `media_choices`

| Body | Members |
|---|---|
| Request (`MediaChoicesRequest`) | `{consumer, kind}` |
| Answer (`MediaChoicesAnswer`) | `{catalog_version, consumer, kind, engines: [{provider, model, name?, local, billing, prices, facts}]}` |

This is the list an Alfonso picks a media engine from. The Alfonso chooses;
the router only says what this computer can use.

- [pinned] The request refuses unknown members as `invalid_request {field}`.
  `consumer` is admitted exactly as in §11.6 (`unknown_consumer`,
  `consumer_not_owned`). `kind` is a non-empty open string naming the
  catalog's media model type: `image`, `video`, `speech`, `transcription` or
  `music`. A kind the router doesn't know answers empty `engines`, not a
  refusal.
- [pinned] An engine is listed only when this computer can use it for that
  consumer now: a running, nonce-verified media provider declares it for that
  kind (§13's declaration slot), a credential this computer holds can pay for
  it, the person's settings for that consumer don't exclude it, and the
  catalog doesn't mark it withdrawn or decommissioned. Engines are bytewise
  sorted by `(provider, model)`, each pair unique, unranked. An empty list is
  valid.
- [pinned] The caller submits its choice to `route.select` for the same
  consumer as a pin. The router serves an engine from this list when that
  consumer pins it. Things can change between the list and the pin; a pin
  that can no longer be served is refused `pin_unavailable` with its reason,
  never replaced by another engine.
- [pinned] `name` is the catalog's display name, absent when the catalog has
  none. `local` is true when the engine runs on this computer. `billing` is
  the closed set `per_use`, `subscription` or `free`; any other value makes
  the answer malformed.
- [pinned] `prices` and `facts` are copied verbatim from the catalog row, the
  router doesn't interpret them. `prices` holds the row's `rate.*` keys with
  their values; `facts` holds its `limit.*` and `capability.*` keys with their
  values. Either is an empty object when the row has none. A caller builds its
  estimate from `prices` with the same keys the Spending Tracker prices
  against, and treats a missing rate as unpriced, never as free.
- [pinned] `catalog_version` identifies the catalog the answer used.
  `check_media_choices(request, answer)` checks the consumer and kind echo,
  sorting and uniqueness; decoding enforces the billing set. Unknown answer
  members are tolerated.

### 11.8 `route.pinnable_models` — group `pinnable_models`

| Body | Members |
|---|---|
| Request (`PinnableModelsRequest`) | `{consumer, query?, limit?, cursor?}` |
| Answer (`PinnableModelsAnswer`) | `{catalog_version, consumer, models: [{provider, model, display_name?, pinnable, variants, default_variant?, service_tiers, billing?, cause?}], next_cursor?}` |

A caller that lets somebody name a model for one job looks here for the exact name, and
learns beforehand why a model can't be used.

- [pinned] The group stands alone: a router may declare it without any other optional
  group, and callers send the operation only to routers that declare it. Admission is
  exactly select's §1.1 rule, as in §11.6 (`unknown_consumer`, `consumer_not_owned`).
  The read covers only consumers of the kind `llm`. An admitted consumer that declares another kind is
  `invalid_request {field: "consumer"}`, because no language model can be pinned for it (§16.4).
- [pinned] The project comes from the scope's stamp alone, as on `route.select`. The
  request has no member for it, and unknown members are refused as
  `invalid_request {field}`.
- [pinned] **The answer says what `route.select` would do now** if the same caller, under
  the same scope, pinned this model with `pin_origin: "user"`, or with a plain `pin` where the
  caller may not send that member, and named no effort and no service tier.
  The job is taken as the least demanding one: `requirements` with `iq: 0` and nothing
  else, and no `pin_fallback`.
  So a job that needs more, such as pictures as input or a larger context, can still be
  refused for a model that is `pinnable`. `pinnable: true` means that the
  least demanding job would be admitted. With `pinnable: false`
  there is always a `cause`, and never otherwise: `{code, detail}`, the refusal that
  select would answer, with the same members, `detail.causes` included when select gives
  them. A caller shows it like that refusal and never reads a `message` for its meaning.
- [pinned] A model that select would admit now only as a recovery probe (§9.2), or
  only after using up a saved reset (§5.3.1), is `pinnable: false`, with the refusal
  that stands before that probe or reset. The read doesn't promise that it would work.
- [pinned] It's a picture, not a promise. All rows of one answer come from one state of the
  router. The caller still handles the refusal of the real select. The read changes
  nothing: it takes no place in a limit, counts no use, holds no account, asks no
  provider, and teaches the router nothing.
- [pinned] `query` is text of at most 256 UTF-8 bytes. It is split into words at white
  space and at the separators `/ - _ . :`; a model matches when every word is part of
  `provider/model` or of `display_name`, with the separators taken out on both sides and
  without regard to upper and lower case. A query that holds something else than white
  space but no word is `invalid_request {field: "query"}`.
- [pinned] Without a query, or with only white space, the answer lists the models that can
  be pinned, and no others. With words it also lists matching models that can't, so that
  the caller learns the reason. A model that the router doesn't know isn't listed.
- [pinned] Models that can be pinned come first. Within both halves the order is the
  router's (the better one for this consumer first, and then by `(provider, model)`), and
  it holds over all pages of one read: following `next_cursor` to the end gives every
  pair once. If what can be pinned changed in between, for example because an account
  reached its limit, the router refuses the cursor as below instead of repeating or
  leaving out a pair.
- [pinned] `variants` and `service_tiers` hold what a pin of this model may name for this
  consumer, bytewise sorted and unique. A tier is listed only when every listed variant
  can take it. `default_variant` is in `variants` and has §11.5's meaning. Another effort
  is refused by select although the model itself is `pinnable`; another tier is treated
  as §5.5 says, so one that only some efforts can take isn't listed here and may still
  work. A blocked model may have empty lists.
- [pinned] A catalog-paired model ID (§5.5) that the router serves as its base model
  with a service tier isn't a row of its own: the base model's row lists that tier
  in `service_tiers`.
- [pinned] `billing` has §11.5's closed set and absence rule. A model that can be pinned
  carries it whenever the router knows it. `display_name` is absent when the router has none.
- [pinned] `limit` is a whole number from 1 to 100, 25 when absent. `next_cursor` stands
  only when more models follow. It is opaque, and belongs to its catalog version,
  consumer, query and project. A change to any of them or to what can be pinned is
  refused as `invalid_request {field: "cursor"}`, and the caller starts again without
  it. `limit` may change between pages.
- [pinned] `check_pinnable_models(request, answer)` checks the echo of `consumer`, the
  number of rows, the halves, uniqueness, the sorted lists, the default variant, that
  `cause` stands exactly beside `pinnable: false`, and that a request without words gets no
  blocked model. Unknown members of the answer are tolerated.

## 12. Vectors and conformance

- [pinned] `test-vectors/routing-v1/` holds every op's requests and
  answers, the refusals the validators answer, one body per refusal code,
  unknown values for every open set, and the reply envelope's accepted and
  refused bodies. It also holds valid and invalid consumer declarations,
  including a byte-exact declaration round trip. `route-select-hold-control.json`
  holds the `select_hold_control` members with and without the group, the
  `accounts_blocked` refusal, and an answer naming its runner's harness.
  `route-select-prefer.json` holds the `select_prefer` members with and
  without the group, and `route-select-exclude-providers.json` the
  `select_exclude_providers` members. `route-select-task-ref.json` holds
  task references and field-named refusals with and without `select_task_ref`.
  `route-report-usage-run-id.json` holds run-attributed usage and group/field
  refusals. `route-consumer-models.json` holds stored judgments, consumer
  admission refusals and malformed answers. Its non-finite cases name the typed
  score to inject because JSON has no non-finite numeric literal.
  `route-account-continue.json` holds opt-in continuation requests, all three
  outcomes, an identical-offer retry, refusal reasons and malformed or
  undeclared requests (§9.1.1). `route-select-workload.json` holds consumer
  declaration defaults, request overrides, unknown and absent workloads, and
  malformed declarations and requests (§16.1.2). `SHA256SUMS` pins every file.
- [pinned] `cortexkit-role-routing-conformance` drives a live provider
  through these rules. Each check names the rule it holds a provider to;
  the kit's own tests pair every check with a faulty provider that breaks
  only that rule and must fail it by name. A check of an optional group's
  serving rules reports not applicable against a provider that does not
  declare the group; an undeclared-group refusal check reports not
  applicable when the provider does declare it. Either leaves its verdict a
  pass. Its README lists the checks and where the kit checks less than this
  contract says.

## 13. `route.select_engine` — group `select_engine`

`route.select_engine` remains served, unchanged and accuracy-first, during
the migration to non-llm `route.select` (§16.4.1). The two operations rank
differently during this overlap: `route.select` uses demand and catalog grade,
not accuracy-first selection. `route.select_engine` retires only in a later
breaking release, after callers have migrated to `route.select`.

- [pinned] `select_engine.opt_in`: This operation is optional and declared
  together with `select_engine`. It does not add fields to `route.select` or
  to the `routing/v1` declaration slot.
- [pinned] `select_engine.declarations`: Engines are learned only from the
  daemon catalog's `role_declarations["media-provider/v1"]` slot, using
  `cortexkit-role-media` 0.2's per-engine type. The slot is an object whose
  `engines` member is required and lists the engines; a provider may also
  carry describe's other members. Readers use `engines`, a provider of the group
  `select_media_preferred` also `preferred`, and ignore any other member. Only nonce-verified entries count. The daemon relays slots
  unread. A valid, nonce-verified slot identifies a media provider; older
  routers never read this slot and retain that module's separate routing
  declaration.
- [pinned] `select_engine.declarations_atomic`: `parse_engine_declarations`
  rejects the whole slot when `engines` is absent or an engine entry is
  malformed, including an unknown member of an engine, applying none and
  reporting the problem on health. It applies the media checker's per-engine
  checks: `duplicate_engine` for repeated `(kind, provider, model)`, `fact_too_long` for
  provider, model or list entries over 256 Unicode scalar values,
  `local_realtime_engine`, `bias_limit_invalid` for a max below 1, and
  `formats_empty`. `aspect_ratios` entries that aren't `W:H` with positive
  integers refuse the slot as `aspect_ratios_invalid`, and a non-boolean
  `audio` as `invalid_params`. Group-level describe checks do not apply to a slot.
- [pinned] `select_engine.declarations_readers_first`: Routers before
  `cortexkit-role-routing` 0.9.0 refuse an engine carrying `aspect_ratios` or
  `audio` as `unknown_member`, rejecting the whole slot. A provider must not
  declare either fact until the router it relies on runs routing 0.9.0 or
  later. Neither fact is matched by `route.select_engine` requirements in this
  version.
- [pinned] `select_engine.request`: Params are `{consumer, kind, requirements,
  privacy, caller_local?}`. `consumer` follows §5.1's ownership rules:
  `unknown_consumer` and `consumer_not_owned` apply. No consumer `priced_only`,
  demand requirement or operator pin restricts engine selection. `kind` is the
  open media kind (`transcribe`, `synthesize`, `image`, `video`,
  `stream_transcribe`, `realtime`). `privacy` is closed: `local_only` or
  `remote_allowed`. Unknown top-level members or malformed non-requirement
  members are `invalid_request {field}`.
- [pinned] `select_engine.requirements_valid`: `requirements` is an object
  with optional `language`, `voice`, `format`, `duration_ms`, `input_bytes`,
  `reference_formats`, `bias`, `size`, `resolution`, `quality`, and
  `latency_class`, and `metric`. Strings, unsigned integer byte/duration counts, a MIME
  string list and a boolean bias flag respectively are required. An unknown
  member or malformed value, including an unknown latency class, is
  `invalid_requirements {field}`. `format` for `realtime` is also
  `invalid_requirements`, because realtime formats are never matched.
- [pinned] `select_engine.caller_local`: Each `caller_local` entry has the
  media per-engine shape, `local: true`, and passes the same per-engine checks
  (including unique `(kind, model)` within the list). Otherwise it is
  `invalid_request {field}` naming a dotted, indexed path such as
  `caller_local[0].local`.
- [pinned] `select_engine.answer`: The answer is `{decision_id, expires_at_ms,
  engine: {provider, model, local, caller_local, module?, index?}}`.
  `expires_at_ms` is exactly ten minutes after selection. Local means on the
  user's hardware. A module engine has `module`, `caller_local: false`, and
  no `index`. A caller-local engine has `caller_local: true`, `local: true`,
  and `index`, its position in the request list, and no `module`; the caller
  runs it in-process without a job.
- [pinned] `select_engine.filter_order`: Filters apply to the whole remaining
  set in order: `kind`, `requirements`, `privacy`, `reachability`. When a set
  becomes empty, refuse `no_engine {filter}` naming that filter; use `kind`
  when no engines are known at all. Never time this refusal.
- [pinned] `select_engine.match_requirements`: Every stated requirement must
  be met. MIME matching ignores type/subtype case and requires every parameter
  the engine's entry states to be equal. Language matching ignores case and
  accepts an engine tag equal to the requested tag or extended by it at a
  subtag boundary (`en` serves `en-GB`, not the reverse). Voice, size,
  resolution and quality require equal list entries. An absent fact list or
  limit fails a stated requirement. `duration_ms <= max_duration_ms` and
  `input_bytes <= max_input_bytes`, counted as in media: decoded audio bytes
  (cumulative for streams), UTF-8 text bytes for synthesis, summed reference
  bytes for image/video. Each `reference_formats` entry matches a declared
  reference MIME. `bias: true` requires `bias_limit`; false adds no constraint.
  Latency must be equal to or faster than requested, in order `realtime`,
  `interactive`, `batch`; an unknown engine class meets only a request with
  no latency requirement.
- [pinned] `select_engine.privacy`: `local_only` keeps only local engines,
  including caller-local and local module engines. `remote_allowed` keeps
  both local and remote engines.
- [pinned] `select_engine.reachability`: Caller-local and local module engines
  are reachable. A remote module engine is reachable unless its provider/model
  route is fenced by a cooldown, backoff, exhausted quota or recorded failure
  under §7.
- [pinned] `select_engine.ranking`: Rank by measured accuracy for the kind,
  descending, with unmeasured engines below measured ones; then catalog cost,
  ascending, with engines lacking cost facts below costed engines; then `(module,
  provider, model)` ascending, absent strings read as empty; then index ascending.
  Speed reports never rank engines. Accuracy comes only from §15's reference-set
  evaluations, never production jobs or catalog accuracy fixtures. Without
  `engine_evals`, every engine ranks as unmeasured. Cost remains a catalog fact.
- [pinned] `select_engine.metric`: `requirements.metric` is an optional open
  string overriding the kind's default metric. The default table is:

  | Kind | Metric |
  |---|---|
  | `transcribe` | `wer` |

  A kind with no default and no requested metric ranks every engine as
  unmeasured. Arrival order of evaluations never supplies a default.
- [pinned] `select_engine.comparison_set`: For the remaining candidate engines'
  evaluations of `(kind, metric)`, choose the `set.id` whose newest evaluation
  has the latest `measured_at_ms`; ties choose the bytewise ascending `set.id`.
  Compare only scores on that `(metric, set.id)`. An engine without an evaluation
  on the chosen set ranks as unmeasured. For each `(kind, provider, model, metric,
  set.id)`, use the newest `measured_at_ms`; an equal timestamp replaces the
  previous score with the last accepted evaluation. Provider and model match
  the selection answer exactly: a new model id starts unmeasured. Caller-local
  engines receive no evaluations and remain unmeasured.
- [informative] The engine-declaring media provider reporting evaluations keeps
  one canonical set per kind and
  re-runs every engine when it changes the set, so the newest set is canonical.
- [pinned] `select_engine.report`: A decision records its consumer and is bound
  to the selecting principal. Only that principal may `route.report` it,
  joined by `decision_id` and required `outcome`; report needs no consumer or
  runner member. A foreign principal receives `unknown_decision`.
- [pinned] `select_engine.decision_admission`: After §9's slot authorization,
  `route.account_for` honours an engine decision only from `engine.module`
  for the decision's provider/model and only for a new `admission_id` before
  `expires_at_ms`. Another module, a new admission at or after expiry, and
  every caller-local decision receive `unknown_decision`. A replay of an
  admission recorded before expiry, same id and body, returns its first answer
  even after expiry; §9.1's admission conflict rule is unchanged.
- [pinned] `select_engine.explain`: `route.explain` returns `unknown_decision`
  for every engine decision in this version. Scope follows §3.

## 14. `route.engine_report` — group `engine_reports`

- [pinned] `engine_report.request`: Params are `{decision_id, kind, engine:
  {provider, model}, outcome, input: {duration_ms?, bytes?, chars?}, wall_ms,
  first_output_ms?}`. Counts and times are unsigned integers in milliseconds
  where named. `kind` and `outcome` are open strings; known outcomes are
  `done`, `failed`, `cancelled`, `ended`, matching media usage outcomes. Unknown members or malformed values are
  `invalid_request {field}`, naming the member (including nested paths).
- [pinned] `engine_report.authorization`: Only the module that declared the
  exact `(kind, provider, model)` in its nonce-verified media-provider describe
  may report it, matched by attested principal, not a caller-supplied module
  name. Refuse every other caller with `engine_not_declared_by_caller`.
  The decision must have selected that module's engine for that kind;
  otherwise it is `unknown_decision`. The reporting module need not be the selecting principal.
- [pinned] `engine_report.speed`: Send once when the job ends. Routing retains
  a rolling window per `(kind, provider, model)` of wall and first-output latency
  and derives realtime factor as `wall_ms / input.duration_ms` when duration is
  positive. Missing or zero duration has no realtime factor. The router
  documents its bounded window and exposes samples to apps through its own
  inspection interface; this version adds no inspection op. These measurements
  feed realtime filtering, never accuracy ranking. With no speed samples, the
  declared latency class remains the filter's only evidence; samples may exclude
  an engine that cannot meet the requested realtime latency. Outcome is retained
  with each sample; failed or cancelled jobs never establish successful speed.
- [pinned] `engine_report.answer`: The success answer is `{}`. Repeated reports
  for the same decision apply no additional sample. They do not release account
  leases: §9.3 still requires `route.account_observe {kind: "run_finished"}`.

## 15. `route.engine_eval` — group `engine_evals`

- [pinned] `engine_eval.request`: Params are `{kind, engine: {provider, model},
  metric, score, set: {id, items}, measured_at_ms}`. `kind` and `metric` are open
  strings. `set.id` identifies the reference set and `items` is its unsigned
  item count. `measured_at_ms` is unsigned Unix milliseconds. Unknown members
  or malformed values are `invalid_request {field}`, naming nested paths too.
  `score` must be a finite number in `0..=1`, higher is better; refuse an
  out-of-range score as `invalid_request {field: "score"}`. Report a WER-style
  metric as `1 - wer`, not raw word error rate.
- [pinned] `engine_eval.authorization`: Apply §14's attested declaration rule
  independently of decisions. A non-declaring caller is refused with
  `engine_not_declared_by_caller`. Caller-local entries confer no authority.
- [pinned] `engine_eval.reference`: Accuracy comes only from evaluation on a
  reference set: production transcription has no reference text. Keep the
  newest evaluation per `(kind, provider, model, metric, set.id)` as §13 says;
  neither speed reports nor reports of job success supply accuracy. The success
  answer is `{}`.

## 16. Consumer defaults and runner placement (independent optional groups)

- [pinned] Consumer manifests follow §16.1. Use a new runner declaration
  member that requires a group, or a new request member, only with a router
  advertising that group. Other routers refuse unread request members by name,
  never silently applying a weaker constraint. Omission (or `null`) leaves
  every existing body, serialization and report fingerprint unchanged. The
  baseline types and members keep their existing types and meanings unless
  the corresponding group is declared.

### 16.1 `consumer_declarations`

- [pinned] A module may publish every defined consumer declaration member in
  its manifest without consulting the router. A reader ignores unknown members
  of a consumer entry and ignores `priority`, `workload`, `title` and
  `description` when it does not serve the respective group. It does not
  validate ignored values, including null, and applies the rest of the
  declaration. The parser reports their full paths (for example,
  `consumers[0].title`) in `ConsumerDeclarations::ignored` so the router can
  log one warning. These paths are not wire members.
- [pinned] An invalid value of a served member still refuses the declaration
  by name. Without `consumer_declarations`, any `iq`, `ladder`, `placement`,
  `selectors` or `kind` member is refused by name, even when null; ignoring
  one could change what the consumer is or how it can be used.
  `harness_capabilities` is never a consumer declaration member and is refused
  by name. Unknown members of the slot itself or of `runner` are still refused.
- [pinned] A new ignorable declaration member may describe a consumer or
  express a preference, but must be safe to ignore. A member that restricts
  who may use a consumer or what it may spend needs its own group and must
  be refused when the reader does not serve that group.

- [pinned] The consumer slot remains the flattened object in §1.1, not a new
  nested `defaults` object. It additionally admits `iq?: 0..100`,
  `ladder?: [pin]`, `placement?: "caller_runner" | {module: string}`,
  `selectors?: [module-id | "operator_app:<app>"]`, and `kind?: string`. Members use the usual optional
  null/omission convention. Module ids are attested ids, never caller-supplied
  identities; an empty module id is invalid. Placement objects have only `module`.
- [pinned] For typed declarations, `ConsumerDeclarations::validate()` validates
  a reader without the new group, preserving the old refusal of `iq`, even
  `iq: null`. `validate_serving(capabilities)` is for declaring readers:
  with `consumer_declarations`, a valid iq default is accepted and null is
  absent. Serde presence metadata preserves this distinction without adding
  a wire member or changing serialization or equality of absent defaults.
- [pinned] A declared name is honoured only if it equals the declaring module's
  id or starts with `<module id>.`. Any other name is ignored with a health
  warning naming the module. This is an identity check after schema validation;
  it does not discard that module's other, valid names. The catalog's nonce
  verification still applies. Different attested modules cannot own one root,
  so the baseline conflicting-owner rule cannot arise for these declarations.
- [pinned] Admission succeeds when the route's attested identity is the owner
  or a listed selector, or the select comes from a daemon-stamped scope the
  owner owns. Absent `selectors` means the owner only (plus the owned-scope
  arm). A selector's own scope is not the owner's scope. No request body can
  assert either identity or scope ownership. Other callers get
  `consumer_not_owned {consumer}`.
- [pinned] A selector of the form `operator_app:<app>` is reserved and never
  names a module. It admits a select whose route the daemon marked on
  `route.bind` with `operator_app.app == <app>`: a recognised operator app's
  own route, for example `operator_app:alfonso-desktop`. A router that reads
  it declares `operator-app/v1` and keeps the bind's `operator_app` for the
  route; a request body can't assert it. It admits selection only, like a
  module selector. The decision stays bound to the route's principal (`direct`
  for an operator app), so owners keep checking jobs against that principal.
  The owner and owned-scope arms are unchanged, and an unmarked `direct` route
  still gets `consumer_not_owned`. A router that doesn't read the mark treats
  the selector as matching no route.
- [pinned] A call's explicit `iq` and `eq` override the corresponding declared
  defaults, including an explicit zero. Omission is not zero. A caller may
  omit `requirements.iq` only toward a declaring router for a consumer with a
  declared `iq` default. Dotted children inherit defaults within the owner's
  namespace; underscores do not inherit. Settings override defaults by name.
  The legacy parser and `Requirements.iq: u8` are unchanged:
  `select::parse_select_request_with_defaults` resolves admitted, inherited
  defaults before validating the call. Without a declared default, omission
  retains today's refusal. Admission and inheritance precede that helper.
- [pinned] `ladder` is the default ordered list in ladder mode, replaced by an
  operator's ladder when configured. Each entry is a pin accepted by
  `RouteRef::parse_pin`: `provider/model` or `provider/model:variant`. Entries
  that do not parse are invalid; no second ladder grammar is introduced.
- [pinned] `"caller_runner"` means the same runner **module** as the caller's
  session, on any harness of that module that can host the task. It does not
  bind the caller's harness. Resolve the module from `route.select`'s attested
  `reserved:<m>` caller when `<m>` is a catalog runner (it declares the routing
  runner slot). Otherwise use the single entry of the request's `runners`
  filter, which must name a catalog runner. With no filter, zero or multiple
  entries, or a non-runner entry, refuse `no_route` with
  `{reason: "caller_runner_unresolved"}`; this cause is not timed. The router
  never guesses. The attested runner takes precedence over the filter, but the
  filter still narrows eligible runners: a filter excluding that runner yields
  no route. Settings and the resolved runner's own declaration still apply.
- [pinned] `caller_runner` only narrows where a task of a consumer the caller
  is admitted to select will run. The consumer's owner chose who may select it,
  and declarations never widen settings, so a misstated runner can only
  misplace that task inside what settings allow. The value is not an authority
  input.
- [pinned] `{module}` limits the task to that module for a
  selector opening the session itself. Settings cannot move a consumer away
  from a declared placement. A head keeps its current placement; these facts
  govern session creation, not live head moves.
- [pinned] Declarations narrow and never widen settings. No declared demand,
  ladder, selector, kind or placement can admit a model, provider, paid key or
  runner that settings exclude. Settings still override defaults by name;
  dotted children inherit. An undeclared settings name produces a warning,
  not a refusal. An explicit settings `owner` still creates an operator-only
  consumer using the existing attested owner/owned-scope admission rule.
- [pinned] `kind` is an open list: `llm` (the default), `transcribe`,
  `stream_transcribe`, `synthesize`, `realtime`, `image`, `video`, `search`.
  Unknown well-formed tokens decode and are retained, not silently treated as
  `llm`. A consumer routes only within its kind. Catalog type words map with
  `transcription` ↔ `transcribe` and `speech` ↔ `synthesize`. Embedding and
  reranking are not routing kinds defined here.

#### 16.1.1 Scheduling priority — group `consumer_priority`

- [pinned] The flattened consumer declaration additionally admits optional
  `priority: "interactive" | "blocking" | "worker" | "background"`. Null or
  omission means undeclared, hence `worker`; no other string or type is valid.
  The operator may override priority by consumer name. Priority only orders
  eligible work under §5.3.1, never widens eligibility or grants a head scope.
- [pinned] `consumer_priority` is independent of `consumer_declarations`.
  A reader without `consumer_priority` ignores the declared value (§16.1).
  A serving reader rejects invalid values by name.

#### 16.1.2 Catalog effort policy — group `select_workload`

- [pinned] Consumer declarations may include optional `workload` on the
  flattened consumer object. LLM `route.select` reads the same member under
  `requirements`. A workload name is a string matching `^[a-z][a-z0-9_]{0,31}$`.
  Validation checks the shape, not membership in a fixed list. A malformed
  declaration is `InvalidField` naming `consumers[i].workload`.
- [pinned] Routing uses `consumers.<name>.workload` from its own settings if
  configured; otherwise explicit `requirements.workload` overrides the
  declared default. After resolving precedence, an unknown name is accepted
  and treated as no workload, not as a reason to fall back to the declaration.
  Without a workload, routing skips the per-workload default effort, minimum
  and exclusion. Effort values come only from the model catalog; there is no
  effort override in the declaration, request or per-consumer workload setting.
  Known names today are `code`, `reason`, `synthesize`, `lookup` and `quick`,
  from the model catalog's `workload.<name>.*` keys.
- [pinned] A declaration reader without `select_workload` ignores the member
  (§16.1). A caller sends `requirements.workload` only to a router advertising
  `select_workload`; a router without the group refuses that request member
  by name (§5.1). With the group, null or omission contributes no workload at
  that level. Serializers omit absent workload values.

#### 16.1.3 Consumer titles — group `consumer_titles`

- [pinned] The flattened consumer declaration additionally admits optional
  `title: string`, a human-readable label for that consumer. Every declared
  consumer may carry one, including a dotted child such as `example.review`
  under `example`. A title is one line of 1 to 60 Unicode scalar values with
  no control character: no C0 (including `\n`, `\r` and `\t`), no DEL and no
  C1. A serving reader refuses an empty string or any other non-null type as
  `InvalidField` naming `consumers[i].title`. Null or omission means
  the consumer has no title, and readers show its id.
- [pinned] Titles do not inherit. A dotted child has only the title it
  declares itself, never its parent's.
- [pinned] `consumer_titles` is independent of the other declaration groups.
  A reader without it ignores the declared title (§16.1). Serializers omit
  an absent title, preserving the exact wire bytes of declarations without it.
- [pinned] Routing passes each accepted title through on `role.describe`
  (§4). A title never affects admission, ownership, defaults or selection.

#### 16.1.4 Consumer descriptions — group `consumer_descriptions`

- [pinned] The flattened consumer declaration additionally admits optional
  `description: string`, a human-readable summary of the consumer's task.
  Any consumer may declare one, with or without a `title`. A description is
  one line of 1 to 120 Unicode scalar values with no control character: no
  C0 (including `\n`, `\r` and `\t`), no DEL and no C1. A serving reader refuses
  an empty string or any other non-null type as `InvalidField` naming
  `consumers[i].description`. Null or omission means
  the consumer declares no description. A dotted child does not inherit
  its parent's description.
- [pinned] `consumer_descriptions` is independent of the other declaration
  groups. A reader without it ignores the declared description (§16.1).
  Serializers omit an absent description, preserving the exact wire bytes of
  declarations without it.
- [pinned] Routing passes each accepted description through on `role.describe`
  (§4). A description never affects admission, ownership, defaults or selection.

### 16.2 `runner_harness_facts` and shared exclusion specs

- [pinned] Existing `runner.harness_limits.<harness>` entries additionally admit
  `starts_sessions?: bool` and `capabilities?: [token]`. Missing
  `starts_sessions` inherits the runner-level value; missing capabilities
  asserts no new task capability. 0.8.0 deleted `exclude`: a harness that
  can't run a model leaves it out of its `serves` list (§1.2).
  `capabilities` is open: defined names are `one_off` (can host a tool-free
  one-off session), `fork_answer` (can answer a fork), `output_cap` (can enforce
  the requested output cap), `submit_tool` (can submit a worker's result through
  a tool), `final_text` (can return a worker's final text), and `plans` (can run
  a worker's plans).
  Unknown tokens are retained and confer no known capability.
- [pinned] A harness with `starts_sessions: false` never hosts a new session.
  Per-harness facts only narrow runner-wide offers, never widen them. Existing independent
  malformed-map warning and fallback rules still apply.
  `typed_harness_limits_serving` gates new facts for a reader; without the group,
  such a map is not applied. The ungated typed accessor validates producer data.
- [pinned] Shared exclusion specs have forms `provider`, `provider/model`,
  `-provider`, `-provider/model`. Each entry is trimmed. Consumers drop an empty
  entry, a bare `-`, or an empty slash segment; producers must refuse these
  entries, never emit them. The first slash separates provider from model;
  the rest belongs to the model, so `openrouter/anthropic/example-model` names
  provider `openrouter`, model `anthropic/example-model`.
- [pinned] A provider spec matches all keys under that provider at a slash
  boundary. A model spec matches that exact key or its slash descendants, never
  a substring or a prefix inside a segment. Model-level matches beat
  provider-level matches regardless of order; within each level, the later
  matching entry wins. A positive entry uses the list's base value; `-` flips
  it. A list with no matching entry leaves the caller's value unchanged.
  `route_spec::is_route_spec`, `matches` and `resolve` share these
  rules; `resolve` returns `None` when there is no match.
- [pinned] There are no globs, version ranges or special `:variant` semantics
  in exclusion specs: a colon is part of the literal model id. A harness
  refusing old model generations lists those model ids explicitly. Ladder pins
  use their own parser, not this exclusion grammar.

### 16.3 `decision_harness`

- [pinned] A decision names the chosen runner module and, when the runner
  declares programs, its harness, using the existing
  `runner: {module, model, auth?, harness?}` object. No member
  changes type. When the selected runner declares harnesses, a decision produced
  under this group MUST carry `runner.harness` naming one of those declared
  programs: its default, or the program chosen by the request or applicable
  limits. When the selected runner declares no harnesses, the decision MUST
  omit `runner.harness`; a module id or other invented name is not a program
  declaration. A creating send uses the chosen harness when present; a runner
  refuses a contradictory harness instead of silently substituting. The router
  selects a harness that can host the task and route, not merely a runner's
  default.
- [pinned] Callers' `runners` and `harness` only narrow allowed placements.
  If nothing remains, the answer is `no_route` with reason `harness_unavailable`.
  Settings remain the source of allowed placements; shipping these groups does
  not by itself move any workload.

### 16.4 `select_kind` and `select_eligible_routes`

- [pinned] `select_kind` adds `kind?: string` to `route.select`. It uses the
  same open kind list as declarations; omission means `llm` unless the admitted
  consumer declares another kind. A call cannot cross a consumer's declared
  kind. Unknown kinds are retained and have no implicit fallback to another kind.
- [pinned] `select_eligible_routes` independently adds
  `eligible_routes?: [{provider, model, variant?}]`, using `RouteRef`. These are
  routes, not pins, provider globs or exclusion expressions. The caller computes
  the subset for this call (format, duration, filters or other eligibility).
  Routing ranks within it and never adds to it, even for a pin or ladder.
  An explicitly empty subset is `no_route`, never `invalid_request`. Omitted
  means no additional subset restriction. Other policy and request restrictions
  still intersect it. Repeated entries do not grant any additional eligibility.

#### 16.4.1 `select_media`

- [pinned] `select_media.advertisement`: `select_media` requires `select_kind`.
  A router lists the group in `role.describe.capabilities` and lists in
  `role.describe.kinds: [...]` the non-llm kinds it serves through `route.select`.
  A caller sends a non-llm `kind` only when listed. A router advertising the
  group refuses an unlisted non-llm kind with `invalid_request {field: "kind"}`,
  never a silent fallback. Without the group, today's `select_kind` behaviour
  is unchanged. This is the one selection operation for non-llm kinds, media
  now and search when a router advertises `select_search` (§16.4.2).
- [pinned] `select_media.requirements`: The request still uses one
  `requirements` object. A media kind admits §13's requirement members
  verbatim: `language`, `voice`, `format`, `duration_ms`, `input_bytes`,
  `reference_formats`, `bias`, `size`, `resolution`, `quality`, `latency_class`,
  and `metric`, with the same types and matching rules. It additionally admits,
  for `image` and `video`, `aspect_ratio` (`"W:H"`, positive integer components,
  a catalog-supported ratio), and for `video` alone `output_duration_ms`
  (unsigned milliseconds, no greater than the catalog's output-duration limit)
  and `audio` (bool). As in the media contract (`media.engine.matching`),
  `audio: true` requires a catalog row that says the engine makes sound, and
  every engine meets `audio: false`, also one that can make sound and one whose
  row says nothing about it. For any other media kind each of the three is
  refused as `invalid_requirements {field}` with its name. (Until 0.10.36 this
  read `audio` as an exact match, so that a silent video could go to no engine
  that also makes sound, and it named `aspect_ratio` for video only.) It also admits `input_characters`, an unsigned count of Unicode
  scalar values in the text to synthesize, only for `synthesize`. A router
  pricing per character prefers this count over `input_bytes`; without it,
  bytes remain the ceiling. Either count gives only an estimate until the
  vendor's measured count arrives, because some vendors bill fewer characters
  than the text holds. `input_characters` is refused for `llm` and every other
  media kind as `invalid_requirements {field: "input_characters"}`. It needs no
  new group: a router that does not read it refuses it by name under §5.1,
  and `requirement_fields` lists it when read.
  An absent fact fails a stated requirement, `audio: false` excepted. These media members
  are refused for `llm`. Conversely, non-llm kinds refuse `eq`,
  `context_window`, `max_output_tokens`, `tools`, `tool_capabilities`,
  `modalities`, `structured_output`, `questions`, `input_tokens`, and
  `max_cost_usd`. Section 5.1's refuse-by-name rule still applies: a member the
  router does not read is `invalid_requirements {field}`, never ignored,
  even if another router reads it. `requirement_fields` lists the members read.
- [pinned] `select_media.metric_limit`: `requirements.metric_limit` is
  `{metric: string, at_most?: number, at_least?: number}`, with exactly one
  finite bound. Malformed limits are `invalid_requirements {field:
  "metric_limit"}`. This is a hard requirement, not a ranking hint: compare
  §15's evaluation score on that metric using §13's comparison-set and newest
  evaluation rules; an engine with no comparable evaluation fails it. A
  separate `requirements.metric` still chooses the ranking metric as in §13.
- [pinned] `select_media.privacy`: Top-level `privacy` is required for a
  non-llm kind and is `local_only` or `remote_allowed`. Top-level
  `caller_local?` reuses §13's per-engine shape, uniqueness, local-only checks
  and dotted, indexed refusal paths. Both members are admitted only for a
  non-llm kind; sending either to `llm` is `invalid_request {field}`. Catalog
  attestation, requirement matching, privacy and reachability reuse §13.
- [pinned] `select_media.demand`: Only for a non-llm kind under this group,
  the media request's `requirements.iq` is optional. When present it is a level
  from 0 to 100 mapped onto that kind's catalog `quality.grade` scale relative
  to the highest routable grade of that kind, as llm iq maps onto Elo. Select
  the cheapest route at or above that level by expected job cost, with unknown
  cost after known cost. A default iq declared under `consumer_declarations`
  supplies the level when the request omits it; explicit zero overrides it.
  With a level, rank adequate routes by expected job cost ascending (known
  before unknown), then grade descending, then measured result descending
  (§15, read as §13 does), then deterministic §13 identity order. The level is
  the bar; cheapest adequate decides. A caller needing a measured quality
  floor states `metric_limit` separately. A graded route below the level is
  ineligible. Ungraded routes remain eligible as unknowns, after every adequate
  graded route, regardless of cost. Order ungraded routes among themselves by
  expected job cost ascending (known before unknown), then measured result
  descending (measured before unmeasured), then deterministic §13 identity
  order. If no routable route of the kind is graded, the level maps to nothing
  and selection uses this ungraded order, including for caller-local engines
  and consumers with a declared default level.
  A caller-local engine takes its catalog row's `quality.grade` when the catalog
  has a row for that kind and model, since the grade belongs to the engine
  wherever it runs; without one it is ungraded. Its expected job cost is a
  known zero: nothing is billed to anyone in the fleet.
  When the request carries no quantity for the job's unit, order expected job
  cost by the matching unit rate (`<role>.per_<unit>` for the job's role and
  unit), lower rate first. Within a group of routes with equal rates, the
  lower `minimum` comes first (an absent `minimum` counts as zero) when every
  route in the group has a known minimum; otherwise the whole group falls
  through to the next ranking key, so the comparison stays transitive.
  For a linear price this is the job-cost order at any quantity; a `minimum`
  or `step` can reorder small jobs, which a caller avoids by stating the
  quantity. A module engine with no rate in that role and unit has unknown
  cost and ranks after known costs. A caller-local engine stays a known zero.
  With neither request level nor declared default, rank grade descending
  (graded before ungraded), then measured result descending (measured before
  unmeasured), then expected job cost ascending (known before unknown), then
  deterministic §13 identity order. Examples:
  - Among two adequate grade-400 engines with evaluation scores 0.9 at expected
    cost 10 and 0.8 at expected cost 1, a stated level chooses the cost-1 engine;
    no level chooses the score-0.9 engine.
  - Adding an ungraded engine at expected cost 0 does not displace either
    adequate graded engine.
  - If all three engines are ungraded, the cost-0 engine wins even with a
    stated or declared level.
  An empty eligible engine set is `no_route` (§5.3), or `pin_unavailable` when pinned.
- [pinned] `select_media.preferred`: (added in 0.10.12) a media provider may
  name engines of its own that come first, in the member `preferred` of its
  `role_declarations["media-provider/v1"]` slot, beside `engines`: a list of
  `{kind, provider, model}`, best first (media contract,
  `media.describe.preferred`). After every filter (requirements, `metric_limit`,
  privacy, reachability, exclusions, `eligible_routes`), a listed engine that is
  still in the set comes before every engine that isn't listed, whatever its
  grade, the requested level, its cost, and also before a caller-local engine.
  The level of `select_media.demand` doesn't make a listed engine ineligible.
  Several listed engines keep the list's order; of several providers, the one
  with the bytewise smaller module id comes first. A pin and the person's own
  ladder still decide before this rule. Only an engine that the same slot
  declares with `local: true` counts. While a listed engine's route is in a pause
  after repeated failures (a cooldown, a backoff or a recorded failure, §7), it
  isn't put first: it stays in the set and ranks like an engine that isn't listed,
  so the level applies to it again, and the next listed engine moves up. A router
  ignores every other entry, a malformed one and a malformed list (`null` is one),
  and reports it on health; unlike a malformed engine it never refuses the slot.
  An entry with a member that the router doesn't know still counts. A repeated
  entry keeps its first place. A repeat, and an entry whose engine the slot
  doesn't declare, are normal for a moment after a model was removed: a router
  reports them as a note, never as a fault that makes it unhealthy. A router that
  applies this rule declares the group `select_media_preferred`. One without it
  ignores the member and ranks as before, so a provider may send it at any time.
- [pinned] `select_media.local_engine`: (added in 0.10.12) running a module's
  engine with `local: true` is billed to nobody. Its answer carries no `price`,
  and the dollar-cap rule of `select_media.price` never refuses it for that. When
  it isn't listed in `preferred` it ranks with an unknown cost, as before, also
  where the catalog has a rate for that provider and model: a slow engine must not
  win by being free.
- [pinned] `select_media.local_bias`: (added in 0.10.12) `bias: true` stays a
  requirement for every engine as long as an engine with `bias_limit` is left
  after every other filter: a free recognizer that takes no word list must not win
  over one that spells the names right. An engine with `local: true` and no
  `bias_limit`, a module's or the caller's, may take such a request in three cases:
  it is listed in `preferred` and its route isn't in a pause; a pin or the person's
  own ladder names it; or no engine with `bias_limit` is left. For a module's
  engine the last two hold only when the module's slot has the member
  `preferred`, filled or empty: that says that the module takes the words for such
  an engine and drops them. An older module refuses them. Whoever runs it
  drops the terms and says so (media contract, `media.bias.local`). An engine that
  isn't local never takes a request with bias without `bias_limit`. This is an
  exception from §13's matching for `route.select` only.
- [pinned] `select_media.answer`: For a non-llm kind the answer is
  `{decision_id, expires_at_ms, engine: {provider, model, local, caller_local,
  module?, index?}, price?}`. The engine matrix, caller-local index and exact
  ten-minute expiry are §13's. `select_media::SelectMediaRequest`,
  `MediaRequirements` and `SelectMediaAnswer` are separate decoding types for
  the same `route.select` wire operation: dispatch by the kind the caller sent
  before choosing a parser, never by guessing the answer shape. The llm
  `SelectRequest` still requires `iq`; `SelectAnswer` still requires its route,
  runner, context and output limits, explanation and other existing members.
  Neither its validation nor its `rates_per_mtok` is loosened.
- [pinned] `select_media.price`: A non-llm answer's optional price is a unit
  price: `{basis, multiplier?, rates: {"<role>.per_<unit>": {rate, step?,
  minimum?}}, estimated_task_usd?}`. The key notation is a placeholder: use
  catalog keys verbatim, including `input.per_character`,
  `input.per_audio_second`, `output.per_image`, and `output.per_video_second`.
  An unmatched role/unit stays unpriced; never borrow a different unit's rate.
  Section 16.5's basis, multiplier, finiteness, division for subscription
  equivalent, estimate-not-money and `price_unknown` rules apply unchanged.
  Rates and minimums are finite and non-negative; steps are finite and
  positive. Omit `price` only when no catalog rate matches the job's role and
  unit, or as `select_media.local_engine` says. When a rate matches but the
  request carries no quantity (for example a transcribe with no `duration_ms`),
  the answer carries `price` with the matching `rates` and omits
  `estimated_task_usd`; the caller multiplies by its own quantity. A caller-local selection carries no `price`, and the dollar-cap
  rule (a caller holding a dollar cap refuses to send without a price) applies
  to module engines only, except those of `select_media.local_engine`: a
  caller-local selection costs nothing and is never refused for lacking a price.
- [pinned] `select_media.policy`: Pins, ladders, `exclude`,
  `exclude_providers`, `eligible_routes` and `not_for` apply to module engines
  by `provider/model`. A pin is one fixed model, whoever serves it. A pin
  naming a caller-local `(kind, model)` selects that engine only when the
  caller offers it in `caller_local`; otherwise answer `pin_unavailable`.
  A pin naming a module model excludes caller-local engines. A ladder entry
  naming a caller-local model is usable only when offered. Caller-local
  engines take part in ladders and demand ranking unless a pin is in force.
  No further mapping from operator settings to kinds is specified here.
- [pinned] `select_media.decisions`: Report these decisions through
  `report_attempt_outcomes`. `route.account_for` admits a media decision under
  `select_engine.decision_admission`'s module-binding, expiry and replay rule;
  caller-local decisions cannot be admitted by a module.

#### 16.4.2 `select_search`

- [pinned] `select_search.advertisement`: The `select_search` group requires
  `select_kind` and `select_media`. A router advertising it lists `search` in
  `role.describe.kinds`. Callers send `kind: "search"` only to a router listing
  it. Without the group the router refuses search as §16.4.1 specifies, never
  falling back to media or llm selection.
- [pinned] `select_search.declarations`: Routes are learned only from the daemon
  catalog's `role_declarations["search-provider/v1"]` slot. The slot is an object
  with required `routes: [{provider, model}]`; each route names a catalog search
  row, with 1 to 256 Unicode scalar values in each provider and model. The
  account or connection held by a provider module sits under the route and is
  never in the slot. Only nonce-verified entries count; the daemon relays slots
  unread. A route's engine identity is `(module, provider, model)`, as for media
  module engines. For example, module `example-search` may declare routes for
  consumer `example-search.web_search` without declaring any account identity.
- [pinned] `select_search.declarations_atomic`: `parse_search_declarations`
  rejects the whole slot when `routes` is absent, any member is unknown, any
  provider or model is empty or overlong, or a route is malformed. A repeated
  `(provider, model)` within one slot is `duplicate_route`. Apply none of a
  refused slot and report the problem on health, as §13's `declarations_atomic`
  requires.
- [pinned] `select_search.requirements`: For `kind: "search"`, `requirements`
  is an object admitting only optional `iq`, the §16.4.1 `select_media.demand`
  level mapped onto the kind's catalog `quality.grade`. Every other member,
  whether media or llm, is `invalid_requirements {field}` under §5.1. Top-level
  `privacy` is required as in §16.4.1. Search routes are remote, so `local_only`
  leaves no route and answers `no_route`. `caller_local` is refused as
  `invalid_request {field: "caller_local"}`. `eligible_routes` works as §16.4.
  The separate `select_search::SelectSearchRequest` decoding type admits the
  shared `consumer`, `pin`, `exclude` and `exclude_providers` members that
  §16.4.1 admits, without loosening `SelectRequest`, `SelectMediaRequest` or
  `MediaRequirements`. Dispatch by the kind the caller sent.
- [pinned] `select_search.key_reports`: For `kind: "search"` two reports without
  `attempt_outcome` are recorded and neither start nor end a pause of the route:
  `outcome: "refused"` with `refusal_class: "credential_refused"` (the key was
  refused), and `outcome: "failed"` with `runner_code: "quota_exhausted"` and,
  when proven, `reset_at_ms` (the key is used up). The route stays selectable,
  because one route can be served by several keys that only the caller knows.
  So the caller keeps track itself: it leaves out a refused key by its version,
  decides when to check it again and ends the exclusion at once when the key is
  replaced; it leaves out a used-up key until its reset or a bounded check, and
  it names the cause itself when no key is left. Routers from 0.1.0 of
  the public `ck-striatum` on behave this way.
- [pinned] `select_search.allowance_left`: Top-level
  `allowance_left?: [{provider, model}]` is admitted only for `kind: "search"`
  under this group. On every other kind it is
  `invalid_request {field: "allowance_left"}`. Every entry must appear in
  `eligible_routes`, which must then be present; otherwise refuse
  `invalid_request {field: "allowance_left[<i>]"}` naming that entry's index.
  Repeated entries have no further effect. A listed route has free allowance
  for this call: its expected job cost is a known zero, exactly like a
  caller-local engine under `select_media.demand`. The quality level still
  comes first: a graded route below it remains ineligible. Allowance therefore
  wins only among adequate routes. With neither request level nor declared
  default, the zero participates at the cost key's position in that ordering,
  after grade and measured result. The answer still carries the route's catalog
  `price`, because a caller holding a dollar cap reads it.
- [pinned] `select_search.answer`: Reuse `SelectMediaAnswer`; §16.4.1's `answer`,
  `price`, `policy` and `decisions` rules apply unchanged. Catalog unit keys are
  carried verbatim, including per-request or per-result keys, without borrowing
  another unit's rate. `engine.local` and `engine.caller_local` are false, and
  `engine.module` names the declaring module. Reports use §16.6's closed status
  set as written: a search provider reports zero results as `served_empty` and
  reports a provider-named wait only on `throttled`.

### 16.5 `select_price`

- [pinned] A select answer may carry:
  `price: {basis, multiplier?, rates_per_mtok: {input, output, cache_read?,
  cache_write?, cache_write_ttl?: {<lifetime>: rate}}, estimated_task_usd?}`.
  Rates, multiplier and estimates are JSON numbers (`serde_json::Number`, as
  the existing `max_cost_usd` uses), not decimal strings or integer micros.
  Rates and estimates are finite and non-negative; a multiplier is finite and
  positive. `input` and `output` are required, other rate roles are optional.
- [pinned] Producer bases are exactly `metered` and `subscription_equivalent`.
  Metered carries the catalog's list rates and **no multiplier**.
  Subscription equivalent carries those list rates divided by the value
  multiplier, and **must state that multiplier**. The multiplier is the router's
  measured subscription value multiplier when available, otherwise the operator's
  configured value. Plan pressure is a scarcity signal, not a price, and stays
  out of rates. Readers may retain unfamiliar record bases; producers must not
  emit them.
- [pinned] Every rate is already the rate the caller multiplies reported usage
  by: `cost = Σ(tokens × rate / 1_000_000)` for either basis. Reasoning tokens
  are inside `output`, never added twice. The caller multiplies and settles;
  the runner reports usage only and never derives a charge from this answer.
- [pinned] `cache_write_ttl` keys are the catalog's lifetime strings verbatim,
  not a closed enum. A usage bucket with a lifetime is priced only by the
  matching lifetime entry. An unmatched lifetime is unpriced, **never borrowed
  from plain `cache_write`**. Samples include `5m`/`1h` and `30m`/`12h`/`24h`.
  Catalog `.above_context.<n>` conditions are resolved by routing for the
  selected request: the answer carries the applicable rate, not the condition.
- [pinned] `estimated_task_usd` is routing's per-task estimate, suitable for a
  caller's pre-call reserve. All these numbers are an **estimate of value, not
  money spent**; every reader must present and interpret them that way.
- [pinned] Routing omits `price` if it cannot price the route. A caller holding
  a dollar cap must refuse to send without a price (`price_unknown` at that
  caller). This is the caller's rule, not a routing refusal. Neither the runner
  nor an absent estimate is an alternative rate source.

### 16.6 `report_attempt_outcomes`

- [pinned] `route.report` additionally carries
  `attempt_outcome?: {status: string, retry_after_ms?: u64}`. It is authoritative
  over legacy `outcome` when the router declares this group. Producers emit
  exactly this closed set; decoding is open and an unknown status counts
  **nothing**, including no route penalty, score change, cooldown or affinity
  change. This overrides the legacy unknown-`outcome` failure rule only when
  `attempt_outcome` is present. Without it, all old report effects remain.

  | `status` | Meaning | Companion legacy `outcome` |
  | --- | --- | --- |
  | `served` | Work served | `completed` |
  | `served_empty` | Served with an empty result | `completed` |
  | `quota` | Route quota exhausted | `failed` |
  | `throttled` | Retryable throttling | `failed` |
  | `credential` | Credential cannot serve | `failed` |
  | `unavailable` | Provider unavailable | `failed` |
  | `rejected` | Caller's own bad request | `cancelled` |

- [pinned] `rejected` never counts against a route. There is no faithful legacy
  value for it: `cancelled` is the mildest no-penalty approximation. Likewise
  `served_empty` loses the empty-result distinction when mapped to `completed`;
  quota/throttled/credential/unavailable lose their specific cause in `failed`.
  Callers send the table's companion, so readers never infer contradictory
  effects. Known statuses with a different companion are `invalid_request
  {field: "outcome"}`. A future unknown status is read without imposing a
  legacy-companion check; a producer of this version never emits it.
- [pinned] `retry_after_ms` is optional for `throttled` and means **the provider
  named this wait**. It is an unsigned integer duration, including zero. Absent
  means unknown, and routing applies its own backoff; a runner must not invent
  a duration when the provider supplied no wait or reset time. The member is
  invalid on every other status: `invalid_request
  {field: "attempt_outcome.retry_after_ms"}`. Malformed values, including
  non-integers and negative numbers, are refused by that same field path.
