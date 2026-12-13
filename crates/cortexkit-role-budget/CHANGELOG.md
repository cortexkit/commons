# Changelog

## 0.1.5

- Add a maximum cost and media spend facts to verdict requests, with owner-side
  validation and a helper to compare the spend facts on a repeat request.
- Add `budget-media/v1`, media rules and their `ask` and `declined` verdicts,
  and retryable refusals when an approval card or verdict cannot be obtained.
  Ordinary `SpendLimit` replies and their Rust types are unchanged.

## 0.1.4

- Count stopped model steps as spend, mark prices based on estimated usage,
  and forbid releasing reserved spend as unused once the provider has started
  replying.

## 0.1.3

- Add `RefuseReason` and an optional `SpendLimit.reason` so a refusal can say
  that spending totals could not be checked. The Rust change is additive:
  `SpendLimit` is non-exhaustive. The wire change is additive too: older
  decoders ignore the new member, and an omitted reason means `limit_reached`.

## 0.1.2

- Add `decode_verdict_reply` and `decode_release_reply` to read the owner's
  `result` envelope and distinguish typed owner refusals from unreadable
  replies. Bare success replies are rejected.

## 0.1.1

- Keep unknown `Scope` and `Period` wire values as an unknown value instead
  of failing the whole reply, so a later budget release can add values
  without requiring readers to update first.

## 0.1.0

- Publish the `budget/v1` verdict and release wire types, spend-limit refusal
  detail, pure verdict request validation, and portable test vectors.
