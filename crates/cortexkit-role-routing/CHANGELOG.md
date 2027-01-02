# Changelog

## 0.10.43

- §5.7: a model at a person's own address counts as covered for `cost: "nothing_extra"` when the person said that it costs nothing, and only where the person put it. Contract text only.

## 0.10.42

- §9.1.6: a runner whose first request has more than doubled asks the owner only for the part above `first_step_nanos`, because the hold already reserves that number. On another sign-in, model or tier it asks for the whole price as before. Contract text only.

## 0.10.41

- §9.1.6: `budget_hold.first_step_nanos` stands only when the question was asked with `strict_placement`, and not when the input or the output rate was a guess. Otherwise a repeated question could report a new price on an older, smaller hold. Contract text only.

## 0.10.40

- One card for a message at a full spending limit, with the real price (`account_first_step`, §9.1.6). `route.account_for` reads the size of the run's first request, the router prices its placement as that step, and `budget_hold.first_step_nanos` tells the runner that it needn't ask about this step again.
- With the runner's `run_id` in the same request, the answer to that card can cover the whole run (`cortexkit-role-budget` 0.1.33).

## 0.10.39

- When every key was refused by its own limit and the runner repeats the same `admission_id`, the router asks for the other keys again, too. A limit that the person raised on the second key helps a waiting message at once instead of at midnight. Contract text only.

## 0.10.38

- `spend_check_unavailable` may carry `detail.causes`, for example that the Spending Tracker's database is damaged. Nothing else goes into its detail.

## 0.10.37

- `select_media`: every engine meets `audio: false`; only `audio: true` needs the catalog's fact, as in the media contract. Images take an `aspect_ratio` too. `aspect_ratio`, `audio` and `output_duration_ms` are refused by name for a kind that doesn't have them.
- A pinned media engine that misses requirements is refused with their names in `detail.unmet`.

## 0.10.36

- Contract: a grant for another key takes the conversation over at `admission_started` only if the active pin is still the one of the grant's time, renewed or not. The same words as for media jobs. Text only.

## 0.10.35

- Knows the tool capability tag `mail.read/v1` (`cortexkit-role-tool-provider` 0.15.49).

## 0.10.34

- Contract: `requested_account` always fixes the account for a later `account_continue`. So a router sends a runner
  that admits a sign-in method itself `auth.pool` alone, without a `credential_id` (§5.2). All versions of our
  router do that already. No change in the types.

## 0.10.33

- Contract: another key for a media job (§9.1.5) says what a renewal keeps, which admission
  every later message names, and when the affinity moves. No change in the types.
- Contract: `route.pinnable_models` refuses a consumer of another kind than `llm` (§11.8).

## 0.10.32

- Add the optional `pinnable_models` group (`route.pinnable_models`), with
  request and answer types, shared Unicode query matching, page validation and
  wire samples.

## 0.10.31

- **For routers:** a plan's own key that the vault marks `subscription_included` counts as covered for `cost: "nothing_extra"`, like a plan's sign-in. Text only.

## 0.10.30

- **For routers and media providers:** `media_other_key` lets a media provider ask for the next key when the first one's own limit refused a job that hasn't started. Text and the group's name; the types are those of `other_key`.

## 0.10.29

- **For modules that call search services:** a report that one key was refused or is used up is recorded and never pauses the route (§16.4.2 `select_search.key_reports`). The caller keeps track of its keys itself. Public routers behave this way already.

## 0.10.28

- **For routers:** try another eligible key at admission after the asked key's own limit, only with a strict-placement budget owner. Advertise `account_for_other_key` with `account_for_card` to offer provisional keys during a run.
- **For routers and callers:** negotiate `cost_nothing_extra` before requesting covered or local routes. Retain the restriction with the decision and check any required answer echo before starting work.
- **For routers:** a continuation compares who pays for the run (the agent or the one it works for, and the project) with the original admission. Another payer is answered `unknown_decision`.

## 0.10.27

- **For runners and the spending owner:** the record of an attempt that can be paid on top of a plan says which provider's
  sign-in was chosen and how it signs in: `sign_in: {provider?, auth_method?}` (§9.1.3, `sign_in::AttemptSignIn`). A
  sign-in's name proves neither. Sample: `attempt-sign-in.json`.

## 0.10.26

- **For routers and runners:** a run goes on with another key when its pay-per-use key has no credit left:
  `account_continue_billing` and `limit_window: "billing_exhausted"` (§9.1.1). Until now the run ended, although other
  keys of the same provider had credit. Only an exact refusal before any output counts, and only the refused request is
  sent again. A subscription's `credit` wall still doesn't continue on another account.
- A continuation may carry `card: "never"`, so that a run that doesn't wait at a spending limit files no card for the
  account it moves to. Only for routers that declare `account_for_card` and `account_continue_billing`.
- `account_continue::SIGNED_OUT` and `account_continue::BILLING_EXHAUSTED` name the two reasons.

## 0.10.25

- **For routers:** say with a limit's refusal or hold how many accounts could serve the request and when the first of
  them is free again: `pool_reset` (§9.1.4). With several accounts, a chat showed the reset of the one that had failed,
  which can be days later.
- **For runners and apps:** pass it on unchanged and show it. It decides no retry.
- §10's table names the hints that `account_pool_exhausted` and `account_pool_reserve_limited` carry, and that the time
  comes before the delay. Text only.

## 0.10.24

- **For routers and runners:** a `budget_hold` whose `owner` is `null`, empty or otherwise no module id makes the whole answer malformed. It was read like a hold from before owners were named and would have gone to `astrocyte`.

## 0.10.23

- **For routers and runners:** a caller may be asked to wait for the spending limits only when its route names `spend-check-wait/v1` and `account-final-on-resume/v1` (§9.1). One word alone counts as none. What a route has named stays while it's open: the router doesn't drop the wait because the budget owner is away.
- `accepts_spend_check_wait` answers it for a route's words, and `accepts_spending_unsettled` builds on it.

## 0.10.22

- **For routers and runners:** a run whose hold belongs to another budget owner than today's ends instead of asking the new one without `hold_id` (§9.1, `budget/v1` 0.1.25). The 30 seconds for a project that the service doesn't know start anew when it didn't answer in between (§5.6). Text only.

## 0.10.21

- **For routers and runners:** `budget_hold` names the budget owner that gave the hold, in the optional `owner`. A hold goes to no other module; `BudgetHold::owner` also answers for holds from before.
- **For routers:** project settings that can't be read right now are not `unresolved`. A delegated request without a saved copy is refused with `routing_not_ready` until they can be read (§5.6). `no_route` has the new reason `project_settings`.
- **For callers:** `routing_not_ready` may carry `retry_after_ms` and a `reason`; `project_settings` says that routing waits for the project's settings.
- `refusals::retry_class` calls `spend_check_unavailable` and `spending_unsettled` transient, as the contract does. It said permanent.

## 0.10.20

- **For routers and runners:** `renew` and `reassign` can repeat their question with the `choice` of a `spending_unsettled` refusal, as the contract says for every mode. The parser refused it there.

## 0.10.19

- **For routers and spenders:** `spending_unsettled` carries retry advice and an opaque choice to echo on the same admission or continuation. The refusal is untimed and only available to callers that opt in to both spending-check capabilities.

## 0.10.18

- **For routers:** return the untimed `spend_check_unavailable` error only on routes that name `spend-check-wait/v1`. It records no admission or continuation answer, so those callers can ask again with the same id.

## 0.10.17

