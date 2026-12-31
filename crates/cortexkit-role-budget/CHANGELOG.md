# Changelog

## 0.1.36

- **For the budget owner and spenders:** `limit.reason: "declined"` says that a person answered no to the card of this request. The work that asked ends: no waiting for room, no other key or model, no new question by itself. New: `RefuseReason::Declined`, a sample.

## 0.1.35

- **For spenders and the budget owner:** `budget.release` may say `nothing_sent: true` when no request under the hold has gone to a provider; the reservation then ends at once instead of after two minutes. Only with `budget-release-unused/v1`. New: `ReleaseRequest::with_nothing_sent`.

## 0.1.34

- An `allow` with `hold_id` carries `hold_expires_at_ms`, too, and that time may lie in the past. Contract text only.

## 0.1.33

- **For owners and routers:** an approval given at a placement can cover the run. The router passes on the run that the runner named, `run: {runner, run_id}`. Capability `budget-run-approval-placement/v1` (`BUDGET_RUN_APPROVAL_PLACEMENT_CAPABILITY`).

## 0.1.32

- **For owners and spenders:** a refusal of a question with `card: "never"` may say `would_ask: true`, when the same question without `card` would open a card. A router can then let the runner ask once, with the real price, instead of opening a card of its own first.

## 0.1.31

- **For media spenders:** while the owner is away, voice messages, live dictation and calls may go on for up to $0.50 for each outage instead of waiting, counted by the spender. Contract only.

## 0.1.30

- **For owners and spenders:** an owner with a damaged database says ready and refuses every bind and call with `store_damaged` (`STORE_DAMAGED`). For a spender that counts as an absent owner. A new question may then be refused at once, and the refusal carries the owner's cause.

## 0.1.29

- **For spenders:** look for another eligible key only after a refusal of the very key you asked about; `Verdict::is_own_key_limit` checks that id. Relay known exhaustion only to callers that name `spend-keys-exhausted/v1`.

## 0.1.28

- **For spenders of media, owners and apps:** a media request can say its output in numbers, too (`output_facts`), so that an approval card can name it in the person's language. Send it only to an owner that lists `media-output-facts/v1`. No amount, limit or rule changes.

## 0.1.27

- **For spenders:** a side chat can be billed to its parent. Attribute spending to the agent and project from its scope stamp and never reuse a hold, approval, or allowance for a different payer. Contract text only.

## 0.1.26

- **For owners:** whoever lists `budget-limits-known/v1` lists `budget-strict-placement/v1`, too. Text only.
- **For everybody who stores an approval that is still waiting:** one without a recorded owner is `astrocyte`'s, like a hold without one ("Holds"). Text only.

## 0.1.25

- **For spenders:** a run or a live call never goes on at another owner of the limits. When another module has taken over, it ends at its next question with `spend_check_unavailable`, and new work asks the new owner ("Holds"). Store the owner with an approval that you wait for, too. Text only; owners change nothing.

## 0.1.24

- **For everybody who stores a hold:** a hold belongs to the owner that gave it. Store the owner's module id with it and never send it to another module ("Holds"). Text only; nothing changes on the wire of this contract.

## 0.1.23

- **For spenders and owners:** the `wait` verdict lets capable spenders retry the same question for up to 30 seconds when earlier spending is not yet available. Helpers bound the retry pause and preserve the original deadline.

## 0.1.22

- **For spenders:** the contract says which call of the Rust client tells an older service from one that is still adding
  modules, when the owner of the limits is absent (`catalog_snapshot`, or `find_provider` from `subc-client-rs` 0.52.39 on).

## 0.1.21

- **For spenders and owners:** use the `limits` word on `allow` verdicts to keep set limits in effect during an outage. Spenders can use the shared catalog and last-word helper and retry bounds; old `allow` replies are unchanged.

## 0.1.20

- Contract only. **For the owner:** an extension of a hold reserves its whole new estimate, also when
  an earlier step cost more than expected. Before, the overrun was taken from it.
- Contract only, for `strict_placement`: a person's no that counts is answered first, and a `request_id` known
  from something else than a placed hold of a model never covers a placement.

## 0.1.19

- **For spenders:** name `open-spend-limit/v1` (`OPEN_SPEND_LIMIT_CONSUMER`) in your route's
  `consumer_capabilities` when none of your readers drops a `SpendLimit` because of a member
  that it doesn't know. **For owners:** send `held_nanos` only on such a route.

- `SpendLimitReached` keeps `causes` as sent. **For runners that store the detail of a paused run:** read with this
  version before anybody sends causes there.
- Contract only, for requests with `run_id`: a repeat that contradicts its first request gets `refuse` and
  changes nothing, and an owner that can't tell whether an old placement was used refuses too.

## 0.1.18

- Contract only. **For spenders:** the `request_id` of a hold's extension stands for one
  step under one sign-in and one hold. The same step under another sign-in carries another
  id. **For owners:** while a run's question is open, another step of that run that needs
  the same question is refused and gets no second card.

## 0.1.17

- **For readers:** recognize `placement_mismatch` as a verdict, not permission to spend.
- **For owners:** check whether the earlier request covers a strict repeat before changing
  any hold or card. Run approvals may cover later model steps and end when the run ends.
- **For spenders:** send `strict_placement` only with `budget-strict-placement/v1`.
  Leave the hold and card alone after `placement_mismatch`. Send `run_id` and
  `ended_run_id` only with `budget-run-approval/v1`.

## 0.1.16

