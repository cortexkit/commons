# Changelog

## 0.15.56

- Follows the contract 0.15.51.

## 0.15.55

- Checks tool-provider contract 0.15.50.

## 0.15.54

- Follows the contract 0.15.49.

## 0.15.53

- Follows the contract 0.15.48.

## 0.15.52

- For cortexkit-role-tool-provider 0.15.47. The cases are the same.

## 0.15.51

- For cortexkit-role-tool-provider 0.15.46. The cases are the same.

## 0.15.50

- Uses `cortexkit-role-tool-provider` 0.15.45. Result checks validate `refused` when present
  on a direct or late reply; providers do not have to send a refusal for the kit.

## 0.15.49

- Uses `cortexkit-role-tool-provider` 0.15.44. The cases are the same.

## 0.15.48

- For `cortexkit-role-tool-provider` 0.15.43. Two new cases for a scope whose
  epoch rose while a call was held: `withdraw_under_a_later_epoch` and
  `withdraw_under_an_earlier_epoch_refused`. They need the new
  `Capability::LaterEpoch`, which says that the harness can stamp a route with
  the next epoch of `scope`. Without it they are named skips.

## 0.15.47

- Uses `cortexkit-role-tool-provider` 0.15.42, which defines `output.read/v1`.

## 0.15.46

- Pin `cortexkit-role-tool-provider` 0.15.41. Check removed-tool requests
  and replies when the provider advertises `tool-catalog-removed/v1`.

## 0.15.45

- Pin `cortexkit-role-tool-provider` 0.15.40. The size vectors now measure
  selected model output, not the tool's program data or reply wrapper.

## 0.15.44

- Pin `cortexkit-role-tool-provider` 0.15.39 (`params.tools_missing: "omit"`
  selection and vectors). Existing live catalog-tools cases are unchanged.

## 0.15.43

- Pin `cortexkit-role-tool-provider` 0.15.38 (51,200-byte and 2,000-line
  model-visible limits).
- Add `InitialToolVersionFixture` for the first release of a tool's major
  version (`x.0.0`). The version cases check admission at the current digest
  and, if supplied, a shipped `tp1` for that digest, without requiring an
  older minor that never shipped.

## 0.15.41

- Pin cortexkit-role-tool-provider 0.15.37 (contract text only).

## 0.15.40

- Pin `cortexkit-role-tool-provider` 0.15.36 (renamed capability titles). No case changes.

## 0.15.39

- Pin `cortexkit-role-tool-provider` to 0.15.35 and check the summaries and
  declared reads that `tool-views/v1` providers serve for current catalog pins.

## 0.15.38

- Build against `cortexkit-role-tool-provider` 0.15.34 (the `ability.use/v1`
  defined tag).

## 0.15.37

- Pin `cortexkit-role-tool-provider` 0.15.33 and accept `subc-protocol` 0.40 alongside the previously supported versions.

## 0.15.36

- Build against `cortexkit-role-tool-provider` 0.15.32 (the `ability` namespace).

## 0.15.35

- Pin tool-provider `=0.15.31`. Add `catalog_text_override_applied` and
  `catalog_text_override_refused`, gated on `tool-catalog-text-override/v1`.
  Advertising subjects supply their configured and unknown names through
  `catalog_text_override_probe`.

## 0.15.34

- Build against cortexkit-role-tool-provider 0.15.30.

## 0.15.33

- Pin tool-provider `=0.15.29` (16384-byte capability guides).

## 0.15.32

- Pin tool-provider `=0.15.28` (capability summaries say "project").

## 0.15.31

- Pin tool-provider `=0.15.27` and check that catalog capability guides meet
  their bounds and only describe tags carried by the tools in the answer.
- Add `catalog_direct_narrowed` and `catalog_direct_refused`, gated on
  `tool-catalog-direct/v1`.

## 0.15.30

- Pin tool-provider `=0.15.26` and check that a valid `step` leaves a tool's
  answer unchanged.

## 0.15.29