- Contract only, **for routers** (§9.1): in a limit that the router passes on, `held_nanos` goes only to
  a runner that names `open-spend-limit/v1` on the route that asks.

## 0.10.16

- Contract only: a release (§9.2.1) clears up and never makes an `admission_id` free for another question.

## 0.10.15

- Names `spending_placement_changed` as a permanent, untimed `account_unservable`
  reason. Do not release the earlier admission's spending hold or withdraw its approval card.
- An admission answer or continuation offer can mark a sign-in choice with
  `paid_credits: true` when the work is expected to cost extra on top of a plan.
  Asking again for the same admission returns the recorded mark.
- Contract only, **for routers** (§1): a direct key that finds its catalog rows through `serves` is no
  gateway. A key that a plan covers stays covered.

## 0.10.14

- Contract only, **for routers** (§9.1.1): the `request_id` of a budget extension for a continuation
  is made from the continuation and the sign-in it would offer. The same offer uses the same id again,
  another sign-in another one, so an open question about one sign-in never counts for a different one.
  A router that lost the hold's id asks for the placement again without a `credential_id` and extends
  the hold it gets back.

## 0.10.13

- **For routers:** use `select_media::retain_for_bias_with_local_policy` for
  `select_media_preferred`. Pass `LocalBiasPolicy::Listed` for an unpaused, provider-listed
  engine. Otherwise pass `MayDropTerms { named }` only for a caller-local engine or when
  `EngineDeclarations::takes_words_locally()` is true for the module's slot. Pass
  `CannotDropTerms` for older modules. Set `named` when the pin or the person's ordered
  list of routes names the engine.
  The old `retain_for_bias` stays but cannot enforce the slot rule.
- **For media providers:** `EngineDeclarations::with_preferred(vec![])` now writes
  `"preferred": []`. Use it if the provider can accept and drop words for local engines
  without `bias_limit` but has no engines to put first. Omit the member if it can't.

## 0.10.12

- `route.head_choices` can also say that no program can run: the harness isn't installed
  (`EmptyReason::ProgramNotInstalled`), a person switched it off (`ProgramSwitchedOff`), or the
  vault doesn't let the router list a group of keys that a chat could use (`KeysWithheld`, with
  the groups' names in `EmptyChoices::categories`; build it with
  `HeadChoicesAnswer::with_keys_withheld`). `check_head_choices` refuses `categories` beside any
  other reason, and `keys_withheld` that names no group (`HeadChoicesProblem::EmptyCategories`).
  **For routers:** the two program reasons come from the runner's `serves.absent` (runner
  contract 0.10.82) and before every other reason. **For apps:** add a sentence for each new
  reason; an app on an older version reads them as no reason, as before, so routers may send them
  at once.
- `errors::AuthRequiredDetail` reads why `auth_required` was refused: a condition of the login, or
  keys that the vault withholds. The plain refusal with `{}` stays and reads as `None`.
- `route.account_for` takes `card: "never"` (`AccountCard`, `AccountForRequest::with_card`), so
  that a spending limit files no card about a question that nobody waits for. Any other value is
  refused naming `card`. It isn't compared when an `admission_id` is repeated. **Routers first:** a
  router reads it and then declares `account_for_card`
  (`capabilities::ACCOUNT_FOR_CARD`); a router without the group refuses the member by name.
  Runners send it for side questions, classifications, extractions and one-off calls, never for a
  turn of an agent or a worker.
- New group `select_media_preferred` (`capabilities::SELECT_MEDIA_PREFERRED`, needs `select_media`):
  a media provider lists engines on this computer that come first, and `route.select` puts them
  before every other engine. A person's voice messages then stay on their own computer.
  `parse_engine_declarations` reads the list as `EngineDeclarations::preferred` and leaves out what
  isn't usable; `ignored_preferred` says what and why. A mistake in the list never costs the
  provider its engines.
- With the group, an engine on this computer without `bias_limit` may take a request with
  `bias: true` in three cases: it is listed as preferred, a pin or the person's ladder names it, or
  no engine with `bias_limit` is left. The last two count for a module's engine only when its slot
  has the member `preferred`, also an empty one: an older media provider refuses the words
  (`EngineDeclarations::takes_words_locally`). In every other case the engine that takes the word list still
  wins, also when it costs money. `route.select_engine` matches as before.
- **For routers:** filter with `select_engine::meets_requirements` and the new
  `SelectMediaRequest::request_without_bias`, then with every other filter, and last with
  `select_media::retain_for_bias`. Then put the entries of `preferred` first, unless a pin or a
  ladder decides or the engine's route is in a pause. Send no `price` for a module's local engine,
  and rank an unlisted one with an unknown cost. Show `ignored_preferred` on health; where
  `IgnoredReason::is_expected` is true it is a note and no fault. Then declare the group.
- **For media providers:** send `preferred` beside `engines` as soon as you like; `cortexkit-role-media`
  0.3.4 has the type and the check. **Nobody has to go first:** a router without the group ignores
  the list and ranks as before. Only routers before 0.7.9 refuse a slot with any member besides
  `engines`.
- `route.pool_block` can answer a runner, too, with the new group `pool_block_runner`
  (`capabilities::POOL_BLOCK_RUNNER`, `RoleDescribe::serves_pool_block_runner`). A runner asks
  before it writes a message into a chat's history, and can say when the quota opens again: a
  blocked answer to a runner may carry the reset and its window (`PoolBlockAnswer::reset`,
  `PoolBlockAnswer::blocked_until`). **Routers first**, then runners, and only where the group is
  declared. **For routers:** never send the reset to Agent Coordination, whose reader refuses
  unknown members.
- `route.account_status` may refuse an agent's scope with `account_not_authorized`, because an
  account's id can be an email address. Modules on their own connection and the person ask as before.
- New operation `route.account_release`, group `account_release` (module `account_release`): a
  runner whose run ends without having started has the router withdraw its spending card, free its
  place and give its budget hold back. **Routers first**, as with every operation; runners call it
  only where the group is declared.

## 0.10.11

- Contract text, §11.5: says what `default_variant` of a head choice means, and that the runner
  contract's member of the same name means something else. No code or sample changes.

## 0.10.10

- A model whose own name has a `:`, such as `example-provider/model:35b`, can stand in
  `exclude`, `prefer`, `available_routes` and a panel replacement's `exclude`, and it can
  be the pin of a search or media request. Until now each such request was refused. The
  router tells a name from a variant with the new `select::read_route_key`, because only
  it knows the models. **For routers:** call it for every entry and refuse
  `RouteKeyReading::WithVariant` with the list's own field; the shared validators no
  longer do.

## 0.10.9

- `route.head_choices` can say why a list of models is empty: the program hasn't
  sent its list yet (`list_pending`), no saved login works with it
  (`no_login_fits`), or the settings leave no model (`switched_off`).

## 0.10.8

- The contract says what `mode: "renew"` answers: the pin's own account and
  credential, or a refusal, never another account. A pause or limit recorded after
  the admission doesn't refuse it.

## 0.10.7

- Works with `cortexkit-role-media` 0.2 and 0.3, whose engine types are the same.
  A module that uses media itself should end up with one version of it: after an
  update, `cargo tree -d -i cortexkit-role-media` shows whether there are two.
  `cargo update -p cortexkit-role-media@0.3.0 --precise 0.2.3` keeps 0.2.
- A task may ask for the tool capability `output.read/v1`, a tool that opens the
  saved whole text of a cut result.

## 0.10.6

