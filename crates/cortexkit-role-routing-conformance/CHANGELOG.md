# Changelog

## 0.12.51

- For `cortexkit-role-routing` 0.10.43 (contract text only).

## 0.12.50

- For `cortexkit-role-routing` 0.10.42 (contract text only).

## 0.12.49

- For `cortexkit-role-routing` 0.10.41: the first-step cases use a route that names `account-final-on-resume/v1`, and `account_first_step_price` wants `strict_placement` on the question.

## 0.12.48

- Check the price of a run's first step against the budget question, including what happens on repeat, when the owner can approve the run, and when the question instead covers the whole run or has no price.

## 0.12.47

- For `cortexkit-role-routing` 0.10.39. New: `key_search_raised_second`. Both keys are refused, the limit of the second one is raised, and the same `admission_id` gets it.

## 0.12.46

- For `cortexkit-role-routing` 0.10.38: the spending checks accept `causes` in the detail of `spend_check_unavailable`, and nothing else.

## 0.12.45

- For `cortexkit-role-routing` 0.10.37. `select_media_video` expects a silent video from an engine that can make sound. New: `select_media_image` and `select_media_unmet`. The first needs a router that lists the kind `image`.

## 0.12.44

- `key_search_provisional` moves the conversation to a third key by naming it as the only candidate of the reassignment. Before, it expected any reassignment to leave a key that still works, which the contract doesn't ask for.

## 0.12.43

- `key_search_provisional` no longer expects that a renewal makes a new pin generation. A reassignment comes in between now, and its pin has to stay. In a second conversation the old key is only renewed, and the granted key has to take over.

## 0.12.42

- For `cortexkit-role-routing` 0.10.35. The cases are the same.

## 0.12.41

- For `cortexkit-role-routing` 0.10.34. The cases are the same.

## 0.12.40

- `pinnable_models_select_agreement` accepts a countdown (`causes[].values.delay`, `retry_after_ms`, `retry_after_s`) that went on between the two calls, by at most the time that passed. Everything else has to be equal, as before.

## 0.12.39

- Uses `cortexkit-role-routing` 0.10.33. No change in the cases.

## 0.12.38

- Follow `cortexkit-role-routing` 0.10.32. Check the optional `pinnable_models`
  read for request refusals, matching, pagination, agreement with select, and
  observable side effects. Existing subject hooks suffice.

## 0.12.37

- Follows `cortexkit-role-routing` 0.10.31. The checks are unchanged.

## 0.12.36

- Follows `cortexkit-role-routing` 0.10.30. The checks are unchanged.

## 0.12.35

- **For routers:** `select_search_key_reports` checks that a report about one refused or used-up key leaves the search route selectable.

## 0.12.34

- **For routers:** use the exact `cortexkit-role-routing` 0.10.28 contract. Connect the budget fixture to check strict-placement key searches, card limits, restart replay and provisional admission. Declare `cost_nothing_extra` to check restricted selections, admissions, renewals, continuations and panels.

## 0.12.33

- Uses contract 0.10.27. The cases are unchanged.

## 0.12.32

- Check that `account_continue_billing` moves a run off an empty API key without
  changing its route or offering previously refused keys to the same run. Add
  API-key fixture coverage, including optional credit restoration and a budget
  fixture that can deny or leave a spending check unanswered for the next key.

## 0.12.31

- Follows routing 0.10.26.

## 0.12.30

- Takes `cortexkit-role-routing` 0.10.25 and checks `pool_reset` on quota refusals and continuation holds without changing when callers recheck.

## 0.12.29

- Takes `cortexkit-role-routing` 0.10.24. The checks are the same.

## 0.12.28

- Takes `cortexkit-role-routing` 0.10.23.
- The spending checks open their routes with `account-final-on-resume/v1`, too. `spend_check_only_opted_in` fails a router that refuses a route which names only `spend-check-wait/v1`.

## 0.12.27

- Takes `cortexkit-role-routing` 0.10.22. The checks are the same.

## 0.12.26

- Takes `cortexkit-role-routing` 0.10.21. The checks are the same.

## 0.12.25

- Takes `cortexkit-role-routing` 0.10.20.
- `spending_unsettled_admission` always notices a router that grants a repeated admission anew. It now also counts the questions to the budget owner; on a fast computer both grants could have the same times.

## 0.12.24

- **For routers:** the kit checks that the `spending_unsettled` refusal is opt-in, records no decision, and cannot grant a different or unchecked choice on retry.

## 0.12.23

- **For routers:** checks that `spend_check_unavailable` is opt-in and does not decide the question, using `cortexkit-role-routing` 0.10.18.

## 0.12.22

- Built with `cortexkit-role-routing` 0.10.17. Checks are unchanged.

## 0.12.21

- Takes `cortexkit-role-routing` 0.10.16. No case changes.