- Accepts `subc-protocol` 0.38 and 0.39 (range `>=0.34.1, <0.40`). No API change.
- Pin tool-provider `=0.15.25`.

## 0.15.28

- Add `held_release_after_restart_yield`, which checks that a call held after
  accepting a `runner_restart` yield can still be released by a `person_message`.
  The adapter declares `Capability::HeldReleaseV1` to run this case.

## 0.15.27

- Pin tool-provider `=0.15.24`. Add the `held_release_*` cases for releasing
  a held call (`held-release/v1`, CONTRACT §4.6.1):
  `held_release_accepted_single_result`, `held_release_repeat_unknown_call`,
  `held_release_settled_first_unknown_call`,
  `held_release_runner_restart_unknown_call`,
  `held_release_other_scope_unknown_call`,
  `held_release_undeclared_route_unknown_call` and
  `held_release_withdraw_completed`. They run only when the adapter supplies
  the new `held_release_call` and `settle_held_release_call` hooks; otherwise
  they are not applicable. Existing cases are unchanged.

## 0.15.26

- `tool_versions_newer_minor_argument_refused` accepts the refusal the
  contract allows: an ERROR frame or a tool result with `isError: true`.
  Either must now carry the fixture's `argument_refusal_code`; before, any
  ERROR frame other than `tool_major_changed` passed.

## 0.15.25

- Pin tool-provider `=0.15.23`. Add `catalog_tools_narrowed` and
  `catalog_tools_refused`, gated on `tool-catalog-tools/v1`.

## 0.15.24

- Pin tool-provider `=0.15.22` to read the new catalog `remote` mark. No case changes.

## 0.15.23

- Pin tool-provider `=0.15.21` (sample data only). No case changes.

## 0.15.22

- Pin tool-provider `=0.15.20` and remove the catalog capability-filter request
  from the kit and fake provider. The `tool_capabilities` index and per-tool
  capability tags remain for discovery.
- Remove `catalog_capability_filter_matches_describe`,
  `catalog_filter_preserves_plan_item`, and `catalog_filter_model_refused`
  cases; every non-filter case is unchanged. The now-unused
  `Capability::CatalogCapabilityFilter` remains for source compatibility and
  goes at the next minor release.

## 0.15.21

- Pin tool-provider `=0.15.19`. `role_describe_shape` accepts a tag index
  without the deprecated catalog filter; filter requests and cases still
  require the live filter advertisement.

## 0.15.20

- Checks call-yield for both defined reasons, `person_message` and
  `urgent_notice`, when a waiting call hands back its result for later delivery.

## 0.15.19

- Pin tool-provider `=0.15.18`; no new conformance checks.

## 0.15.18

- Pin tool-provider `=0.15.17` and check versioned admission on a live provider route.

## 0.15.17

- Pin tool-provider `=0.15.16`; no new checks.

## 0.15.16

- Pin tool-provider `=0.15.15`.

## 0.15.15

- Follows tool-provider 0.15.14; no new checks.

## 0.15.14

- Follows tool-provider 0.15.13; no new checks.

## 0.15.13

- Report the fork-call probe as inapplicable when the catalog marks no tool
  read-only, rather than passing an unexercised promise.

- Pin tool-provider `=0.15.12`. Probe every marked read-only tool with a fork
  marker and independently observe application state and approval activity.
- Check malformed fork markers are refused, and prove the named check rejects
  providers that ignore the marker or change observable state.

## 0.15.12

- Follows tool-provider 0.15.11, which accepts cortexkit-bus-naming 0.5; no new
  checks.

## 0.15.11

- Follows tool-provider 0.15.10; no new checks.

## 0.15.10

- Pin the provider contract to `=0.15.9` and decode its shared notice-template
  request, answer and refusal vectors, including deliberately faulty providers.
- Add `catalog_notice_templates`: providers declaring `session-notices/v1`
  now need to accept `notice_templates: true` and answer with a present list
  within the provider bounds (an empty list is valid). Unasked answers omit
  the member; non-declarers refuse it as `invalid_request` naming
  `notice_templates`. This checks neither slots nor plan composition nor
  runner delivery behavior.