- Contract: `route.account_observe` may answer `account_selection_unavailable`
  while the router can't tell yet whether the caller may report. The caller
  keeps the report and sends it again with the same `event_id`. The refusal's
  detail may carry `retry_after_s`, a hint in seconds. The code was already
  transient, so `retry_class` doesn't change.

## 0.10.5

- Contract: while a saved reset of a usage limit is being used, `no_route`
  `concurrency_full` may carry `waiting_for: "saved_reset"`, also for an
  interactive head turn, and a continuation answers a timed hold with
  `detail.waiting_for`. Callers wait and ask again as for a full place. A
  reading taken after the refusal that shows the window at most half used opens
  the exhausted account again, so an offer can name the account the run is on.
- Add `errors::WAITING_FOR` and `errors::WAITING_FOR_SAVED_RESET`,
  `Refusal::with_waiting_for` and `Refusal::waiting_for`, and
  `ContinueHold::saved_reset` and `ContinueHold::waiting_for`. The readers keep
  an unknown value. `wait_until_ms` and `retry_class` are unchanged by the
  member.
- Vectors: the refusal in `refusals.json`, and the hold and an offer of the
  account the run is already on in `route-account-continue.json`.

## 0.10.4

- Add `consumer_descriptions`, an optional capability independent of
  `consumer_titles`. Consumers can declare a one-line description of 1 to
  120 Unicode scalar values. Routers serving the group return it unchanged on
  `role.describe`; dotted children do not inherit it. Adds `with_description`
  builders and `consumer-descriptions.json` vectors. Modules can publish
  declarations without first discovering router capabilities. The catalog
  parser reports full paths of unknown consumer members and unserved `priority`,
  `workload`, `title` and `description` members without applying or validating
  them. Unserved `consumer_declarations` members and `harness_capabilities`
  still refuse the declaration; request validation is unchanged.

## 0.10.3

- Add the `catalog_withdrawn` and `routing_not_ready` refusals. Both are
  temporary and name no time, so `retry_class` answers `Transient`. Routing
  chooses nothing while the model list isn't trusted, and still settles work
  it already admitted.

## 0.10.2

- Require an exact choice for `priority`, `flex` and `spot`. Only speed
  requests can step down. Keep the chosen level separate from provider usage.
- Distinguish an unsupported exact choice (`requested_tier_unavailable`)
  from a temporary account hold or an unavailable decision-bound choice.

## 0.10.1

- Add the discovery-gated `route.pool_block` wire types and strict readers
  for raw params and `RESPONSE` bytes. A no-proof answer is not permission to
  run. The provider checks the authenticated binding and the quota evidence.

## 0.10.0

- Add the optional `consumer_titles` group: a consumer declaration, including
  a dotted child, may carry its own `title`, one line of 1 to 60 Unicode scalar
  values with no control character. Titles do not inherit. Invalid titles are
  refused as `InvalidField` naming `consumers[i].title`; without the group the
  member is refused as unknown, even when null. `role.describe` consumer entries
  carry the declared `title`. Absent titles are omitted, so existing bytes are
  unchanged. Adds `declarations::is_consumer_title`, `ConsumerDeclaration::with_title`,
  `ConsumerEntry::new`, `ConsumerEntry::with_title` and the `consumer-titles.json`
  vectors.
- **Upgrading:** `ConsumerDeclaration` and `describe::ConsumerEntry` are now
  `#[non_exhaustive]`, so struct literals no longer compile. Build them with
  `ConsumerDeclaration::new(name)` and `ConsumerEntry::new(id, priced_only)`
  and their `with_*` methods. Routing advertises `consumer_titles` only once
  its reader is live; modules send `title` only after discovering it, because
  older routers refuse the whole declaration.

## 0.9.2

- Add `observe_model_retired` so a runner can report when a provider explicitly
  retires a model. A matching admission blocks the route for every account;
  a selection pinned to that route is refused with `deprecated_upstream`.

## 0.9.1

- Add the optional `media_choices` group (`route.media_choices`): request and
  answer types, a strict request parser, an answer checker, and vectors for
  listing a consumer's usable media engines and their catalog prices and facts.

## 0.9.0

- Breaking: the media dependency moves to 0.2.0, and routing re-exports its
  `Engine`, `Kind` and `LatencyClass`, so this is a new minor line. Routing accepts and validates the
  `aspect_ratios` and `audio` engine facts; neither is a selection requirement.
  Upgrade routers before providers declare either fact: older routers reject
  the whole slot when they encounter either member.

## 0.8.7

- Add `resolved_limits` for context and output limits with their sources on
  selection, account admission and continuation offers. Select answer checks
  verify the resolved limits agree with the top-level numbers.

## 0.8.6

- Account admission answers can carry a `budget_hold`. Account admission and
  continuation report `spend_limit_reached` with the shared `budget/v1` detail
  instead of a quota code.

## 0.8.5

- Recognise `ability.use/v1`, the tool-provider tag for the tool that runs the
  abilities the person turned on for this Alfonso (tool-provider 0.15.34), as
  a defined unprefixed capability name, so routing accepts it wherever it
  accepts the other defined tool capabilities. No other change.

## 0.8.4

- Contract: a quota refusal (`pin_unavailable` with `quota_exhausted`, `no_route` with `quota_or_cooldown` or `accounts_blocked`, a quota-caused `account_pool_exhausted`) may carry `detail.limit_window` naming the exhausted usage limit, display only. New `Refusal::with_limit_window` and `Refusal::limit_window`.

## 0.8.3

- Contract: reserve the consumer selector `operator_app:<app>`, which admits a select
  only on a route the daemon marked as that operator app's own (`operator-app/v1`).
  Contract text only; no API change.

## 0.8.2

- Accept `subc-protocol` 0.40 alongside the previously supported versions.

## 0.8.1

- Accepts `subc-protocol` 0.38 and 0.39 (range `>=0.34.1, <0.40`). No API change.

## 0.8.0

- Place models from runner `serves` lists instead of manifest pairs, endpoint
  requirements and provider allow-lists. Reject the deleted top-level runner
  members by name and keep independent harness-facts validation and fallback.
- Breaking, a clean cut: a 0.7.x router refuses a declaration without `pairs`,
  and 0.8.0 refuses one that still carries them. Routing and its runners move
  together.

## 0.7.41

- Treat an output limit at or above the known context window as unknown when
  reserving output for `route.budget_quote` package ceilings.

## 0.7.40

- Track llm-runner `0.9`.

## 0.7.39

- Clarify that LLM lease renewal is optional and reports, including
  `run_finished`, keep using the original admission id after renewal. Explain
  what the lease controls and distinguish it from the 30-minute idle release
  and seven-day account affinity. No wire changes.

## 0.7.38

- Add `select_harness_capabilities` and optional `harness_capabilities` on
  `route.select` requirements and every panel seat. Runners may declare
  `submit_tool`, `final_text` and `plans` beside the existing per-harness names;
  the open declaration set remains readable by older readers.
- Match the union of explicit names with `one_off` inferred from `tools: "none"`
  and `output_cap` inferred from any present `max_output_tokens`. Unknown names
  are `invalid_requirements` naming `harness_capabilities`. No
  eligible pair is `no_route` / `harness_unavailable` with `detail.missing`.
- **Upgrading:** ship this contract, then runner declarations, then routing's
  reader. Callers send the member last, only after discovering the group.

## 0.7.37

- Add optional `workload` to consumer declaration defaults and `route.select`
  demand. A request overrides the declaration, and routing settings may override
  the workload per consumer. Only the model catalog supplies effort defaults;
  absent or unknown workloads do not apply workload-specific policy.
