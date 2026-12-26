# Changelog

## 0.8.11

- Uses `cortexkit-role-classifier` 0.6.11. The cases are the same.

## 0.8.10

- Pin `cortexkit-role-classifier` 0.6.10.

## 0.8.9

- Pin `cortexkit-role-classifier` 0.6.9.

## 0.8.8

- Pin `cortexkit-role-classifier` 0.6.8 and accept `subc-protocol` 0.40 alongside the previously supported versions.

## 0.8.7

- Accepts `subc-protocol` 0.38 and 0.39 (range `>=0.34.1, <0.40`). No API change.
- Pin classifier `=0.6.7`.

## 0.8.6

- Pin classifier `=0.6.6`. The suite checks the same wire contract.

## 0.8.5

- Accept subc-protocol 0.37.

## 0.8.4

- Accept `subc-protocol` 0.34.1 through 0.36.x, so a module on the 0.36 line
  links one copy; no API or behaviour change. Pin classifier `=0.6.4`.

## 0.8.3

- Pin classifier 0.6.3 and check permanent and transient routing admission
  refusals, timed retry delays, and mid-batch renewal refusal item details.
  Cover timed `no_route` admission and `account_pool_exhausted` renewal as
  transient `routing_deferred`, with faulty providers rejected by name.
- Add optional detail-aware admission and renewal fixture hooks without
  changing `RoutingOutcome`; adapters without them report named skips.
  Whole-kit self-tests reject faulty classifier providers by check name.

## 0.8.2

- Pin classifier 0.6.2 and allow its runner-owned single authentication
  retry in the routed initial and partial account-failure checks, without
  allowing extra selections, model changes or provider calls on replay.
- Keep answered items at one call and unsent items at zero. Add self-tests
  that accept one authentication retry and fail a runner that retries twice.

## 0.8.1

- Pin classifier 0.6.1, whose catalog check accepts `decision` rows. The
  kit's own fake provider now marks its classifier models `decision`, the
  model catalog's word. No case changes.

## 0.8.0

- Pin classifier 0.6.0, whose optional model pin changes the public request
  and batch identity types.
- Add defaulted routing-script and observation hooks. Routed checks are
  explicitly not applicable without the group or hook.
- Detect replay reselection, model mixing after a partial account failure,
  missing routed/account decision ids, and substituted pins. Check routing
  refusal detail and transport-failure codes. Each case has a faulty-provider
  self-test that must fail by name.
- Gate legacy account-retry checks to providers without `routed_models`;
  routed checks instead verify frozen partial failures and the one-reselection
  bound before any answer. Legacy, routed, and missing-hook fixtures each
  assert their complete not-applicable lists. Non-account transient retries
  remain on the same frozen decision.

## 0.7.1

- Pin classifier 0.5.2 for its OpenAI provider error mapping contract.
  No conformance-check changes.

## 0.7.0

- Requires subc-protocol 0.34; breaking because `Reply::Error` contains its
  `ErrorBody`. Pins classifier 0.5.1. No conformance-check changes.

## 0.6.0

- Depends on `cortexkit-role-classifier` 0.5.0, re-exported as `wire`, whose
  item image may be a reference `{handle}` (breaking: `Image` gains a
  variant and is non-exhaustive).
- New optional subject hook for image references:
  `ClassifierSubject::issue_image_reference` (hand bytes to the image
  source the module resolves through, get the handle back) and
  `set_image_source_down`. Both have defaults, so a subject without the
  hook keeps compiling.
- Five new checks: `image_reference_follows_declaration` (an unissued
  handle is `image_unavailable` on a module that declares
  `image_reference`, `invalid_params` on one that does not),
  `image_reference_resolved_and_answered`,
  `image_reference_oversized_refused_like_inline` (the inline refusal at
  `items[0].images[0]`), `image_source_down_refused_transient` (with
  `retry_after_ms`), and `image_reference_identity_is_its_handle` (the same
  handle is a replay; the same picture inline is `batch_id_reuse` naming
  `items[0]`). The last four are not applicable without the hook or the
  declaration.
- The image narrowing now says byte limits are checked through a resolved
  reference, and a new narrowing says the stand-in does not show the bytes
  a resolved reference reached the provider with.

## 0.5.0

- Moves to subc-protocol 0.33; take subc-protocol 0.33, subc-transport 0.14, subc-control 0.33 and subc-client-rs 0.31 together.
- Breaking dependency update: `Reply::Error` contains subc-protocol 0.33's
  `ErrorBody`. The `wire` re-export moves to cortexkit-role-classifier 0.4.3.
- No behaviour changes; existing test-vector bytes are unchanged.

## 0.4.1

- `README.md` explains that the adapter behind `ClassifierRoute` opens its
  route with `role_versions` naming `classifier/v1`; the conformance kit does
  not open routes itself.

## 0.4.0

- Depends on `cortexkit-role-classifier` 0.4.0, which it re-exports as
  `wire`; that release changes `request::check_catalog_row`'s signature.
- The named kindless-row check rejects a catalog row with no `kind` as
  `model_not_classifier` and requires the refusal to omit `detail.kind`. A
  faulty module that answers `model_unknown` for that row fails that check.

## 0.3.0

- Depends on `cortexkit-role-classifier` 0.3.0, which it re-exports as
  `wire`; that crate moved to `cortexkit-model-batch` 0.2.0. The checks are
  unchanged.

## 0.2.0

- Depends on `cortexkit-role-classifier` 0.2.0, which it re-exports as
  `wire`. The checks are unchanged: they script errors by HTTP status only,
  so a module's mapping of Workers AI codes is checked by the role crate's
  vectors, not by this suite.

## 0.1.0

- First published release of the `classifier/v1` conformance suite. It drives
  a live classifier module over its real management route against a
  call-counting stand-in provider, and checks every reply against the
  `cortexkit-role-classifier` wire types. A module adds it as a
  dev-dependency.
- The role's vectors ship in `cortexkit-role-classifier` behind its
  `test-vectors` feature; this suite reads no files outside its own package.
- `ServedModel::context_tokens` is an `Option<u64>`: `None` when the catalog
  states no exact context, and `describe_complete` then requires the
  `role.describe` entry to leave `context_tokens` absent.