## 0.12.20

- Pins the contract crate `cortexkit-role-routing` to 0.10.15. The conformance cases are unchanged.

## 0.12.19

- Takes `cortexkit-role-routing` 0.10.14. No case changes.

## 0.12.18

- `select_media_preferred_malformed` also checks that a `preferred` member which can't be read,
  `null` included, counts as present: a pinned local engine of that module takes a request with
  bias. Only a module that knows the rule sends the member. **For routers:** ask
  `EngineDeclarations::takes_words_locally`, which says so already. **For adapters:** hand a
  malformed `preferred` to the router as it is. The rest of 0.12.17 is unchanged.

## 0.12.17

- Requires `cortexkit-role-routing` 0.10.13. `select_media_local_bias_named` and
  `select_media_local_bias_last` now check that an unlisted module engine without
  `bias_limit` takes bias only when the slot has `preferred`, even if empty. **For
  adapters:** preserve the difference between `"preferred": []` and an absent member in
  `configure_catalog_declarations`. Caller-local engines don't need the member.
- `pool_block_runner_no_proof` keeps the runner that asks in the catalog, without models, accounts
  and route keys. Before, it asked with a runner that the catalog didn't have, which a router has
  to refuse.
- `account_release_unstarted` and `account_release_twice` give the freed place to the turn that was
  refused before. Before, another conversation asked for it, which a router with a queue rightly
  lets wait.

## 0.12.16

- Requires `cortexkit-role-routing` 0.10.12.
- New check `head_choices_absent_program`: when the runner says that a program is absent, the
  router gives that reason before any other; without a harness only when no program can run, and
  for a word that it doesn't know none. It uses the hook `configure_runner_serves` with the new
  member `absent`, so an adapter that decodes the list needs `cortexkit-role-llm-runner` 0.10.82.
  Not applicable without that hook, and for a router that never says why a list is empty.
- New checks for routers that declare `select_media_preferred`: seven
  `select_media_preferred_*` checks that an engine which its provider puts first wins, keeps its
  place in the list, still obeys filters, pins and exclusions, steps back while its route is in a
  pause, and that a mistake in the list costs nothing else anything; `select_media_local_unlisted`
  and `select_media_local_price` for local engines, which are billed to nobody; and five
  `select_media_local_bias_*` checks for when an engine without `bias_limit` may take a request with
  bias, and that an engine with a word list otherwise still wins. **For routers:** none applies without the group. No adapter needs a
  new hook, but `cool_down` must accept the route of a media engine with `local: true`.
- New checks for routers that declare `account_release`: `account_release_unknown`,
  `account_release_unstarted`, `account_release_started` and `account_release_twice`. A router that
  also declares `account_head_turn` is checked for who gets the freed place, through the existing
  hook `configure_account_concurrency`.
- For routers that declare `pool_block_runner`: the new check `pool_block_runner_no_proof`, and
  `pool_block_unbound_callers_refused` expects a runner to be refused only without the group. A
  runner on a project's binding is always refused.

## 0.12.15

- Requires `cortexkit-role-routing` 0.10.11, whose contract text changed. No check changes.

## 0.12.14

- Pin routing 0.10.10. No check changes.

## 0.12.13

- Pin routing 0.10.9. No check changes.

## 0.12.12

- Pin routing 0.10.8. No check changes.

## 0.12.11

- Pin routing 0.10.7. No check changes.

## 0.12.10

- Pin routing 0.10.6. No check changes.

## 0.12.9

- Pin routing 0.10.5.
- `account_head_turn_runner` accepts a head turn that waits for a saved reset
  (`concurrency_full` with `waiting_for: "saved_reset"` and a future
  `reset_at_ms`). A head turn refused for full places still fails.
- New check `continue_offer_after_usage_reset`: only a reading taken after the
  refusal that shows the window at most half used may bring the exhausted
  account back into an offer. The new hook `configure_usage_reading` supplies
  the readings; its default makes the check not applicable, so adapters and
  routers without saved resets need no change.
- The other continuation checks date the refusal after their fixtures, so a
  reading a fixture supplies never counts as a later one.

## 0.12.8

- Pin routing 0.10.4 for the `consumer_descriptions` contract. The priority
  parser tests now expect `priority` to be ignored when its group is not served.
  No live conformance cases changed.

## 0.12.7

- Use role-routing 0.10.3. No case changes.

## 0.12.6

- Pin routing 0.10.2 for exact service-level checks.

## 0.12.5

- Pin routing 0.10.1. When a provider declares `pool_block`, check that an
  empty catalog returns a strict no-proof response, that malformed params
  are refused, and that unrelated, scoped and delegated callers cannot ask.

## 0.12.4

- Pin routing 0.10.0. The fake router builds `role.describe` consumer
  entries with `ConsumerEntry::new`, because the entry is now `#[non_exhaustive]`.
  No check changes.