- **Upgrading:** routing advertises `select_workload` only once its reader is
  live. Modules send `workload` only after discovering that capability. Leaving
  the member absent preserves the existing wire bytes.
- The operator approved the workload names and catalog-owned effort on 18 Nov.

## 0.7.36

- Add `account_fork_of` and optional strict `fork_of: {admission_id}` on
  `route.account_for`. Forks use the same caller's earlier admission's exact
  account and credential, bypass scoring and the subscription reserve, and
  never fall back when that account is unavailable.
- Define parent retention, indistinguishable invalid-parent refusals, conflicting
  member refusals, concurrency, affinity and admission replay semantics.
- **Upgrading:** runners send `fork_of` only to routers declaring
  `account_fork_of`. Build requests with `ForkOf::new` and `with_fork_of`.

## 0.7.35

- Add `route_fact_stream` for discovery of the whole-router route fact bus
  reader. Define publisher fallback, durable retention and body-key deduplication
  for observations and reports. No wire shape changes.

## 0.7.34

- Add readers-first `select_pin_origin` and optional `pin_origin: "user"` on
  `route.select`. Only operator-enrolled callers can mark a person's pin; the
  default enrollment is the full `reserved:prefrontal-core` principal. Other
  callers' markers are ignored without exposing enrollment.
- An honoured user pin exempts the pinned model's subscription accounts from
  the keep-free reserve, just like an agent's own model or a model pinned in
  operator settings (including consumer, project and slot pins, ladder steps,
  and matching request pins). All other selection, account and pin constraints
  remain in force.
- Keep `quota_exhausted` as the `pin_unavailable` reason for a reserve-limited
  pin, preserving existing wait behaviour. Optional informative `detail.cause`
  may identify `subscription_reserve`; readers ignore it and still key on the
  reason and quota recheck time. The existing typed detail remains unchanged.
- **Upgrading:** advertise `select_pin_origin` before sending the marker. Use
  `SelectRequest::with_pin_origin(PinOrigin::User)` beside `with_pin`; requests
  without the marker retain their wire bytes. `SelectRequest` remains
  non-exhaustive and constructor-built.

## 0.7.33

- Clarify that a quota refusal's `reset_at_ms` means when to ask again, not a
  promise that capacity returns then. It may precede, but must not exceed, the
  earliest known reset; an unknown reset is still omitted. Other timed causes
  keep their own meaning. No wire change.
- **Upgrading:** readers that displayed this refusal value as an account's reset
  time should read account status instead.

## 0.7.32

- Add `select_search` (§16.4.2), requiring `select_kind` and `select_media`:
  nonce-verified, atomic search-provider route declarations and a separate
  search request parser with optional quality demand and strict named refusals.
- Route free allowance only among adequate search routes, retaining catalog unit
  prices in the shared media answer. Search decisions use the existing attempt
  statuses, including `served_empty` for zero results.

## 0.7.31

- Add permanent, untimed `account_unservable` for account requests that retrying
  cannot fix, including disjoint candidates and unavailable bound tiers. These
  causes refuse continuation instead of holding and never start a sign-in pause.
- Add typed refusal construction and detail decoding with open reasons and
  credential-id-only diagnostic lists, sorted and capped at 64 with full counts.
  Reject malformed diagnostic detail without changing terminal refusal handling.
- **Upgrading:** routers may emit the code immediately, without a capability;
  runners already treat unknown untimed refusal codes as final.

## 0.7.30

- Accept subc-protocol 0.37.

## 0.7.29

- Add readers-first `account_head_turn` and optional `head_turn` to every
  `route.account_for` mode, including continuation. Only attested runners may
  identify an owner's daemon-stamped head scope this way. The flag exempts
  concurrency refusal only; head turns still count toward the cap. False
  serializes as absent, preserving legacy request bytes.
- Add request builders and `RoleDescribe::serves_account_head_turn` for discovery.
- **Upgrading:** routers advertise `account_head_turn` first; runners send
  `head_turn` only after discovering it.

## 0.7.28

- Contract wording only, no wire change. `select_media.price`: a matching rate
  with no quantity in the request still yields `price` with `rates` and no
  `estimated_task_usd`; `price` is omitted only when no rate matches. A
  caller-local engine takes its catalog row's grade when one exists, its
  expected job cost is a known zero, its selection carries no `price`, and the
  dollar-cap rule applies to module engines only. With no quantity in the
  request, ranking compares the matching unit rate, then (for a whole group of
  equal rates with known minimums) the minimum; an engine with no rate in that
  unit has unknown cost.

## 0.7.27

- Correct 0.7.26's `account_observe_success` wording for quota blocks: a quota
  block and its retest slot are shared by every credential on the account and
  quota pool. Credential-scoped blocks remain independent. No wire change.

## 0.7.26

- Add readers-first `account_observe_success`: served attempt outcomes on
  admissions can end only the exact block being retested, without a select
  decision. Require the admission, served account and credential; refuse known
  failure statuses and retry delays by field, and preserve unknown-status,
  unbound, newer-block and duplicate no-effect rules.
- Add `select_media`'s synthesize-only `input_characters` Unicode-scalar count.
  Per-character pricing prefers it to the byte ceiling, still an estimate until
  vendor measurement. No new group: readers advertise the requirement field and
  routers that do not read it refuse it by name.

## 0.7.25

- Resolve continuation predecessors in both select and account decisions so a
  run admitted without selection can change accounts. Account decisions must
  belong to the same admission; preserve the admission's provider, model,
  auth method, owner scope and harness across chained continuations.
- Keep the wire shape and capabilities unchanged. Document the existing
  `unknown_decision` fallback for routers that do not resolve account decisions,
  and add a checksummed select-less continuation request and answer.

## 0.7.24

- Keep ungraded media routes eligible under a stated or declared level as
  unknowns after adequate graded routes. All-ungraded catalogs and caller-local
  engines use expected cost, measured result and identity order, not `no_route`.

- Add `select_media`, requiring `select_kind`, with advertised non-llm kinds
  served through `route.select`. Reuse engine requirements, privacy and
  caller-local checks; add optional relative grade demand, video requirements
  and hard evaluation limits, and specify model pins and ladder participation.
- Keep separate media request and engine answer types, including verbatim
  catalog unit prices. Llm requests still require iq and llm answers retain
  their required members and token prices. Refuse media-only top-level members
  on the llm parser rather than ignoring them.
- Keep `route.select_engine` unchanged and accuracy-first during migration;
  media `route.select` uses demand/grade and expected job cost. Bind media
  decisions to module admission and attempt-outcome reporting.

## 0.7.23

- Define router-owned per-account concurrency caps and the timed
  `no_route` reason `concurrency_full` on selection and account admission.
  Capacity is a wait, not a failure; held conversations keep their accounts.
- Add independently gated `consumer_priority` declarations, with reader-first
  validation, worker defaults and operator overrides. Specify class ordering
  and first-refusal fairness; retain the optional `concurrency_slots` hint.
- Add `select_panel_estimate` and `estimate` request validation. Distinct
  id-free estimate answer types retain policy, capacity facts and shortfall
  evidence without weakening required ids on ordinary answers. Estimates
  create no decisions or reservations and cannot be used in decision ops.

## 0.7.22

- Contract text only: a `signed_out` fence lasts while the vault lists the
  credential as unusable. If the vault never reports it unusable, the router
  may bound the fence and probe the credential once. The reporting run is never
  offered that credential again.
- Clarify §16.3: `decision_harness` MUST name a declared program when the
  selected runner declares harnesses, and MUST omit `runner.harness` when it
  declares none. Never substitute a module id or other invented program.