## 0.15.9

- Accept subc-protocol 0.37.

## 0.15.8

- Pin the provider contract to `=0.15.7`. Add `SystemTextFacts` manifest fixture
  capability and named cases for accepting facts, refusing malformed facts and
  omitting facts for legacy providers. Exercise intentionally incorrect
  providers and assert rejection by case name.

## 0.15.7

- Add `catalog_schemas_portable`, which requires nothing and fails when any
  served tool's `input_schema` has a `lint_input_schema` finding: a property
  declaring no `type` that is not a combinator or `$ref`. The failure names
  each tool and JSON pointer. Providers whose schemas relied on untyped
  properties, such as a bare `{"enum": [...]}`, now fail this case until they
  add the `type`.
- Pin the provider contract to `=0.15.6`.

## 0.15.6

- Correct 0.15.4's owner-custody assumptions to match the contract: late
  results and pre-dispatch crash recovery belong to the carrier that raised
  the call, not its scope owner. Poll and ack as the carrier, require exactly
  one matching entry, and reject delivery to a distinct scope owner.
- Apply carrier custody to held-reply gating and to probes that reject cursors
  from another provider incarnation or past the log's end.
  Keep the contract pin at `=0.15.5`. Existing scoped-principal fixtures
  support distinct owners and carriers; no new adapter hook is required.

## 0.15.5

- Accept `subc-protocol >=0.34.1, <0.37` and pin `cortexkit-role-tool-provider`
  to `=0.15.5`, allowing a consumer pinned to 0.36 to share one protocol copy.
- Protocol types re-exported through `wire` are whichever `subc-protocol`
  version the build resolves. Public `ObservedFrame::Error`, `CallModeProbe`
  and `ToolProviderSubject::route_with_mode` likewise use that version's
  `ErrorBody` and `CallMode`. No conformance-check or role wire-format change.

## 0.15.4

- Check `session-notices/v1` describe shape only when the exact live token is
  declared; notice behavior belongs to runners and plan composers. Readers
  must accept the token before providers declare it.

- Pin the provider contract to `=0.15.4` and add declaration-gated reply-custody
  checks with deliberately faulty providers for each checked obligation.

## 0.15.3

- Check stop-session principal/session isolation, route-only addressing, label
  bounds and item bounds through optional provider fixtures and failing fakes.
- Pin the provider contract to `=0.15.3` and check call-yield deadlines,
  per-tool opt-in, repeated yields and carrier-only lookup through optional hooks.

## 0.15.2

- Pin the provider contract and shared vectors to `=0.15.2`.
- Correct the capability-filter case to apply the no-tools rule only to an
  empty list, not to ordinary requests without `capabilities`.
- Add `catalog_filter_preserves_plan_item` and `catalog_filter_model_refused`,
  gated on the live filter token, and `catalog_model_malformed_refused`, gated
  on the live `tool-catalog-model/v1` token. Ordinary catalog fixtures include
  the provider's documented params and optional preset. Deliberately faulty
  fakes fail each new case by name; missing tokens produce named skips.

## 0.15.1

- Depend on `cortexkit-role-tool-provider` 0.15.1. The live suite doesn't
  check route role declarations yet; no cases changed.

## 0.15.0

- Depend on `cortexkit-role-tool-provider` 0.15.0. The live suite doesn't
  check its new model-visible size limit yet; no cases changed.

## 0.14.6

- Track `cortexkit-role-tool-provider` 0.14.6 and its optional pinned view
  definitions. No suite changes.

## 0.14.5

- Track `cortexkit-role-tool-provider` 0.14.5, which widens when a display
  server fetches views again. No suite changes.

## 0.14.4

- Track `cortexkit-role-tool-provider` 0.14.4, which defines how a held call
  settles when its scope ends. No suite changes.

## 0.14.3

- Pin tool-provider `=0.14.3` and re-export its keepalive helpers and vectors.
  No new live cases: the route adapter returns buffered frames without timing
  or evidence that work stopped after CANCEL, and the runner's fake is
  in-process rather than a provider on a real route.

