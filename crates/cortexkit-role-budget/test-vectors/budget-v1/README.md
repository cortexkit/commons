# budget/v1 test vectors

Each JSON file is a method params object, a reply body, or an ERROR body,
without a transport envelope. Ids are invented. The files are compact JSON
with one final newline; `SHA256SUMS` pins their exact bytes.

| File | Meaning |
| --- | --- |
| `verdict-request.json` | `budget.verdict` with all attribution and hold members |
| `verdict-request-card-never.json` | An embedding request with project and sign-in attribution that asks for no card |
| `verdict-request-unpriced.json` | An embedding request whose price is unknown, so it carries no estimate |
| `verdict-request-run-estimate.json` | A request that places a hold with an estimate for the whole run; needs `budget-run-estimate/v1` |
| `verdict-request-strict.json` | Priced model admission that asks for strict placement; needs `budget-strict-placement/v1` |
| `verdict-request-strict-unpriced.json` | Strict model admission without an estimate |
| `verdict-request-run-id.json` | A model step naming its run and the sign-in that pays; needs `budget-run-approval/v1` |
| `verdict-extension-request.json` | `budget.verdict` extending a hold under a new request id |
| `verdict-extension-request-unpriced.json` | The same for a step whose price is unknown; needs `budget-unpriced-extend/v1` |
| `verdict-media-request.json` | A video request with `media.use: "alfonso"`, an estimate and a maximum cost |
| `verdict-media-request-output-facts.json` | The same request with `output_facts`, for an owner that lists `media-output-facts/v1` |
| `verdict-stack-media-request.json` | A stack speech request that ordinary limits still cover |
| `verdict-allow-with-hold.json` | Permission with a hold id and expiry |
| `verdict-allow.json` | Permission with no recorded hold and no `limits` word |
| `verdict-allow-limits-none.json` | Permission with no limit that could apply to the requested kind |
| `verdict-allow-limits-none-with-hold.json` | The same word with a recorded hold |
| `verdict-allow-limits-set.json` | Permission for this request, but a limit could apply to its kind |
| `verdict-placement-mismatch.json` | The earlier request did not cover the strict repeat; no permission to spend |
| `verdict-refuse.json` | The request would cross a limit |
| `verdict-refuse-card-never.json` | The project limit would have prompted a card, so the owner refuses without filing one |
| `verdict-refuse-would-ask.json` | The same refusal from an owner that says it: without `card`, it would open a card now |
| `verdict-refuse-totals-unsynced.json` | The totals could not be checked for a limit |
| `verdict-refuse-declined.json` | A person answered no to the card of this request |
| `verdict-refuse-unknown-reason.json` | The owner sent a reason the reader does not recognise |
| `verdict-pending.json` | A card is open; do not spend yet |
| `verdict-pending-before-filing.json` | The owner has assigned a `card_id` but has not filed the card |
| `verdict-pending-filed.json` | The same pending card after Approvals assigned its `elicitation_id` |
| `verdict-pending-card-expires.json` | The same with the time until which the card can be answered |
| `verdict-ask-default-media.json` | The default card when no media rule covers the request |
| `verdict-ask-workspace-video.json` | A workspace rule that asks for each video |
| `verdict-ask-once-limit.json` | A card for a request that would cross a one-off amount rule |
| `verdict-ask-filed.json` | An `ask` whose card has been filed with Approvals |
| `verdict-ask-card-expires.json` | The same with the time until which the card can be answered |
| `verdict-declined-media.json` | The person declined the workspace rule's card |
| `verdict-declined-filed.json` | The person declined the filed card from `verdict-ask-filed.json` |
| `verdict-invalid-approval-on-allow.json` | Invalid verdict: `allow` must not name an Approvals card |
| `verdict-invalid-elicitation-id.json` | Invalid verdict: the Approvals card id contains a space |
| `verdict-invalid-card-expires-on-declined.json` | Invalid verdict: a card that was answered has no end any more |
| `release-request.json` | `budget.release` for a hold |
| `release-request-ended-run-id.json` | A runner releases its last hold when the run ends; needs `budget-run-approval/v1` |
| `release-request-nothing-sent.json` | A hold is given back before anything was sent, so it stops counting at once; needs `budget-release-unused/v1` |
| `release-released.json` | The hold was released |
| `release-unknown.json` | The owner did not know the hold |
| `withdraw-request.json` | `budget.withdraw` for a request whose card is open |
| `withdraw-withdrawn.json` | The open card was withdrawn |
| `withdraw-unknown.json` | No open card existed for that request |
| `refusal-spend-limit-reached.json` | A spender's refusal with a limit and open card |
| `refusal-spend-approval-pending.json` | A spender's refusal after a call waited on a still-open card, with its resume id |
| `refusal-spend-limit-reached-totals-unsynced.json` | A spender's refusal relaying `limit.reason` |
| `refusal-malformed.json` | The owner's refusal naming a malformed request member |
| `refusal-malformed-media-on-model.json` | The owner rejected `media` on a model request |
| `refusal-malformed-media-agent-id.json` | A request with `media.use: "alfonso"` was missing `agent_id` |
| `refusal-malformed-media-hold-id.json` | A request with `media.use: "alfonso"` attempted to extend a hold |
| `refusal-malformed-est-covers.json` | A request that extends a hold said that its estimate is for the whole run |
| `refusal-malformed-strict-placement.json` | Strict placement was set to a value other than `true` |
| `refusal-malformed-run-id.json` | A request named a run without naming the model sign-in that pays |
| `refusal-malformed-ended-run-id.json` | A release named an invalid run id |
| `refusal-not-permitted.json` | The owner's refusal of a caller that is not admitted |
| `refusal-unavailable.json` | The owner could not file the required approval card |