- Add `check_answer_serving_with_harnesses`, taking the selected runner's
  declared list to require a program under `decision_harness`, reject invented
  names and check membership. Keep `check_answer_serving` for one release
  without changing its signature, avoiding a source break for callers. It now
  explicitly leaves harness validation to the new function rather than
  assuming every runner declares a program; request and price checks remain.

## 0.7.21

- Pin `caller_runner` resolution to an attested catalog runner caller, or
  otherwise the request's singleton catalog-runner filter. Refuse unresolved
  placement with non-timed `no_route {reason: "caller_runner_unresolved"}`;
  never infer a runner from a non-runner caller's principal. Placement only
  narrows admitted consumer work within settings, not selection authority.

## 0.7.20

- Clarify that gateway routes keep the gateway provider id and borrow catalog
  rows through the vault credential's immutable `serves`. Provider allow-lists
  compare the borrowed row's provider. A provider without catalog rows remains
  unresolved when its active gateway credentials name zero or multiple served
  providers; other auth methods do not enable gateway borrowing.

- Add `account_continue_signed_out`, requiring `account_continue`, so a runner
  can move a run paused on definite sign-in evidence to a compatible account.
  Parse `signed_out` only with the capability, forbid quota-only evidence
  members, and keep it distinct in same-question comparisons. Public field
  types and legacy requests/replies are unchanged; credit walls still do not
  trigger continuation.
- Pin credential exclusion until the vault reports it usable again, fresh
  admission eligibility, and sign-in-specific hold/refuse behavior. Add parser
  coverage and a shared signed-out continuation vector.

## 0.7.19

- Pin gateway `explicit_providers` matching to the provider whose catalog rows
  the credential serves, runner-wide and per harness. Naming the gateway's
  credential provider id admits no extra routes; other auth methods continue
  to compare the credential's own provider. No wire shape or capability changes.

## 0.7.18

- Add independently discovered consumer declarations, per-harness facts,
  harness-bound decisions, workload kinds, eligible route subsets, select
  value estimates and provider attempt outcomes. Existing members retain
  their types; omitted additions preserve legacy body and fingerprint bytes.
- Add constructors, builders and capability-aware validators, including a
  declaration-default resolver that preserves an explicit zero iq. Pin module
  roots, attested selectors, narrowing placement and dotted inheritance.
- Share the exclusion-spec validator/matcher and existing ladder pin parser.
  Prices use JSON numbers and verbatim cache-write lifetime maps; callers
  settle usage with list or already-divided subscription-equivalent rates.
  Unknown attempt statuses count nothing; rejected requests never penalize routes.
- Treat a throttled attempt's `retry_after_ms` as optional provider evidence:
  absent means unknown and routing chooses backoff, never an invented wait.
  Other statuses and malformed supplied durations remain invalid.
- Readers first: declarations are not sent until the router's live reader
  advertises the corresponding group. Add checksummed samples for every group.

## 0.7.17

- Add capability-gated `warm_credential` to `route.account_for` admissions,
  with a builder and public credential-id validation. A fresh conversation
  can keep its last-used eligible credential; affinity, pins, holds, reserves,
  hard filters and quota checks still take precedence. Ignored hints record
  their rejection rather than causing a refusal.
- Include present hints in admission idempotency while preserving omitted
  request bytes and fingerprints. Runners send the hint only to routers
  declaring `account_warm_credential`; older routers refuse the unknown member.

## 0.7.16

- Accept `subc-protocol` 0.34.1 through 0.36.x, so a module on the 0.36 line
  links one copy; no API or behaviour change.

## 0.7.15

- Add `gateway` as the fifth shared authentication spelling. One vault
  credential supplies the endpoint and gateway credential; the gateway keeps
  the upstream provider key. Gateway pairs normally do not require catalog
  `wire.api`. The vault and runner permit HTTPS, or HTTP only to loopback.
- Readers first for meaning: adopt routing 0.7.15 and gateway credential matching
  before a runner declares a `gateway` pair. Older parsers keep the declaration:
  `RunnerPair.auth_method` is a string and `validate_runner` checks token shape
  only (`src/declarations.rs`). Exact matching can already select a credential
  reported as `gateway`, but not one reported with another or no method;
  decoding alone does not derive `gateway` from an `llm-gateway` credential.
  Validation remains open-token and this release is non-breaking.

## 0.7.14

- Add optional per-pair `requires_wire_api`: a pair's value wins over the
  runner-level value, which still defaults to false. Apply the effective value
  to select, panels, head choices and the `runner_requires_wire_api` explanation.
  Harness limits only narrow pairs; a requirement written there has no effect.
- Readers first: a 0.7.13 or older reader refuses a pair carrying
  `requires_wire_api` and drops the whole runner declaration. No runner declares
  the member on a pair until routing runs 0.7.14 live.

## 0.7.13

- Add runner-level `requires_wire_api`, defaulting to false, with a builder,
  getter and `admits_row` helper. Routing must exclude rows without a served
  `wire.api` at pair matching for select, panels and head choices when true.
  Non-boolean, non-null values refuse the declaration by field path.
- Readers first: runners declare the member only after routers run 0.7.13;
  older parsers refuse unknown members and drop the runner.
- Clarify that account quota and credit walls go through
  `route.account_observe`, not `route.report`, which has no `limit_window`.

## 0.7.12

- `parse_engine_declarations` keys `duplicate_engine` by `(kind, provider, model)`,
  matching `cortexkit-role-media` 0.1.4: one media provider may declare the same
  kind and model served through two providers (a vendor and a gateway). A
  repeated full identity is still refused. Requires media 0.1.4.
- Readers first: a router before 0.7.12 refuses such a declaration as a whole,
  so a media provider must not declare a shared `(kind, model)` until its router
  runs 0.7.12.

## 0.7.11

- Add narrow-only per-harness pairs and provider allow-lists. Keep the member
  raw with typed accessors; invalid restrictions warn and fall back to
  runner-level values for every harness without discarding the declaration.
- Add optional `harness` to head choices; selection resolves the session
  harness before applying restrictions. Omitted head-choice harness keeps
  the runner-level union.
- Deploy readers first: routing must run 0.7.11 or later before runners
  declare `harness_limits`. Parsers in 0.7.10 and earlier reject the unknown
  member and discard the whole runner declaration.

## 0.7.10

- Define observation `limit_window: "credit"` for a subscription account's
  spending or credit wall on a still-valid credential: a non-quota fence for at most
  one hour, then one probe, never lifted by quota readings. Deploy readers
  before runners send it.
- Keep observation reset evidence optional and continuation quota-only.
  Pin credit observations without reset fields with unit coverage and a vector.

## 0.7.9

- Read only `engines` from the `media-provider/v1` catalog slot and ignore
  every other member. A provider can carry describe's group facts in that
  slot without its engines being dropped. `engines` stays required, and each
  engine is still validated strictly.
- Contract: the media slot is an object whose required `engines` member lists
  the engines; readers use `engines` and ignore any other member.

## 0.7.8

- Type panel shortfall evidence, candidate rejection reasons, optional reset
  times, and package-fit calculations without changing the existing JSON detail
  slot. Keep unknown evidence fields and reason strings forward-compatible,
  including prose package detail from older providers.
- Add optional replacement detail only for unseated causes; reject seated
  replacements carrying detail. Publish typed, legacy-prose, and replacement
  evidence vectors.

## 0.7.7

