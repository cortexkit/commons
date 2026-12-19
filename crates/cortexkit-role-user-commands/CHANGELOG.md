# Changelog

## 0.1.8

- Name the approval step on the computer and the phone "Verify it's you" in
  the contract, replacing "the computer's check" and "the phone's biometric
  check". `approval_unavailable` now reads "Nothing ran. Verifying it's you
  didn't complete." Outcome codes and meanings are unchanged.

## 0.1.7

- Accept `subc-protocol` 0.40 alongside the previously supported versions.

## 0.1.6

- Two more common outcomes: `approval_unavailable` and `approval_busy`, with
  the mapping of the computer's check (`operator.confirm`) onto the approval
  outcomes. Additive; apps word unknown codes generically as before.
- The contract now says an app's generic line for an unknown outcome never
  claims that the command ran.

## 0.1.5

- Accepts `subc-protocol` 0.38 and 0.39 (range `>=0.34.1, <0.40`). No API change.

## 0.1.4

- Accept subc-protocol 0.37.

## 0.1.3

- Make the `unavailable` fact state neutral and add the danger-toned `failed`
  state. Modules must wait until the app formatter supports `failed` before
  sending it; older readers show a neutral placeholder for the unknown state.

## 0.1.2

- Add tolerant list and describe readers that retain readable entries and
  report per-entry decode errors; strict decoding remains available. Describe
  digests can be verified against the complete original array.
- Add project and workspace command subjects, constructors, validation and wire
  vectors. Modules declare the new kinds only after the relaying app server and
  apps run 0.1.2; older readers reject them.
- Documentation only: clarify approximate number facts and their app formatting.

## 0.1.1

- The describe digest (`commands_digest`, `DescribeReply::new` and
  `DescribeReply::check`) moves behind the default `digest` feature. `serde_jcs`
  turns on serde_json's `float_roundtrip`; an app that only decodes app-side
  types can now leave it out with `default-features = false`. The contract no
  longer claims the digest avoids `float_roundtrip`.

- Contract: a session subject's `runner` is the hosting runner module's id and
  `harness` its harness name, as the compaction `SessionRef` carries them; apps
  pass `{runner, harness, session}` verbatim, and a session no runner module
  hosts has no session subject.
- Contract: a `request_id` is scoped to its subject; the same id on another
  subject is a different run, not a repeat or a conflict.
- Contract: the `unavailable` refusal means nothing ran, so the same request
  may be repeated with the same `request_id`.

## 0.1.0

- Initial `user-commands/v1` management and app wire shapes, pure validators,
  pinned safety rules, shared fact vocabulary, JCS command digest and vectors.