- Contract only, **for readers**: ignore or pass on a member that you don't know, and never throw an
  answer away because your own encoding of it looks different. `resets_at_ms` is the end of the
  limit's period, not the time at which a refused request goes through: money that is only set aside
  comes free earlier.
- **For owners and spenders:** an owner that declares `budget-run-estimate/v1` answers a cleanup's
  request with a zero estimate, `card: "never"` and no `credential_id` with `refuse` while a card is
  still open, and leaves that card as it is.

## 0.1.15

- Contract only, and it corrects 0.1.14: for media spend, a repeat of `budget.verdict` that names a
  `credential_id` which the hold isn't bound to is checked against that sign-in's limits with the
  hold's whole amount. 0.1.14 let it pass unchecked, so a limit on one sign-in didn't hold when the
  provider learned only after its first question which one pays. **For owners:** build on this version, not on
  0.1.14.
- A repeat that adds an estimate to a hold placed without one gets the hold as it is, no longer
  `malformed`. A request with `card: "never"` leaves an open card for the same `request_id` alone.

## 0.1.14

- While the hold or the card of a `request_id` is open, or once a call was matched to the hold, a
  repeat of `budget.verdict` gets that hold or the card's state, whatever terms it names, and
  changes nothing. So a spender that lost the answer in a restart gets its hold back. Only media
  spend stays bound to its facts. **For owners:** `first_repeat_difference` now finds a difference
  only for media spend.
- The contract says how a spender that never knew the terms asks for a hold: with
  `est_cost_nanos: 0`.

## 0.1.13

- A spender can reserve for a whole run when it places the hold: `est_covers: "run"`
  (`EstCovers::Run`, `VerdictRequest::with_est_covers`) says that `est_cost_nanos` and
  `max_cost_nanos` are for everything the run will cost, not only for its next step.
  `validate_verdict_request` and `decode_verdict_ask` refuse it as `malformed`, naming
  `est_covers`, beside `hold_id` or `media`, without an estimate, and with any other value.
  Owners first: an owner reserves as the contract says and then lists
  `budget-run-estimate/v1` (`BUDGET_RUN_ESTIMATE_CAPABILITY`). Until it does, a spender sends
  the estimate of the first step, as before. An owner on this version that doesn't support it
  yet must refuse a present `est_covers` itself, because the decoders now accept it.
- `VerdictReply` gains `card_expires_at_ms` (`with_card_expires_at_ms`): until when the card of
  a `pending` or `ask` verdict can still be answered. `decode_verdict_reply_with_approval` reads
  it and calls a reply that has it on another verdict unreadable. Nobody has to do anything:
  `decode_verdict_reply` ignores it, and an owner may send it before spenders read it.
- `SpendLimit` gains `held_nanos` (`with_held_nanos`): how much of `spent_nanos` is only set aside for running work. At a
  limit people read "$4.80 spent" when 20 cents were gone. An owner may send it at once.
- Contract text: a repeat with the same `request_id` after its hold expired without a call is
  checked fresh, as after a release. The text let an old `allow` count hours later, for example
  after the computer slept. Spenders change nothing: they take the `hold_id` of the newest answer.

## 0.1.12

- Contract text: asking again with the same `request_id` after the spender
  released the hold is a fresh check and can place a new hold. The text said
  that it returns the old one, which reserves nothing any more. No code or
  sample changes.

## 0.1.11

- Contract text: an expired hold with an estimate and a request of unknown
  price counts its estimate only when a paid call was reported that the owner
  can't price. 0.1.10 said that the estimate always counts. No code or sample
  changes.

## 0.1.10

- A spender may extend a hold by a request whose price it can't know, while the
  owner lists the new `budget-unpriced-extend/v1`: `hold_id` without
  `est_cost_nanos`. `UnpricedVerdictRequest` gains `hold_id`, and
  `decode_verdict_ask` returns it, so an owner without the capability must
  refuse it itself.
- The contract states that a hold placed without an estimate can be extended
  with one.

## 0.1.9

- A spender that can't know the price may leave `est_cost_nanos` out, while the
  owner lists `budget-unpriced/v1`. `UnpricedVerdictRequest` is the request and
  `decode_verdict_ask` its reader. `validate_verdict_request` is unchanged and
  still refuses a missing estimate.

## 0.1.8

- Add `CardPolicy::Never` for `budget.verdict` requests that need a `refuse`
  instead of `pending`, without filing a card or placing a hold. Media requests
  cannot set this policy.

## 0.1.7

- Add `ApprovalCard`, `VerdictReply` and `decode_verdict_reply_with_approval`
  so a `pending`, `ask` or `declined` verdict can name the card filed with
  Approvals. A spender uses `approval.elicitation_id` to link to the person's
  card, not the budget owner's `card_id`, and sends no link until the owner
  returns `approval`. `Verdict` and its existing decoder are unchanged.

## 0.1.6

- A single request that its caller waits on, such as a search, now waits on
  its spending card in the same call. The spender asks again with the same
  `request_id` for up to 180 seconds: an approval runs exactly that request, a
  denial refuses it. When the wait ends with the card still open, the call
  ends with the new retryable `spend_approval_pending` refusal
  (`SpendApprovalPending`, with a `resume_id`), and the card stays open.
  Calling the same tool with only `resume_id` later runs the reviewed request
  once after approval. A cancelled wait withdraws the card.
- Add `budget.withdraw` (`WithdrawRequest`, `WithdrawReply`,
  `decode_withdraw_reply`) and the `budget-card-wait/v1` capability an owner
  lists when it serves it. Add `is_wire_id` for the id grammar.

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