- Add opt-in `engine_reports` and `engine_evals`, requiring `select_engine`,
  for attested engine owners to report job speed and reference-set accuracy.
  Pin score validation, comparison-set selection, exact model identity, and
  metric defaults and overrides; speed never ranks engines.
- Clarify that account admission state is an open string for logging, not an
  authorization or success discriminator.

## 0.7.6

- Add the pure `refusals::retry_class` helper and non-exhaustive `RetryClass`.
  Share the timed-code logic with `Refusal::wait_until_ms`: every timed
  refusal is `RetryAt`, including `no_route` and `account_pool_exhausted`.
  Untimed account selection unavailability is transient; other untimed
  refusals, including unknown codes and malformed timestamps, are permanent.

## 0.7.5

- Recognise `call.yield/v1`, the tool-provider tag for a tool that can hand
  back a waiting call (tool-provider 0.15.3), as a defined unprefixed
  capability name, so routing accepts it wherever it accepts the other
  defined tool capabilities. No other change.

## 0.7.4

- Add optional `route.select` requirements `questions`, `input_tokens` and
  `max_cost_usd`, advertised individually through `requirement_fields` and
  usable by any consumer. Question limits and estimated input-price caps
  constrain eligibility; a cap excludes unstated prices and requires a
  positive token estimate. Without a cap, zero means no estimate.
- Keep unknown requirements flattened for refusal by name, and keep legacy
  describe replies valid without the new requirement members.
- Clarify that `context_window` is the largest single request, image
  modalities cover images, non-iq-ranked consumers send required `iq: 0`,
  and a pin without fallback chooses only an account for that model.

## 0.7.3

- Add the opt-in `select_engine` group, media engine declarations, strict
  selection requests and answers, and media matching helpers. Pin selection's
  filters, ranking, decision ownership and attested media-provider admissions.
- Add `no_engine` and its failed-filter detail and refusal vector.

- Contract text: §3 says which scope a module selects under when it selects
  for someone else's work. It's the scope of the session or run that will
  spend the decision, created first when it doesn't exist yet, or a scope
  made for that one operation where no session or run will exist. The old
  wording, "the project's scope for work on a project", could be read as
  asking for a scope that names only a project, which isn't a work scope.
  No wire change.

## 0.7.2

- Add `observe_credential_refused` (requires `observe_backoff`) and the
  `credential_refused` wall kind for credential-wide provider refusals, with
  admission or credential binding, no caller retry time, and both authorization
  arms. Undeclared kinds stay advisory. Describe checks name a missing prerequisite
  with `DescribeProblem::MissingCapabilityDependency { group, requires }`.
  Pin runner reporting to structured provider errors before admission release;
  document bounded re-probes without treating credit as a resettable limit.

- Contract §5.4: `hold_when_reset_within` no longer has a 900-second default.
  Unset, a blocked entry is held whenever its known reset fits within the
  hold limit, `min(max_hold, hold_wait_max_s)`; an operator may still set it
  to hold only nearer resets. `max_hold` is a per-provider safety ceiling
  whose default each router documents; the contract fixes no number.
  §5.1: a runner that knows when its prompt cache expires sends at most the
  time left until then as `hold_wait_max_s`, and `0` with no accepted
  response on that account. An omitted `hold_wait_max_s` on
  `route.account_for` still defaults to 900 seconds. Text only; no API
  change.
- Contract §9.1: `route.account_for`'s `provider` and `model` are the route
  as routing names it, which for a select answer is exactly its `route`, so a
  key-pool call names routing's pool owner, not the vendor in
  `runner.model`. The old wording, "the call about to be made", left that
  open. Text only; no API change.

## 0.7.1

- Add optional run-attributed report usage with `report_usage_run_id`, preserving
  the first report for each decision/run pair without changing legacy reports.
  Among a decision's reports that carry usage, either all carry a run id or
  none do; mixing them is `report_conflict`. Outcome-only reports without
  usage never conflict with run-attributed ones.
- Add optional pin-only and billing metadata to head choices.
- Add the `consumer_models` read for consumer-specific stored scores, exclusions
  and billing, with strict requests, answer checks and shipped vectors.
- Fix: a select without `service_tier` sets no cap, so a tier chosen by the
  router's tier settings passes `select::check_answer` and the panel checks.
  0.7.0 treated the absence as standard and refused a settings-chosen `fast`.
  A requested tier still caps the answer, unknown tiers stay refused, and
  `route.account_for` without a tier still means standard.

- Contract text only (§8): a decision owner's report `usage`, when sent, is
  the only per-decision token and timing total, so token profiles are built
  from it, and a decision without it is unrecorded, not zero. Token totals
  never establish exhaustion or resets. Runners' live step hints may feed a
  router's own statistics where a missed hint only lowers precision, but
  never replace report usage.

## 0.7.0

- Breaking: `route.account_observe`'s `upstream_origin` and
  `resets_at_source` are now closed enums, `observe::UpstreamOrigin` and
  `observe::ResetsAtSource`, and the parser refuses a value outside the enum as
  `invalid_request` naming the member. Before 0.7.0 this crate decoded any
  string there while routers acted on a fixed set of values the contract
  never listed, and the published samples sent a URL as the origin. The contract now gives each value's meaning and how a router
  uses it, and the samples use real values. New helpers:
  `UpstreamOrigin::is_genuine` and `ResetsAtSource::is_stated_reset`.
- Breaking: a report's `eligibility.scope` is now a closed enum. A scope the
  contract doesn't name is `invalid_request {field: "eligibility"}`, where
  0.6.0 kept it as a string the contract gave no meaning.
- With `report_outcomes`, a report may carry `refusal_class`
  (`report::RefusalClass`): `credential_refused` or `request_too_large`,
  mapped by the runner from its provider's wording, so routers act on a
  typed member instead of matching vendor text in `runner_code`.
- Breaking: `ContinueRequest.mode` is now `account_continue::ContinueMode`, a
  one-value closed enum. The wire is unchanged: any mode other than
  `continue` was already refused as `invalid_request {field: "mode"}`.
- The contract no longer mentions a "used-account report": an observation's
  `pool` names the pool it is about, and no observation kind of that name
  exists.
- Register the five optional operations and all eleven new groups. Reject
  operation/group mismatches with a named `DescribeProblem` while retaining the
  required-operation baseline and 0.6.0 describe compatibility.
- Publish operation tables, settings and runner-owned pooled-account rules,
  and one vector file per new group with compiled-in bytes and checksums.

- Add panel selection and replacement wire types, strict request parsers,
  per-seat request derivation and caller-held replacement history. Pure panel
  checks enforce slot policy, temperatures, diversity, fresh routes and decision
  ids, window floors and package ceilings using `budget::quote`.
- Add budget-quote, explain, account-status and head-choices wire types and
  pure answer checks. Share saturating package/output-limit arithmetic in
  `budget::quote`, using retained selection capacities and deterministic
  limiting-seat ties. Preserve unknown budget statuses/reasons, explanation
  reason codes and account-limit states as strings.
- Add group-gated select members `pin_slot`, `available_routes`,
  `prefer_prompt_cache` and `settings`, plus a `project_settings` answer result
  that retains unknown strings. Enforce route-list membership, project-settings
  presence and pin outcomes for slots while preserving legacy bytes when
  additions are absent.
- Add `SelectSettings::check_project_stamp` for routers to reject a settings
  project id different from the route's trusted project stamp.
- Add `report_outcomes` decoding for `contract_error`, `session_error`,
  `interrupted` and `launch_failed`, with a shared availability/affinity effect
  matrix. Without the group, these outcomes keep their legacy failure effect.