## 0.14.2

- Pin tool-provider `=0.14.2`. No new cases.

## 0.14.1

- Update the exact contract pin to cortexkit-role-tool-provider 0.14.1; no runner changes.

## 0.14.0

- Requires subc-protocol 0.34; breaking because `ObservedFrame::Error` contains
  its `ErrorBody` and call-mode interfaces expose its `CallMode`.
- Pins tool-provider 0.14.0, re-exported as `wire`. No conformance-check changes.

## 0.13.1

- Stop rejecting legacy replies merely because they decode as `ToolResult`;
  MCP-shaped legacy bodies are valid on routes whose bind does not declare
  `tool-result/v1` too.
- Add the default `ToolProviderSubject::legacy_reply` hook and the additive
  `Capability::LegacyReply` fixture flag. The new
  `tool_result_legacy_route_unchanged` case compares each undeclared-route
  reply with the supplied legacy body by JSON value equality, reporting the
  first differing JSON pointer and tool name on mismatch.
- Keep declared-route decoding, validation and the size bound in
  `tool_result_v1_valid`. A subject which does not supply the legacy hook and
  declare its capability now gets `ConformingForDeclaredCapabilities` instead
  of `Passed` until it does (unless another failure makes the suite fail).
- Cover MCP-shaped legacy success and error replies, a provider sending
  `tool-result/v1` despite a route bind that does not declare support, missing
  fixtures, named skips and nested mismatch paths with fake subjects.

## 0.13.0

- Renamed the tool-result format from `content/v1` to `tool-result/v1`, with no alias. Providers and consumers that declared `content/v1` switch to `tool-result/v1` together.

## 0.12.1

- Add `system_text_default_served`, gated by the subject's manifest-fact fixture flag, with a named not-applicable result for undeclared subjects.
- Add a faulty provider that declares the fact but refuses preset-less text and prove it fails the case by name. Preserve the older optional-preset case.

## 0.12.0

- Breaking dependency update: the public `wire` re-export moves to
  cortexkit-role-tool-provider 0.12, whose `SystemTextItem.preset` is
  `Option<String>`. Migration: wrap existing presets in `Some(...)`, and
  treat `None` as the provider's default text.
- Add `system_text_preset_optional_served`: a system-text item without a
  preset must be answered, not refused, with a well-formed system-text item
  that a repeat returns again. When the subject names its default preset with
  the new `system_text_default_preset` hook, the text and `item_digest` must
  equal that preset's. The case requires the new subject-declared
  `Capability::SystemTextOptionalPreset`, so a provider on an older release
  skips it by name instead of failing.
- The fake provider serves a system-text item without a preset, with faults
  for refusing one as `invalid_params` and for answering another variant's
  text.

## 0.11.0

- Moves to subc-protocol 0.33; take subc-protocol 0.33, subc-transport 0.14, subc-control 0.33 and subc-client-rs 0.31 together.
- Breaking dependency update: `ObservedFrame::Error` contains subc-protocol
  0.33's `ErrorBody`. The public `wire` re-export moves to
  cortexkit-role-tool-provider 0.11, including its protocol-bound types.
- No behaviour changes; existing test-vector bytes are unchanged.

## 0.10.1

- Require cortexkit-role-tool-provider 0.10.4. Add
  `catalog_listed_presets_served`: when the provider's preset-less catalog
  answer lists `presets`, the list must pass `check_presets` and every listed
  preset's catalog must be served, not refused. A refused preset fails the
  case by name. `Capability::Presets` is inferred from the live catalog, so a
  provider listing no presets skips the case with missing `presets`.
- The fake provider lists the presets it serves, with faults for a listed
  preset it refuses and for listing none.

## 0.10.0

- Breaking: exhaustive matches on `subject::Capability` need a wildcard arm.

- Require tool-provider 0.10.0. Infer command cases from the live catalog and
  exercise shape, reply deadline, stored-repeat identity, codemode/flow scope
  refusals and accepted late results through real routes. Add a scope adapter
  hook because the shared harness's identity stamp does not carry run/flow ids.