## 0.12.3

- `model_retired_blocks_route` sends its `route.select_panel` request without
  `requirements`, which the panel schema refuses, so the check can pass against
  a router that follows routing 0.9.2. The kit now parses that body as a
  `SelectPanelRequest` before sending it.

## 0.12.2

- Pin routing 0.9.2. Check that only a runner's report matching its admission
  blocks a retired route, that replay has no effect, and that malformed reports
  name the field they refuse. These checks run only with `observe_model_retired`.

## 0.12.1

- Pin routing 0.9.1. Check that `route.media_choices` echoes its request, lists
  sorted and unique engine pairs with valid billing, and refuses unknown request
  members by name when a router declares `media_choices`.
- `budget_quote_output_placeholder` expects the placeholder output (32,000) from a
  router that declares `resolved_limits`, as CONTRACT §9.1.2 requires, and the
  catalog capacity from one that does not.

## 0.12.0

- Pin routing 0.9.0. Check that the router accepts media 0.2 engine facts,
  rejects malformed declarations atomically, and still refuses the new facts
  as selection requirements.

## 0.11.7

- Pin routing 0.8.7 (resolved context and output limits on routing answers).

## 0.11.6

- Pin routing 0.8.6 (budget holds and spend-limit refusals). No check changes.

## 0.11.5

- Pin routing 0.8.5 (the `ability.use/v1` defined tool capability). No check
  changes.

## 0.11.4

- Pins routing 0.8.4 (refusal `limit_window`); no check changes.

## 0.11.3

- Pin `cortexkit-role-routing` 0.8.3 (contract text for the reserved
  `operator_app:<app>` selector). No new check.

## 0.11.2

- Pin `cortexkit-role-routing` 0.8.2 and accept `subc-protocol` 0.40 alongside the previously supported versions.

## 0.11.1

- Accepts `subc-protocol` 0.38 and 0.39 (range `>=0.34.1, <0.40`). No API change.
- Pin routing `=0.8.1`.

## 0.11.0

- Pin routing `=0.8.0`. Check placement from runner describe lists, including
  not-ready and empty harnesses, model exceptions and login-free routes.

## 0.10.46

- Pin routing `=0.7.41` and check that budget quotes use the unknown output
  reserve when the catalog output limit equals the context window.

## 0.10.45

- Track routing `=0.7.40`.

## 0.10.44

- Pin routing `=0.7.39` for the LLM lease and admission reporting clarification.

## 0.10.43

- Pin routing `=0.7.38`. Check explicit and inferred harness-capability
  matching, unknown-name and undeclared-group refusals, and
  `harness_unavailable` diagnostics naming each pair's missing capabilities.
- Named incorrect routers verify that the new checks reject ignored explicit
  and inferred requirements, malformed diagnostics and accepted unknown names.

## 0.10.42

- Pin routing `=0.7.37`, exposing its `select_workload` capability through `wire`.

## 0.10.41

- Pin routing `=0.7.36`. Add `account_fork_of`-gated checks for exact parent
  allocation despite a better sibling, blocked-parent holds without fallback,
  indistinguishable unknown and other-principal parents, excluded members and
  non-admit modes, and conflicting admission replays.
- Named incorrect routers verify that each fork check rejects its matching
  defect.

## 0.10.40

- Pin routing `=0.7.35` and re-export its `route_fact_stream` capability.

## 0.10.39

- Pin routing `=0.7.34`. Add `select_pin_origin`-gated checks for an enrolled
  caller's reserve exemption, an unenrolled caller's ignored marker, and
  `pin_origin` refusals for a missing pin or an unknown value.
- Add a defaulted fixture hook to set reserve-limited subscription accounts
  and enrolled caller principals. Route stamps carry the callers' identities.
  Named incorrect routers verify that the kit rejects
  each missing behaviour.
- Reserve-limited pins keep reason `quota_exhausted`, echo the pin and omit
  an unknown reset. Accept absent `detail.cause` for existing routers or
  `subscription_reserve` when present; reject wrong reasons and cause values
  with named incorrect-router controls. The fixture model must not already
  qualify for an agent-own or operator-pin reserve exemption.

## 0.10.38

- Pin routing `=0.7.33`. Accept an earlier quota recheck in
  `hold_nothing_within_limit_accounts_blocked`, while rejecting times before the
  select or after the earliest known reset (with a one-second upper tolerance).
  Unknown resets must still be omitted.
- A quota refusal's `reset_at_ms` now means when to ask again, not when capacity
  is guaranteed to return. Readers that displayed it as an account's reset time
  should read account status instead.

## 0.10.37

- Fix the consumer-declaration search placement check for routers advertising
  `select_search`: declare a nonce-verified `search-provider/v1` route, send the required
  privacy policy, and validate the selected search engine. Keep legacy router
  expectations and the routing `=0.7.32` pin unchanged.