- Add `observe_backoff` parsing for account-local `transient_backoff` evidence
  and optional `decision_id`, `retry_at_ms` and verbatim `provider_code`.
  Undeclared members are refused by name; absent members preserve old bytes.
- Add `ObserveArm` and `check_observe_authorization`: decision owners may send
  `account_limit_exhausted` or `transient_backoff` only on an admission carrying
  their decision. Authorized runners may still release the account pin when
  `account_continue` switches reporting to an offer's decision id.

## 0.6.0

- Rust API break: `AccountForAnswer` and `AccountPin` are now
  non-exhaustive. Construct both types with `new` instead of struct literals
  so future optional fields can be additive. `with_service_tier_chosen` is
  available on `AccountForAnswer` only.

- Extend `route.account_for` under `service_tier` with optional request
  `service_tier` and answer `service_tier_chosen`, using selection's existing
  plan eligibility and ordered fallback. Legacy requests and replies are
  unchanged when these members are absent.
- A decision-bound account answer records the decision's non-standard chosen
  tier even when the request does not repeat `service_tier`.

## 0.5.7

- Add the opt-in `account_continue` group for switching a run durably paused
  on an account limit to a compatible account. Separate request and tagged
  offer, hold and refuse reply types preserve the legacy account API.
- Pin continuation eligibility, reservation retries, expiry and refusal rules,
  with shared wire samples and validation of limit evidence.
- Refuse changed parsed questions under a reused selection id without replacing
  the first answer. Clarify later switches, reservation use through reports,
  scope equality and pause-local refusals; include a second-switch sample.

## 0.5.6

- Requires subc-protocol 0.34 and tool-provider 0.14 for development checks
  only; no API or wire change.

## 0.5.5

- Add the service-tier capability group, plan-eligible selection with ordered
  fallback, and the chosen level on tier-aware decisions.
- Accept applied and served tier metadata in strict report usage. Callers send
  these new members only after discovery declares the group, protecting older
  readers. All other unknown usage members remain refused.
  A reported wire is a runner discovery entry with `served: "reported"`, permitting
  metadata only when that response states it (runner CONTRACT §9.3.2). Prefer a
  provider-stated served tier, with price unconfirmed if its tier or rate is
  unrecognised. Without served, applied is only an unconfirmed estimate, defaulting
  to standard when absent. Keep unfamiliar strings; never invent a rate.
- Keep a local request-level enum with dev-only drift checks against runner
  0.7.36. Record tier strings preserve unknown levels; retain old absent-field bytes.
- The answer checker is stricter than record decoding: `AnswerProblem::ServiceTier`
  also rejects an unrecognised chosen tier, besides missing choices or upgrades.

## 0.5.4

- Give runner pair values one shared spelling each (CONTRACT §1.2), so a
  runner's declared pairs can be matched against the catalog's routes and
  the vault's credentials. Seven `wire_api` tokens
  name wire formats (`anthropic.messages`, `openai.responses`,
  `openai.chat_completions`, `openai.chatgpt_responses`,
  `google.generate_content`, `google.code_assist`, `aws.bedrock_converse`),
  and four `auth_method` tokens are the vault's own credential kinds
  (`apikey`, `oauth`, `chatgpt`, `antigravity`). The model catalog serves a
  route's `wire_api` as a per-route `wire.family` fact; a route without it
  matches no runner pair. The provider is never part of an `auth_method`. Validation is
  unchanged: any token of the right shape still decodes. Add
  `spellings::WIRE_APIS` and `spellings::AUTH_METHODS`, with a test that keeps
  them equal to the contract's tables.

## 0.5.3

- Add optional `SelectRequest::task_ref` and `with_task_ref` for decision
  attribution and per-task cost profiles. The opaque reference is 1–128 bytes,
  each printable ASCII `0x21`–`0x7E` (no spaces, controls or non-ASCII).
  Callers send it only to a provider declaring the new `select_task_ref`
  group (`capabilities::SELECT_TASK_REF`); invalid values and use without
  the group are `invalid_request` naming `task_ref`. It never affects selection:
  the same select without it answers exactly the same route. It is stored and
  retained with the decision, never returned in answers or to other callers;
  reports already name their decision. Omitted requests keep their wire bytes,
  and `correlation_id` remains log-only. Add request/refusal vectors and checksums.

## 0.5.2

- Declare `account_selection_disabled` for `route.account_for`: account
  selection is off on the router, module-wide rather than per provider or
  per pool, so the caller uses its own credential. The refusal is untimed
  (no `reset_at_ms`), not exhaustion or a hold, and must not cause a retry
  against another provider. Add the `RefusalCode::AccountSelectionDisabled`
  variant, a refusal vector and checksum, and coverage that it is a known
  code and never timed, even if a peer sends timing fields.

## 0.5.1

- Add the optional `select_exclude_providers` group: `exclude_providers`
  lists provider ids, each the provider part of a route key, and no answer
  names a route from a listed provider. `check_answer` refuses one that does
  (`AnswerProblem::ExcludedProvider`). When every adequate route is from a
  listed provider the select is the same `no_route` an `exclude` listing
  those routes gets, and a pin on a listed provider is `pin_unavailable`
  reason `excluded`. Entries use the route-key provider validator (new
  `select::is_provider_id`, which `is_route_key` now uses) and the list rules
  of `exclude`: no length limit, repeats not refused. A bad entry, and the
  member sent to a provider without the group, are `invalid_request` naming
  `exclude_providers`. `exclude` keeps its meaning. Build with
  `SelectRequest::with_exclude_providers`; read with `excludes_provider`.
  New vector file `route-select-exclude-providers.json`, pinned in
  `SHA256SUMS`. Additive: `SelectRequest` and `AnswerProblem` were already
  `#[non_exhaustive]`.

## 0.5.0

- Add `pin_fallback: "route"` beside a pin: when the pin cannot be served
  the provider routes normally instead of refusing `pin_unavailable`. The
  answer carries `pin_outcome: "pinned" | "fell_back"` whenever the
  request pinned, and on `fell_back` its `detail` carries `pin_reason` naming
  the pin refusal's reason. Any other `pin_fallback` value, or a fallback
  without a pin, is `invalid_request` naming the field. Without the field
  pins still refuse and a second select for the same work stays forbidden.
- Add a fenced reset on `route.report`: a report with `outcome: failed` and
  a future `reset_at_ms` fences only that decision's route on that decision's
  account until the reset. A reset further than 24 hours away is capped at
  24 hours; a reset already in the past is recorded as a failure with no
  fence. Only the decision's own consumer may report, as before.
- Say that `account_observe {kind: run_finished}` releases the runner's
  account pin, with `lease_valid_until_ms` only the backstop.
- Add the optional `select_prefer` group: `prefer` lists up to 16 route keys
  with no duplicates, each `provider/model`. Among the routes the provider
  would already answer it answers a listed adequate one in list order, never
  admitting a route the request would not otherwise get. A provider without
  the group refuses `prefer` by name. `role.describe` lists it in
  `capabilities` like the other groups.
- Replace the report `usage` with token counts and timing that match the
  runner's usage names: `input_tokens`, `cached_input_tokens`,
  `cache_write_tokens`, `output_tokens`, `reasoning_tokens`, `duration_ms`
  and `first_token_ms`, plus the existing `cost_usd` claim. Input never
  includes cache reads or writes. Every count is a non-negative integer up
  to 2^53-1; `cost_usd` stays an optional non-negative finite number, the
  caller's own claim the provider may ignore. Unknown members are refused,
  and `usage` is part of the report body for idempotency.
