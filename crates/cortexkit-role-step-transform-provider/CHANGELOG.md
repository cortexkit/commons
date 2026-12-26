# Changelog

## Unreleased

- `HookCall::check_message_size` measures a request without building its
  encoding, so checking a large message takes no extra memory.

## 0.6.3

- Contract text (`post_tool`): the module that served a call may keep its
  result as it was, for example in a command's output file. A provider that
  keeps a text out of a chat has to cover the tools that can read it there.

## 0.6.2

- Contract text (§1): a module that runs a code program opens a hook route of
  its own under the program's scope, and a provider needs no further capability
  for it. A hook acts for nobody: a provider uses the scope to judge the call,
  never as a permission.

## 0.6.1

- Contract text (§2, §3): a runner group that the runner doesn't have keeps the
  provider out of the plan. Only a session that depends on the provider fails
  to launch, and the failure names each group. Before, the text said that every
  launch fails, so one new module could have stopped every chat.

## 0.6.0

- `post_tool` sees a tool's whole text, before the runner cuts it to the
  model's limits (contract §7). The new optional member `cut`
  (`tool_result_limit::ResultCut` of `cortexkit-role-llm-runner`) says what is
  missing when the text was over the hook bound of 1,048,576 bytes. It's
  absent otherwise; an explicit null doesn't decode. A provider built with an
  older version ignores it.
- Breaking for Rust code that builds or fully destructures
  `Subject::PostTool`: the variant has the new field `cut` and is now
  `#[non_exhaustive]`, so a later member won't break again. Build it with
  `Subject::post_tool`, `with_call_key` and `with_cut`, and match it with `..`.
- `answer::apply_to_result` applies a checked answer to a runner's
  `HookedResult`, which keeps added text apart from the tool's own for the
  final cut.
- Contract text (§5): a runner's attribution record of a `post_tool` operation
  leaves out its `text` or `value`, and `runner_trace` holds none of the
  result's text (§7).
- User grants on `pre_user` (contract §5), where the user allows a provider to
  change their own messages:
  - Breaking: `UserGrant.tools` is an `Option`, required on `post_tool` and
    absent on `pre_user`. Build a grant with `UserGrant::pre_user` or
    `UserGrant::post_tool`; `UserGrant::new` is gone. `UserGrant::check` refuses
    `tools` on `pre_user`, a missing list on `post_tool`, and every other hook,
    and `plan_user_grants` applies it. `grant::is_granted` asks for one hook.
  - Breaking: `check_reduction`, `check_item` and
    `check_item_with_optional_preset` take the plan's grants. A granted provider
    may plan a `replace` on `pre_user`; on `post_assistant` it stays the
    reduction owner's.
  - `answer::check_pre_user_grant` checks an answer's `replace` against the
    grants, and `grant::check_runner_takes_grants` refuses a grant on `pre_user`
    for a runner without the group `pre_user_replace`.
  - Breaking: `hook_order` takes the hook, the call's tool and the grants.
    Granted providers come first on `pre_user` and last on `post_tool`.
  - `answer::apply_to_message` applies a checked answer to a runner's
    `HookedMessage`.
- Structured data of a tool's result (contract §4, §5, §7, runner group
  `hook_structured`): `reads_structured` on declared and planned `post_tool`
  subscriptions, `structured` and `structured_omitted` on the request
  (`Subject::with_structured`), and `Operation::ReplaceStructured`, which needs
  the same user grant as `replace`. Its `value` must be an object; anything else
  is a disallowed answer (`structured_not_object`). `Operation::block` is `None`
  for it.
- An empty `ops` is accepted on the hooks that answer with operations: the
  provider only reads (contract §4). `SubscriptionProblem::NoOps` stays for a
  runner without `pre_user_replace` that still refuses it.
- Samples in `grants.json`, `subscriptions.json` and `declare.json`. The
  checksum list no longer has a line for a file that doesn't exist.