## 0.10.36

- Pin routing `=0.7.32` and add search checks for advertisement, atomic attested
  slots, strict requirements, privacy, allowance membership and kind refusal,
  quality-before-allowance ranking, catalog prices and attempt statuses.
- Add search catalog grade, unit-price and exclusion fixtures through the
  existing selection-facts hook. The strict reference router and named incorrect
  routers exercise each new check family.

## 0.10.35

- Pin routing `=0.7.31`. Check that disjoint runner candidates are refused with
  `account_unservable`, `candidates_disjoint`, and both credential-id lists and
  counts. Include a faulty router answering transient `account_selection_unavailable`
  that the kit rejects by check name.
- **Upgrading:** routers may emit `account_unservable` immediately, without a
  capability; runners already treat unknown untimed refusal codes as final.

## 0.10.34

- Accept subc-protocol 0.37.

## 0.10.33

- Pin routing `=0.7.29`. Add `account_head_turn`-gated checks for a runner's
  head-turn concurrency exemption, slot accounting and a non-runner's ignored
  flag. The non-runner is an attested media provider admitting its own remote
  engine, so account authorization is unchanged.
- Add the defaulted `RoutingSubject::configure_account_concurrency` fixture
  hook. Adapters for declaring routers install an account cap; checks fill it
  through real admissions.
- **Upgrading:** routers advertise `account_head_turn` first; runners send
  `head_turn` only after discovering it.

## 0.10.32

- Pin routing `=0.7.28`. The media price, caller-local grade and caller-local
  cost checks already expect what 0.7.28 now states.
- `select_media_price` compares a rate's numeric value, so a router writing
  `2.0` passes like one writing `2`. The reference fake now writes rates as
  floating-point numbers, as real routers do.

## 0.10.31

- Respect the advertised `select_media` kinds in the consumer-declaration search
  check, including a named-field refusal when search is not served. Use a
  distinct conversation and `admit` mode for retained media decision admission.
  Validate malformed admissions with the routing parser in the reference fake
  and add negative self-tests for permissive kind and admission handling.
  Keep the routing pin at `=0.7.27`.

## 0.10.30

- Pin routing `=0.7.27`. Correct `account_observe_success_other_credential`
  to keep quota isolation on a different account, while credit, refused
  credential and backoff blocks remain credential-scoped. Add
  `account_observe_success_quota_shared` to check the shared quota block and
  retest slot, its removal for sibling credentials, and other-account safety.
  Update the reference fake and negative self-tests for both checks.

## 0.10.29

- Pin routing `=0.7.26`. Add readers-first `account_observe_success` checks for
  exact retest-block clearing, newer and other-credential/account block safety,
  unbound and unknown no-ops, duplicate events and named-field refusals. Require
  the test-only `configure_observe_retest_block` fixture only when advertised;
  observe its effects through real account admissions.
- Check advertised synthesize `input_characters`, per-character estimate
  preference and byte fallback, unsigned values and kind-specific refusals.
  Update the reference fake and reject intentionally incorrect routers by
  every new check's name.

## 0.10.28

- Pin routing `=0.7.25`. Check continuation from a select-less admission's
  account decision, refusal of another admission's account decision, and a
  second continuation from the first offered account decision.
- Extend the fake router's account-decision resolution and reject a
  select-decisions-only implementation by each new check's name.

## 0.10.27

- Check stated/default levels with ungraded catalogs and caller-local engines:
  retain unknown grades, prefer adequate graded routes regardless of cost,
  reject below-level grades, and order unknowns by cost, measurement and identity.

- Pin routing `=0.7.24`. Add capability-gated media selection checks for
  per-kind requirement refusal, hard metric bounds, advertised kinds,
  distinct answers, caller-local pins and ladders, grade/cost demand,
  evaluation ties, video facts, unit prices and retained decision admission.
- Exercise a matching fake router and intentionally incorrect implementations
  rejected by each check's name, without loosening legacy llm answer checks.

## 0.10.26

- Pin routing `=0.7.23`. Add wire cases for the timed `concurrency_full`
  wait and priority round-trips, invalid values and reader-first validation,
  including explicit null on typed declarations.
- Cover reader-first panel estimates, id-free answer decoding with package-fit
  evidence, and continued required ids on ordinary panel answers.

## 0.10.25

- Pin routing `=0.7.22`. Extend `placement_decision_harness` to check runners
  with and without declared programs using declaration-aware validation:
  require a declared harness when available, and reject an invented harness
  when none is declared. Keep `harness_only_when_declared` unchanged: it still
  checks the runner's declared default and omission when none was declared.
- Add self-tests accepting a harness-less decision and rejecting an invented
  program by the `placement_decision_harness` check name, alongside the
  existing missing-declared-program fault.

## 0.10.24