- Breaking Rust minor: `SelectAnswer` and `Usage` were exhaustive and are now
  `#[non_exhaustive]`. Build answers with `SelectAnswer::new` and its
  `with_*` setters, and usage with `Usage::new` and its `with_*` setters
  (including `with_cost_usd`). New vectors and checksums cover the new members
  and the new prefer file.

## 0.4.3

- Contract text only, with no code change: §9.1 defines when the parent
  conversation is on an account, for the parent-account preference. It is
  on the account its conversation key's latest `admit`, `renew` or
  `reassign` answered, whether or not the call has started, until the pin
  lapses (`admission_valid_until_ms` if never started,
  `lease_valid_until_ms` once started).

## 0.4.2

- Contract text only, with no code change: operator configuration may name
  an owner for a consumer name found only in configuration. With an owner,
  the two ownership arms of §1.1 apply to it, and every other caller is
  refused `consumer_not_owned`. With no owner, the name stays usable by any
  caller, as before. A verified declaration still decides ownership.

## 0.4.1

- Add optional runner-wide `harnesses` (1–16 unique pair-grammar tokens),
  `default_harness` (must be listed), and `starts_sessions` (defaults true,
  omitted when true). Add builders and getters without making the declaration
  exhaustive. Existing slots keep their exact 0.4.0 bytes; field-path refusals
  and unknown-member rejection remain all-or-nothing.
- Add `select_harness`: a caller may request a program, not a wire/auth pair.
  Match only a runner listing it and echo it; no hosting runner is `no_route`
  reason `harness_unavailable`, naming the requested program in the message.
  Without a request use the declared default, else singleton, else omit the
  answer's harness without filtering candidates. Non-starting runners never
  answer select; all other operations retain their rules.
- Add declaration and select vectors with refreshed checksums. Rollout is
  readers first: 0.4.0 providers refuse these declaration members, so runners
  wait until their provider serves 0.4.1. Callers send `harness` only when the
  group is declared; other providers refuse it by name.

## 0.4.0

- Add optional catalog `runner` declarations: unique open-set wire API/auth
  pairs, the promise to call `route.account_for` and use its answer,
  validated tool capability names, and optional standing provider limits.
  Pair, capability and provider lists are bounded at 64 entries; pairs and
  explicit provider lists must be non-empty. Unknown members and malformed
  values refuse the whole slot with a field path. Tool capability validation
  stays local so role crates remain independent at runtime. Development-only
  tests check that accepted names and grammar stay aligned with the
  tool-provider role.
- Make `consumers` optional (empty when omitted), allowing pure runner slots.
  Keep the `ConsumerDeclarations` name and its `consumers` vector, but make
  it non-exhaustive: use `new`, `with_consumers` and `with_runner` instead
  of struct literals. This is a breaking Rust minor. Runner declaration
  types are also non-exhaustive. Legacy consumers-only slots, including an
  explicit empty list, keep their bytes; absent optional members are omitted,
  and `standing_limits: {}` retains its empty object.
- Pin readers-first rollout: runner modules must not declare `runner` until
  the routing provider adopts 0.4.0. A 0.3.x provider rejects the whole slot.

## 0.3.1

- Contract text only: in the hold rules (5.4), a per-token account counts among an entry's accounts only where the provider's account policy allows falling back to one. No code or wire change.

## 0.3.0

- Add the optional `select_hold_control` group. `role.describe` gains
  `capabilities`, the optional groups a provider serves (left out when
  empty). A provider declaring the group reads two new optional `route.select`
  members: `hold_ok` (default `true`) and `hold_wait_max_s`, the caller's own
  cap on a hold (`0` means no hold). Both are valid together: the fallback a
  `hold_ok: false` request can take may still hold, and the cap applies to
  it. A provider without the group refuses either member as
  `invalid_request {field}`, `hold_ok` first. A caller sends them only to a
  provider declaring the group. `parse_select_request_serving` takes the
  declared groups; `parse_select_request` declares none.
- Pin how a provider declaring the group decides a ladder entry whose
  eligible accounts are all blocked (contract section 5.4). Select never
  waits: it answers the entry, so the runner holds at `route.account_for`, or
  it moves to the next entry. The checks run in order: `hold_ok: false`, an
  unknown reset or one beyond the operator's `hold_when_reset_within`, then a
  wait beyond the hold limit (the smaller of `max_hold` and the request's
  cap). With `hold_ok: false` and no entry usable now, the provider answers
  the entry whose reset is soonest within the limit. When none is within the
  limit, it refuses `no_route` with the new reason `accounts_blocked` and the
  earliest known reset. A demand-routed consumer skips a blocked model. The
  decision records the caller's cap, and `route.account_for` naming it holds
  only within the smallest of `max_hold`, that cap and its own.
- Add optional `runner.harness` to the select answer: the harness the
  runner hosts the route on, filled only from the runner's own declaration.
  A caller never binds a runner session on an answer without it.
- Breaking Rust minor: `SelectRequest`, `RoleDescribe` and `RunnerRef` are
  now `#[non_exhaustive]`. Build them with `SelectRequest::new`,
  `RoleDescribe::new` and `RunnerRef::new` and their `with_*` setters;
  every optional select member now has a setter. Absent members are left
  out, so earlier requests, answers and describes serialize byte for byte as
  before. The original vectors are unchanged. `route-select-hold-control.json`
  is new, with its `SHA256SUMS` line.
## 0.2.0

- Add optional `parent_conversation_key` and quota `pool` to account
  allocation, `pool` to flat readings and used-account observations, and
  `pool`, `eligibility` and `request_input_tokens` to outcome reports.
- Pin parent preference/fallback, opaque pool grammar and unseen-pool
  acceptance, disabled-window omission, eligibility without exhaustion or
  holds, size-class fencing, and provider-first rollout. Eligibility with
  an exhaustion code or reset time is `invalid_request {field: "eligibility"}`.
  Eligibility scope follows the existing open-string enum convention.
- Breaking Rust minor: the three extended request structs were exhaustive in
  0.1.1. `AccountForRequest`, `AccountObserveRequest` and `ReportRequest` are
  now `#[non_exhaustive]` so future optional fields can be additive. Build
  requests with constructors and `with_*` setters; every optional member has
  a setter. Absent members preserve the original bytes;
  original vectors are unchanged, with new vectors and checksum pins alongside.

## 0.1.1

- Add catalog `ConsumerDeclarations`, optional defaults using selection
  demand types except `iq`, a typed all-or-nothing validator, `ROLE_DECLARATIONS_KEY`,
  and pinned declaration vectors including a byte-exact round trip.
- Define verified catalog ownership, conflict health reporting, admission
  by either attested caller or daemon-stamped scope owner, operator/request/
  declaration precedence, and rollout for configuration-only names.
- Add terminal `consumer_not_owned` and its typed detail. This is a patch:
  the refusal enum was already non-exhaustive and preserves unknown codes;
  existing request types and required `iq` validation are unchanged.
- Declarations cannot set `iq`; it is refused as an unknown member. The
  request supplies its required `iq`, with operator configuration the only
  override. Include an invalid-`iq` declaration vector.

## 0.1.0

- First release of the `routing/v1` wire contract: `role.describe`,
  `route.select`, `route.report`, `route.account_for` and
  `route.account_observe`, with request validators, refusal codes and their
  details, the `{"result": <answer>}` reply envelope, `CONTRACT.md`, and the
  `routing-v1` vectors behind the `test-vectors` feature.