- Requires `cortexkit-role-llm-runner` 0.10.72.
- `HookCall.plan_id` (optional string, `with_plan_id`): the plan a hook call is made under, on all four hooks. A runner that always sends it declares the runner group `hook_plan_id`; a provider that needs it names the group in `runner_groups`.
- Samples in `hook-plan-id.json`.

## 0.5.2

- Update the llm-runner dependency to 0.10. No hook or wire shape changes.

## 0.5.1

- Track llm-runner `0.9`.

- Contract text only (§1): a consumer's other routes to the same module for
  a session, such as tool or compaction routes, use the hook route's
  `(harness, session)`, so the module sees one session.

## 0.5.0

- Breaking: publish `step-transform-provider/v2`. Hooks use one scoped route
  per session, bound to `(harness, session)`; caller and project identity
  come from daemon route metadata, never request bodies.
- Add optional `at_ms` to the `pre_user` hook: the new message's time from the
  runner's machine, so a provider measures the gap since the previous message
  on one machine's clock.
- Keep discovery and per-preset declarations available on module-level and
  pre-session scoped routes. Refuse hooks there per call with `route_unbound`,
  not at bind. Add focused conformance probes and faulty-provider controls.
- Remove lineage ancestry/catch-up and transient history refusals, the host
  protocol that acknowledged or discarded pending hook answers, and the
  native capability bundle and special admission. Drop their body fields,
  constants, tests and vectors; see CONTRACT.md's Changes from v1.
- Retain subject ids, opaque messages and prompt provenance; entry ordinals
  follow compaction's 1-based numbering. Carry optional opaque `runner_trace`
  on every hook. Preserve unknown enum values without executing unknown
  behavior. Ship regenerated v2 vectors with checksums.
- Depends on `cortexkit-role-llm-runner` 0.8, published alongside this release.
- Removes the unused capability-checker `subc-protocol` development dependency.

## 0.4.2

- Requires subc-protocol 0.34 for development checks only; no API or wire change.

## 0.4.1

- Refresh the copied plan-composer admission cases: presets are now session
  role names or absent, including an admitted presetless item whose
  subscriptions stay frozen unchanged.
- Add `check_item_with_optional_preset` and `ItemAdmissionRefusal` for admission
  with a named preset or the provider's default. Keep `check_item` compatible;
  both refusal types expose their wire `{code, detail}` body.
- A presetless item for a provider without a default is a planner error,
  refused with `invalid_params {field: "preset"}`, not `plan_stale`.

## 0.4.0

- Pin the state-key/probe runner component as the daemon-attested principal's
  bare module id, never `reserved:<id>` or another display prefix. Document the
  shared helper's named `SessionIdentity` argument; no wire fields change.
- Breaking: provider state keys use `(runner, harness, session)`, with the
  runner principal attested on the route, never in the body. Folder spellings
  remain route/admission metadata only. No wire fields change.
- Add a focused folder-alias/runner-isolation probe behind the non-default
  `conformance` feature, tested against faithful and faulty providers. It is
  not a full provider conformance kit.
- Update the shared llm-runner dependency to 0.7.0 for the runner-based session
  reference release. Hook wire types and route metadata are unchanged.

## 0.3.4

- Moves to subc-protocol 0.33; take subc-protocol 0.33, subc-transport 0.14, subc-control 0.33 and subc-client-rs 0.31 together.
- Patch release: subc-protocol is used only by the capability-identifier parity
  test, not the public API.
- No behaviour changes; existing test-vector bytes are unchanged.

## 0.3.3

- Depends on `cortexkit-role-llm-runner` 0.6.0. This crate only reads the
  runner role's code names internally and re-exports none of its types, so
  nothing in its own API or wire changes.

## 0.3.2

- Depends on `cortexkit-role-llm-runner` 0.5.0. This crate only reads the
  runner role's code names internally and re-exports none of its types, so
  nothing in its own API or wire changes.