- Correct placement runner pairs to use contract spellings and OAuth route
  facts, configured explicitly rather than relying on router defaults.
- Make the self-test router treat unknown runner-pair tokens as non-matching,
  and verify the harness-facts check rejects a router that selects a
  harness-excluded route while still honoring session-start limits.
- Use shared pair spellings in the fixture tool-capability validation test too.

## 0.10.23

- Pin routing `=0.7.21`. Drive caller-runner placement through attested caller
  principals and request `runners`, including absent, empty, ambiguous and
  non-runner refusal cases. Reject principal-derived and guessing faulty
  routers by the `placement_consumer_declarations` check name.
- Gate declared non-llm kind selection on `select_kind`; without that group,
  consumer declarations still constrain kind and the check expects `no_route`.
  Cover both capability combinations and reject a router ignoring the gate.
- Breaking kit API: remove `SelectionFacts::with_caller_runner` and its public
  `caller_runner` field. Adapters resolve placement from real route and request
  inputs instead of injecting a caller-session runner as a fixture fact.

## 0.10.22

- Correct gateway fixtures to keep catalog rows under their original providers
  and form gateway-id routes from singleton `serves`. Check distinct account
  pools, runner-wide and per-harness limits, a gateway id unrelated to its
  served provider's spelling, and unresolved empty or ambiguous `serves`.
  Keep positive controls and reject own-id, alias, spelling-derived and
  ambiguous-source faulty routers by check name.
- Breaking fixture API: the public, exhaustive `CatalogAccount` gains
  `serves: Vec<String>`; adapters constructing it with struct literals must add
  the field. Existing ordinary-account fixtures seed it from `provider`.

- Pin routing `=0.7.20`. Add `continue_signed_out` for declaring routers:
  require a compatible spare, exclude the signed-out credential from fresh
  admissions, and hold or refuse without a spare. Add the undeclared-capability
  refusal check naming `exhausted.limit_window`.
- Reject faulty fakes that offer the signed-out account, admit it fresh, offer
  it without a spare, or accept the request without declaring the capability.
  Reuse existing fixture hooks; the check cannot inspect whether an offered
  decision preserves owner-scope equality.

## 0.10.21

- Pin routing `=0.7.19`. Add `runner_gateway_explicit_providers`: runner-wide
  and per-harness allow-lists admit an Anthropic-served gateway route and
  refuse an OpenAI-served route, even when the gateway credential's provider
  id is listed. Check gateway credential admission and gateway-id-only limits.
- Update the faithful fake for gateway credentials serving other providers'
  rows; reject faulty routers that compare the credential's own provider id
  runner-wide or per harness, or treat that id as an extra allowed provider.

## 0.10.20

- Pin routing `=0.7.18`. Add seven independently gated consumer/placement
  cases, with declaring-router fixtures and an intentionally incorrect router
  control for every case. Cover inherited iq, ladders, selectors and owned
  scopes, placement, harness starts/exclusions, kinds, eligible subsets, prices
  with cache lifetimes, and attempt status decoding and retry validation.
- Check throttled reports both with and without a provider-named retry wait.
- Add the `SelectionFacts` fixture hook for kinds, catalog list rates,
  subscription value multipliers, task estimates and the caller-session runner.
  Unsupported declaring adapters fail explicitly rather than pass untested.
- Root declaration fixtures in their attested module id. Keep the old
  conflicting-owner check for baseline readers; it is inapplicable to routers
  enforcing the new disjoint module-root namespaces.

## 0.10.19

- Pin routing `=0.7.17`. Check `account_warm_credential` routers honour a
  fresh eligible hint, ignore hard-filtered and unknown credentials without
  refusal, preserve existing affinity, compare hints for admission idempotency,
  and refuse the member outside admission mode.

## 0.10.18

- Accept `subc-protocol` 0.34.1 through 0.36.x, so a module on the 0.36 line
  links one copy; no API or behaviour change. Pin routing `=0.7.16`.

## 0.10.17

- Pin routing `=0.7.15`. Add `runner_gateway_credential`: a declared
  `anthropic.messages/gateway` pair selects a gateway route without catalog
  `wire.api` and admits the seeded gateway credential/account. Test correct
  routers, routers that reject gateway pairs or return the wrong method, and
  adapters missing the fixture hooks.