- Add deliberately faulty provider self-tests for each named case.
- Mark `Capability` non-exhaustive so future capabilities are additive.

## 0.9.3

- Use `cortexkit-role-tool-provider` 0.9.3 and read call-key and schema-pin
  vector bytes through its `test-vectors` feature instead of keeping copies in
  this crate. The suite's conformance cases and results are unchanged.

## 0.9.2

- Require cortexkit-role-tool-provider 0.9.2 and add
  `tool_result_held_reply_route_gating`. A `HeldReplyV1` suite fixture exercises
  a provider advertising `late_results` on routes with absent, empty, single
  and both consumer declarations; only the both-declared route carries `held`.
  The case validates the interim body and checks the approved call's late answer.
- Add `held_reply_call` with a backward-compatible default and runner tests for
  incorrect gating, missing markers and malformed held replies.

## 0.9.1

- Add `catalog_emits_events_boolean`, which requires nothing and checks from
  the raw `tool.catalog` answer that every tool carrying `emits_events`
  declares a JSON boolean (`null` and other types fail). It cannot verify the
  promise a `false` makes. No public type changes, so the crate version and
  its cortexkit-role-tool-provider requirement stay as they are.

## 0.9.0

- Requires cortexkit-role-tool-provider 0.9.0 and subc-protocol 0.32 because
  `RoleDescribe` is now non-exhaustive and carries discovered tool capability
  tags.
- Add `catalog_capability_filter_matches_describe`; it reads the live
  `role.describe` advertisement, requests every listed tool capability, and
  checks that the returned catalog contains the same tag union.
- Add shared accept/refuse vectors for `params.capabilities`, vendor them in the
  conformance crate, and update its fake provider to advertise and apply the
  same capability filter.

## 0.8.0

- Requires subc-protocol 0.32 and cortexkit-role-tool-provider 0.8.0. Consumers
  must upgrade the conformance crate and provider together because public route
  errors and the `wire` re-export expose their protocol-bound types; no test
  adapter source changes are otherwise required.

## 0.7.2

- Require cortexkit-role-tool-provider 0.7.3 and verify content/v1 results are
  sent only on routes whose consumer declares that format.
- Exercise the same content/v1 tool call over legacy and content/v1 routes;
  reject content/v1 bodies sent to consumers that did not declare support.

## 0.7.1

- Require cortexkit-role-tool-provider 0.7.1 and add the catalog-gated
  `tool_result_content_v1_valid` case. No declaring tool yields a named skip,
  never a pass; declarations cannot be opted out of by a subject flag.
- Add `Capability::ContentV1` (inferred from the catalog) and additive
  `content_v1_calls` probes, defaulting to `quick_call`. Validate each declared
  tool's probed replies and the whole serialized body's 3 MiB bound.
- Test a deliberately malformed provider reply failing by case/tool/member
  and legacy opaque tools skipping the case.

## 0.7.0

- Requires subc-protocol 0.31 and cortexkit-role-tool-provider 0.7: use 0.7.x
  with protocol 0.31, and 0.6.x with protocol 0.30.
- Add unconditional `catalog_modes_valid` and opt-in
  `call_mode_matches_catalog`. The latter opens mode-stamped routes with a
  subject-supplied restricted probe and checks both refusal and service.
  No restricted fixture means a named skip, never a pass.
- Add `Capability::CallModes`, `CallModeProbe`, and the subject's
  `call_mode_probe` and `route_with_mode` hooks. Test a provider stand-in
  that ignores bind modes and one that wrongly refuses a listed mode.

## 0.6.0

- Requires subc-protocol 0.30 and cortexkit-role-tool-provider 0.6. No change to
  the cases.

## 0.5.2

- Add the unconditional `catalog_reply_valid` conformance case, refusing
  invalid per-tool reply metadata by tool and member with `check_reply`.
- Test the new case against a deliberately broken provider stand-in and
  depend on the optional reply deadline types and validator added in
  `cortexkit-role-tool-provider` 0.5.2.