## 0.3.1

- This release moves the complete `step-transform-provider-v1` vector set
  from the workspace root into this crate. It ships in the package behind
  `test-vectors`, with a public `vectors` module and a SHA256SUMS test in
  CI. Old pinned commits keep the old path; new consumers use the
  crate's vector bytes instead of reaching into a workspace checkout.


- Requires cortexkit-role-llm-runner 0.4.0. Nothing this crate exports names
  an llm-runner type (its runner-code constants are `&str` with unchanged
  values), so this is a patch release.
- The `tagger` epoch names the tagging rules: `claude_code::COMPUTED_TAGGER_EPOCH`
  (2) for llm-runner 0.4.0's computed tags, 1 for the earlier never-reused
  tags (CONTRACT.md §14.1). The synthetic Claude Code fixture now advertises
  2; admission still accepts any value, the epoch being advertised data.

## 0.3.0

- Requires cortexkit-role-llm-runner 0.3.0, a breaking release (was 0.2.0). Nothing this crate exports changes type; its `errors::runner_codes` constants keep their values. The minor bump follows the role contract: compaction-provider 0.3.0 removed `compaction.step`, `compaction.ready`, the request fence and `wait`, its host runner lane (former §18) and its native Claude Code lane (former §19), on which this contract's §13 host runner lane and §14 Claude Code capability lean. CONTRACT.md now marks each such reference as removed, with a note at the head of §13.1 and §14.1; the lanes themselves are kept as written until they are re-specified on advance notices and views, and a caller relying on them can no longer pair them with a compaction-provider 0.3.0 provider.

## 0.2.3

- Contract wording only (§13.2), no code or wire change: the host advances
  `served_through_ordinal` past an ordinal only after a model request carrying
  it completed cleanly at the provider, never when the ordinal is committed
  before sending or on response headers. Published from the same commons
  revision as cortexkit-role-compaction-provider 0.2.4, because the Claude Code
  capability bundle records one revision for both roles.

## 0.2.2

- Update the dev-only capability-identifier parity test to subc-protocol 0.32.
  The provider's public API and wire behavior are unchanged, so consumers need
  no source changes. Published from the same commons revision as
  cortexkit-role-compaction-provider 0.2.3, which records this pair's shared
  Claude Code capability revision.

## 0.2.1

- No code change. Published from the same commons revision as cortexkit-role-compaction-provider 0.2.2, because the Claude Code capability bundle records one commons revision for both roles.

## 0.2.0

- Add optional Claude Code capability publication to describe/declare, frozen connection-scoped admission, daemon-compatible capability identifier validation and declared payload-cap checks. The gateway requires both a daemon-attested principal and the selected bundle; body fields never grant authority. Existing absent-field wire bytes and vector checksums are unchanged.
- Extend host admission to the attested Claude Code gateway, including answer observation and bounded host paging without transcript reads or a ready service.
- Add native hook raw-message sidecars, required only on the admitted lane and counted in payload caps. Require all codec/raw-provenance/render/tagger/memory/compartment epoch pins and advertise typed bootstrap completion support instead of a bare format string.
- Keep the capability identifier checker transport-independent, with a dev-only parity test against subc-protocol 0.31.0 so changes to the daemon grammar cannot silently diverge.
- Minor package bump: adding an optional field to the previously exhaustive public `Declaration` breaks Rust struct literals. Wire major remains v1; no existing wire member changes meaning. New vectors use synthetic epochs, not released codec epoch claims.

## 0.1.2

- Hook requests gain four optional host-lane fields: `served_through_ordinal` (the highest message ordinal the host has durably served), `unserved_subjects` (hook answers the host never served), `subject_part` (which tool part of a message the hook is about; non-empty, at most 256 bytes) and `pass_complete` (marks the last hook of a pass). Tests now load the host-lane vectors.