- Readers first for meaning: routing adopts 0.7.15 and gateway credential
  matching before runners declare gateway pairs. Older parsers accept the token
  (`RunnerPair` and `validate_runner` in routing's `src/declarations.rs`);
  exact matching needs the credential reported as `gateway`, not another or
  absent method. Parsing does not derive a method from `llm-gateway` credentials.

## 0.10.16

- Pin routing `=0.7.14`. Extend `runner_requires_wire_api` with per-pair
  overrides in both directions and faulty routers that apply the runner-level
  value to an overriding pair, including head choices.
- Readers first: a 0.7.13 or older reader drops a runner declaration carrying
  `requires_wire_api` on a pair. Declare pair overrides only once routing runs
  0.7.14 live.

## 0.10.15

- Pin routing `=0.7.13`. Add `runner_requires_wire_api`: select and served
  head choices exclude a row without a served `wire.api` for a runner that
  requires it, then serving the endpoint makes the row selectable.
- Add optional `configure_route_wire_api`; adapters unable to set or remove
  the fact report the case as not applicable, naming the missing hook. Pair
  facts use shared wire API and authentication spellings.
- Exercise the check against correct and deliberately incorrect routers,
  including head-choice overoffers and stale endpoint availability.

## 0.10.14

- Pin `cortexkit-role-routing` `=0.7.12` (media engine identity includes the
  provider). No check changes.

## 0.10.13

- The harness-limits cases declare runner pairs with the shared spellings
  (`anthropic.messages`, `openai.responses`; `apikey`, `oauth`) instead of
  example tokens. A router that drops pairs outside `spellings::WIRE_APIS` and
  `AUTH_METHODS` was left with no usable pair, so the narrowing and fallback
  cases couldn't reach their assertions. The runner now declares all four
  combinations, so the provider case matches the subject's own catalog routes.

## 0.10.12

- `account_observe_credit_without_reset_accepted` admits
  `example-subscription/model-c`, a pair the kit's fixture catalog defines. It
  named `model-a`, which the catalog lists only under `example-provider`, so a
  router that checks the catalog refused the admission with `auth_required`
  before the credit observation was sent.

## 0.10.11

- Pin routing `=0.7.11`. Check harness-specific pair and provider narrowing
  in head choices and selection, inheritance, and whole-member fallback for
  invalid restrictions without dropping the runner.
- Add optional `configure_runner_route_facts` with constructed route facts;
  unsupported adapters skip pair checks, not provider-only checks. Exercise
  both through the kit's own in-repository test router (`tests/fake`) and reject incorrect implementations by
  check name.
- Respect head-choice admission subsets: require the excluded model in the
  runner-level baseline to prove narrowing; otherwise report the case as
  inconclusive, not passed.
- Runner declarations carrying `harness_limits` require routing 0.7.11 or
  later first; older strict parsers reject the entire runner declaration.

## 0.10.10

- Pin routing 0.7.10. Check that a credit exhaustion observation needs no
  reset evidence or retry hint, while continuation still refuses `credit`
  by `exhausted.limit_window`.
- Reject deliberately faulty routers for both checks by name.

## 0.10.9

- Pin routing 0.7.9. `select_engine_slot_malformed` now expects a slot whose
  members other than `engines` (such as describe's group facts) keep their
  engines, and still expects a slot without `engines` to be refused whole.

## 0.10.8

- Pin routing 0.7.8 and check that replacement detail accompanies only a cause,
  with a deliberately invalid seated reply rejected by
  `panel_replacement_detail_requires_cause`.
- Read the shared typed shortfall, legacy prose package cause, and replacement
  detail vectors, including rejection of a seat carrying detail.

## 0.10.7

- Pin routing 0.7.7 and check engine measurement authorization, score bounds,
  measured ranking, comparable reference sets, metric defaults and overrides,
  newest-set selection, and fresh model identities behind their describe groups.
- Recognize successful engine account admissions by their bound identifiers,
  not an unpinned state word; cover a router that logs `reserved`.

## 0.10.6

- Pin routing 0.7.6, including its shared answered-refusal retry classifier.
  No routing-provider case changes.

## 0.10.5

- Pin routing 0.7.5. No case changes.

## 0.10.4

- Pin routing 0.7.4 and add defaulted model-input facts for question limits
  and stated input prices.
- Check `questions` and `max_cost_usd` eligibility at their boundaries,
  including unstated prices under a cap, with faulty-router self-tests for
  ignored constraints. Cases are not applicable when the requirement or
  fixture hook is unavailable.

## 0.10.3

- Pin routing 0.7.3 and add group-gated `select_engine` cases for atomic
  catalog slots, every requirement, ordered filters, privacy, reachability,
  answer location/expiry, fixture-driven ranking, reports and explanations.
- Check media-provider slot authorization, decision/module/pair binding,
  expiry for new admissions and unchanged replay after expiry.
- Add default-failing `configure_engine_facts` and `advance_clock` hooks and
  the non-exhaustive `EngineFacts` fixture with constructors and builders.
- Ship `rule-map.json` for all pinned `select_engine` ids, with map coverage
  and named rejection tests for every mapped case and requirement member.

## 0.10.2

- Pin routing 0.7.2. Check `observe_credential_refused`'s describe prerequisite,
  credential-wide blocking across runners and models after an observation,
  and refusal of `retry_at_ms` on the new kind. Each check is gated on the
  group and paired with a deliberately faulty router rejected by name.

## 0.10.1

- Pin routing 0.7.1 and check run-attributed report acceptance and validation,
  consumer-model answers and unknown consumers, and head-choice billing.
- Pair the new group-gated checks with deliberately faulty routers and document
  the limits of observing usage deduplication through the public protocol.

## 0.10.0

- Pin routing 0.7.0 and check optional panels, budget quotes, explanations,
  account status, head choices, select additions and backoff observations.
- Add `CatalogModel.family` (a breaking Rust minor change),
  `configure_panel_class` and `configure_pin_slot` fixture hooks.
- Pair every new check with a deliberately faulty router and document the
  observable coverage limits.

## 0.9.0

- Pin routing 0.6.0 (including its Rust answer-construction API break) and check tier-aware `route.account_for` admission,
  ordered fallback and legacy callers without the `service_tier` group.
- Add deliberately faulty routers rejected by each new check's name.
- Check the decision's non-standard chosen tier on account answers with and
  without a repeated request tier, with faulty routers for both paths.

## 0.8.1

- Pin routing 0.5.7 and check opt-in account continuation: compatible offers,
  stable same-id retries, unknown hold times and refusal without discovery.
- Add continuation fixtures and deliberately faulty routers for each check.
- Reject changed questions under reused selection ids while preserving the
  first answer, with a named faulty-router check. Clarify group applicability,
  hold-check scope and continuation fixture hooks.

## 0.8.0

- Requires subc-protocol 0.34; breaking because `Reply::Error` contains its
  `ErrorBody`. Pins routing 0.5.6. No conformance-check changes.

## 0.7.4

- Check tier-eligible account admission, fallback order and recorded chosen
  levels, absent-as-standard selection, and acceptance of tier report usage.
- Add plan-fixture configuration and faulty routers rejected by each new
  check's name. Pin the routing contract to 0.5.5.

## 0.7.3

- Depend on routing 0.5.3. Add two checks (58 total) for `select_task_ref`:
  `task_ref_never_changes_selection` compares the route answered with and
  without a task reference from the same fresh state, and
  `invalid_task_ref_refused_by_name` requires `invalid_request` naming
  `task_ref` for malformed references. Both are not applicable by name when
  the provider does not declare the group. Faulty providers that change
  selection or accept invalid references each fail only their named check.
  Document the attribution and retention behavior the kit cannot inspect.

## 0.7.2

- Depend on routing 0.5.1. Add three checks (56 total) for the optional
  `select_exclude_providers` group: excluding the provider of the route a
  select is otherwise answered gives a route from another provider, and
  excluding every provider is refused `no_route` with the reason and
  `reset_at_ms` a select excluding every route key gets. Both are not
  applicable without the group. A third check, run only without the group,
  requires `exclude_providers` to be refused `invalid_request` naming it.
  Faulty providers that ignore `exclude_providers`, that answer an excluded
  provider when nothing else is left, and that accept the member without the
  group each fail by name. A new entry in `NARROWINGS`, the kit's list of
  where it checks less than the contract says, names what the group's checks
  leave out.

## 0.7.1

- Fix `prefer_never_admits_inadequate_route`: its request nothing meets now
  raises `context_window` above every fixture model's instead of asking
  `iq` 100, which a provider reading `iq` relative to its strongest routable
  model correctly answers. No check's expected answer depends on an absolute
  `iq` scale any longer; a test runs the whole kit against such a provider,
  and a new faulty provider that admits a preferred route only when nothing
  meets fails the check by name.

## 0.7.0

- Depend on routing 0.5.0. Breaking Rust minor for the new request and answer
  shapes (`SelectAnswer` and `Usage` are now non-exhaustive; `CatalogRunner`
  gains no new fields but the fake gains prefer control).
- Add eight checks (53 total): pin fallback routing with `pin_outcome` and
  `detail pin_reason`, a reset fence narrowed to the decision's route and
  account with past-reset and 24-hour-cap handling, prefer routing in list
  order without admitting inadequate routes, refusing `prefer` without
  `select_prefer`, and strict report usage. Prefer routing checks are not
  applicable without the group. Each is paired with a faulty provider that
  fails it by name.
- Extend `new_report_members_conflict` to cover `usage` as part of the report
  body.

## 0.6.1

- Fix the fixture's second tool capability tag: `runner-two` now reaches
  `web.search/v1`, the tag the tool-provider contract defines, not
  `search.web/v1`, which no runner can declare. A provider that loads the
  fixture through the routing contract's own declaration validator refused
  it, so `tool_capabilities_matched_by_tag` could not pass against a correct
  provider. A new test runs every tag every fixture runner reaches through
  that validator.

## 0.6.0

- Depend on routing 0.4.1. Breaking Rust minor: exhaustive `CatalogRunner`
  replaces its route-key harness map with the runner's `harnesses`,
  `default_harness` and `starts_sessions` declarations. Adapters must map
  actual hosted programs, not labels per route.
- Add four checks (45 total) for requested program membership and echo,
  default/singleton/absent answers without filtering, non-starting runners,
  and refusing a request member without `select_harness`. Update
  `harness_only_when_declared` to read declarations. Each is exercised by
  faulty providers whose failing check names are pinned in tests.
- Add invented multi-program, singleton and gateway fixtures. Roll out
  readers first: runners declare the new members only after their routing
  provider serves 0.4.1, because 0.4.0 refuses the entire declaration.
  Callers send `harness` only when the group is declared.

## 0.5.0

- Re-export routing contract 0.4.0 through `wire`, including non-exhaustive
  `ConsumerDeclarations` and optional runner matching declarations. This is
  a breaking Rust minor for users constructing declaration struct literals;
  use the declaration constructor and builders instead. The conformance
  checks and adapter hooks are unchanged.

## 0.4.0

- Depend on routing contract 0.3.0, a breaking Rust minor (`SelectRequest`,
  `RoleDescribe` and `RunnerRef` are now non-exhaustive).
- Add nine hold checks for the optional `select_hold_control` group (41
  checks total). They cover answering a blocked ladder entry within both
  limits, with `account_for` then holding, and moving on a reset beyond
  `hold_when_reset_within`, an unknown reset, or a wait beyond the caller's
  smaller cap. They also cover `hold_ok: false` moving to an entry usable
  now, or falling back to the soonest reset; `no_route` `accounts_blocked`
  with the earliest known reset, or none; demand mode skipping a blocked
  model; and `account_for` applying the cap its decision recorded. Against
  a provider that does not declare the group they report the new
  `CheckOutcome::NotApplicable`, and the verdict stays `Passed`.
- Add `harness_only_when_declared`: `runner.harness` is the runner's
  declared harness, absent when it declared none.
- Breaking: `CheckOutcome` gains `NotApplicable` and is now
  `#[non_exhaustive]`; `CatalogRunner` gains `harnesses`, so adapters
  building it with a struct literal must add the field. Add defaulted
  subject hooks `configure_consumer_mode` (`ConsumerMode`),
  `configure_hold_limits` (`HoldLimits`) and `block_account`, the
  `fixture::hold_catalog()` the hold checks configure, and
  `SuiteReport::not_applicable`.
- Each new check is paired with a faulty provider that fails it by name.
  Three breaks rightly fail a second check, and their tests pin both: never
  holding also fails the recorded-cap check, reading `hold_ok: false` as
  `true` also fails the fallback check, and dropping `reset_at_ms` also
  fails `accounts_blocked`.
## 0.3.0

- Depend on routing contract 0.2.0, a breaking Rust minor because its extended
  request structs were exhaustive in 0.1.1. Build requests with constructors
  and setters; the three extended requests are now non-exhaustive.
- Add eight checks (31 total): parent account preference and fallback,
  eligibility without an account hold/exhaustion, unseen-pool acceptance,
  malformed-pool `detail.field`, and admission/report id reuse for new members.
  Each has a positive probe and a single-rule faulty provider.
- State which eligibility and provider/runner behaviors the current hooks
  cannot check:
  account-scope eligibility versus exhaustion, pool isolation, disabled-window
  omission and size-class fencing are not observable with the existing hooks.

## 0.2.0

- Add six declaration checks (23 checks total), each paired with a faulty provider: owning
  caller/default demand, delegated scope-owner admission, non-owner refusal,
  operator configuration precedence, ignored unverified catalog entries,
  and conflicting verified owners. The owner check also verifies
  request demand overrides a declaration.
- Add the defaulted `configure_catalog_declarations` hook with raw module
  slots and nonce verification metadata. Add the complete bind scope stamp
  `(owner, scope_ref, scope_epoch)` to `RouteStamp` and optional operator
  demand values to `ConsumerConfig`.
- Minor release because the new public struct fields require adapters using
  struct literals to migrate. Depends on `cortexkit-role-routing` 0.1.1.
- Declarations never supply `iq`; cases use `max_output_tokens` instead.
  Requests keep required `iq`. Separate `OperatorRequirements` from
  declaration defaults, and verify in the operator-precedence case that
  configuration may still override the request's `iq`.
- Exercise unconfigured and configured names alongside an unverified entry,
  ignored unverified defaults, and a verified owner's claim in either
  catalog order. Conflicting verified owners remain locked even when the
  name is configured, and `role.describe` omits their name. Pair both checks
  with single-rule faulty providers.

## 0.1.0

- First release of the `routing/v1` conformance kit: `RoutingSubject` and
  `RoutingRoute`, the fixture it configures, and seventeen checks, each
  tested against a faulty provider that breaks only its rule.
