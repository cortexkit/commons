# budget/v1

This is the wire contract for spend limits. One module, the **budget owner**
(the Spending Tracker), owns the person's dollar limits, the running totals and
every decision. A **spender** (routing, a runner, a media or search provider,
a module that calls a paid embedding service) asks the budget owner before it
spends real money, reports its usage under the request id it was allowed
under, and refuses its own callers in one shared shape, so the apps and the agents
(each named by an `agent_id`; the apps call them Alfonsos) read every limit the
same way.

Rules marked **[pinned]** are interoperability and safety requirements. The
samples are in `test-vectors/budget-v1/`.

## What counts

**[pinned]** Only real spend counts: money a call actually charges (API keys,
gateways, prepaid credit, paid media, paid searches). A call on a subscription
counts as $0 and is never checked. A spender asks only when the spend it is
about to make is real.

**[pinned]** A model step stopped mid-reply is real spend: the provider bills
what it produced before the stop. The runner reports its usage, partly
estimated where the provider sent no final numbers (runner contract §14.3),
and the owner prices and counts it like any other usage, marking the price as
estimated in its own records. A runner never releases a hold as unspent for a
stopped step whose provider had begun its reply.

**[pinned]** Money on the wire is an integer number of US nanodollars
(1 USD = 1,000,000,000), a JSON integer from 0 to 2^53 - 1, in members named
`*_nanos`. No float carries money. Apps format dollars from it.

## Discovery, callers and framing

**[pinned]** The budget owner lists `budget/v1` in its manifest's capability
`provides`. One running module provides it on a computer. A spender finds it
through the daemon catalog and asks only while it is listed as running.

**[pinned]** The owner admits reserved module principals only; any other
caller (a local app, a flow) is refused `not_permitted`, because a verdict
places a hold. The apps read limits and spend through the owner's own
read surface, which is not part of this contract.

Each operation is a request whose method is the operation name, with the
params object below.

| Method | Params | Reply |
| --- | --- | --- |
| `budget.verdict` | `VerdictRequest` | `Verdict` |
| `budget.release` | `{hold_id}` | `{released: bool}` |

Consumers use `decode_verdict_reply` and `decode_release_reply` on the raw
reply body. The owner wraps a successful reply (including a verdict with
`decision: "refuse"`) as `{"result": <reply>}`. Test fakes must use that
envelope too; a bare reply is rejected. An owner refusal uses the standard
ERROR body `{"code": ..., "message": ..., "detail": ...}`, with `detail`
optional.

## `budget.verdict`

```
VerdictRequest = {
  request_id:     string,   // 1-128 printable ASCII (0x21-0x7E); unique per spender and spend
  kind:           "model" | "media" | "search" | "connector" | "embedding",
  est_cost_nanos: integer,  // what the spender is about to spend (or add to the hold)
  max_cost_nanos?: integer, // the most it can cost, when est_cost_nanos isn't a ceiling
  agent_id?:      string,   // the agent the spend is for, from the spender's route stamp
  project_id?:    string,   // the project, when the spender knows it
  credential_id?: string,   // the sign-in that will pay
  decision_id?:   string,   // routing's account decision id, for the record only
  hold_id?:       string,   // extend this hold instead of placing a new one
  media?:         MediaSpend // only with kind "media"; see "Media spend"
}
```

**[pinned]** `agent_id` is attribution only. The spender takes it from the
daemon's stamp on the route it was called on (`agent_id`, or
`on_behalf_of_agent` for a worker), never from a request body. A spender that
knows no agent omits it; then only the overall, project and sign-in limits
apply.

**[pinned]** `request_id` is the hold's **match key** (below), so it is unique
on the computer, not only per spender: each spender takes it from its own id
space. Routing uses its admission id (for a run, the runner's run id); a media
provider uses the request id it mints itself, which its usage records carry
as `budget_request_id`; a pushed usage report uses its own request id.

**[pinned]** Asking again with the same `request_id` depends on the earlier
answer:

- After an `allow` that placed a hold, a repeat returns the same `hold_id` and
  `hold_expires_at_ms` and adds nothing. A spender that lost the hold id (a
  restart) gets it back this way.
- After a `refuse`, or an `allow` with no hold, a repeat is checked fresh, so a
  raised or newly set limit takes effect. A fresh `allow` may place a hold under
  that `request_id`.
- After a `pending`, a repeat returns the card's state: `pending` with the same
  `card_id` while it is open, then `allow` with a hold or `refuse` once it is
  answered. A repeat never files a second card.

An extension (`hold_id` set) carries its own `request_id`, for example
`<run id>:step-<n>`; a repeat of that extension adds nothing and returns the
hold. Priced spend still matches the hold by the `request_id` it was placed
under, never by an extension's.

```
Verdict =
  | { decision: "allow",    hold_id?: string, hold_expires_at_ms?: integer }
  | { decision: "refuse",   limit: SpendLimit }
  | { decision: "pending",  limit: SpendLimit, card_id: string }
  | { decision: "ask",      rule: MediaRule, card_id: string }  // see "Media spend"
  | { decision: "declined", rule: MediaRule, card_id: string }  // see "Media spend"

SpendLimit = {
  scope:        "alfonso" | "project" | "overall" | "sign_in",
  id?:          string,    // agent id, project id or credential id; absent for overall
  period:       "day" | "month",
  limit_nanos:  integer,
  spent_nanos:  integer,   // counted spend plus open reservations this period, before this request
  resets_at_ms: integer,   // when this period ends
  reason?:      "limit_reached" | "totals_unsynced"
}
```

Readers keep a scope, period or reason they don't recognise as an unknown
value and still decode the rest of the reply, so a later release can add
values without every reader updating first.

- **allow:** spend. When any limit applies, the owner places a **hold** and
  returns its `hold_id` and expiry. With no limit set it answers `allow` with
  no hold. **[pinned]** A spender never reads "no hold" as "no limit"; it only
  records an id when one is present.
- **refuse:** do not spend. `limit.reason` says why the owner refused with
  this limit. Only these values are defined:
  - `limit_reached` (the default when `reason` is absent): `limit` is the
    first limit the request would cross. The owner omits `reason` in this case.
  - `totals_unsynced`: the owner could not check the other computers' spending
    totals for `limit` and is set to stop limited spend when that happens.
- **pending:** a card asks the person, because the at-limit setting is "card"
  (the preset of the strictest safety level, Locked). Do not spend yet. "Allow this once" on the card
  allows that one `request_id` beyond the limit.

**[pinned]** `limit.reason` is set only on a `refuse` verdict and its relayed
`spend_limit_reached` detail, never on a `pending` verdict. A `pending` answer
is never final. A run pauses and asks again with the same `request_id`; a
single request is refused to its caller with `spend_limit_reached` carrying
`card_id`, and the caller may retry it.

**[pinned]** Work that cannot pause (a live call, live dictation) ends
cleanly at a refusal or a pending card instead: the call explains in one
sentence why spending stopped and hangs up, with its usage recorded and its
transcript delivered; dictation ends keeping its text.

### Holds

**[pinned]** A hold reserves the sum of its estimates minus the priced spend
matched to it, never below 0. Matched priced spend counts as spend. Passing
`hold_id` adds `est_cost_nanos` to that hold; a runner extends its run's hold
before each step, a live call each minute. A continuation that moves a run to
another account passes the run's `hold_id` (with its own `request_id` and the
new `decision_id`), and the hold stays one hold under its original match key.
If the owner no longer knows a hold it is asked to extend (after a restart),
it places it again under that id rather than refusing.

**[pinned]** The owner matches priced spend to a hold by the hold's match key,
the `request_id` it was placed under. A runner's spend facts carry the run id
(routing's admission id for the run, across account moves), a media provider's
usage records carry the request id it mints itself as `budget_request_id`,
and a pushed usage report carries the `request_id` it was allowed under.
The hold may have been placed by a different module than the one reporting the
usage (routing places a run's hold; the runner reports its spend), which is why
the key is unique on the computer.

**[pinned]** An unmatched hold expires at `hold_expires_at_ms`. A reservation
still open at expiry (a paid call the owner cannot price) is recorded as
counted spend for its period, so unpriced paid spend counts at its estimate.

**[pinned]** `budget.release` stops further extensions of a hold; the spender
calls it when it ends without spending its estimate. The reservation stays
until matched priced spend covers it or two minutes pass, then drops, because
pricing lags the call. Releasing an unknown hold answers `released: false`.

### Periods

**[pinned]** The owner defines day and month boundaries in the computer's
local time zone, daylight-saving correct, and reports them as `resets_at_ms`.
A spender never computes a period.

## Media spend

Media that an Alfonso asks for (an image, a video, speech, a transcript,
music) is spend the person controls per rule: ask every time, or an
allowance, for one Alfonso, a project, a workspace or everyone, covering all
generated media or one kind. The CortexKit stack's own media use (voice
messages, dictation, calls) never meets those rules.

```
MediaSpend = {
  kind:     MediaKind,          // what is made
  use:      "alfonso" | "stack", // an Alfonso's tool call, or the stack's own use
  provider: string,             // routing provider name, 1-256 Unicode scalar values
  model:    string,             // 1-256 Unicode scalar values
  output:   string              // what is made, for the card: "one 8-second video";
                                // 1-200 Unicode scalar values, one line
}
MediaKind = "image" | "video" | "speech" | "transcription" | "music"
```

**[pinned]** `media` is allowed only with `kind: "media"`; elsewhere the owner
refuses `malformed` with `detail.field` `media`. A `kind: "media"` request
without `media` is the stack's own use, as before. `MediaKind` and `use` are
open on read: the owner refuses a value it doesn't know as `malformed`, and
other readers keep it as an unknown value.

**[pinned]** `max_cost_nanos`, when present, is at least `est_cost_nanos`.
The owner checks every limit and sizes the hold with `max_cost_nanos` when it
is present, otherwise with `est_cost_nanos`, so an allowance is never
exceeded by a request whose estimate was low.

**[pinned]** A request with `media.use: "alfonso"` carries `agent_id`; the
owner refuses it `malformed` (`detail.field` `agent_id`) otherwise, because
the card names the Alfonso. Asking again with the same `request_id` must
carry the same `media`, `est_cost_nanos` and `max_cost_nanos`; any difference
is refused `malformed` naming the first differing member. A changed provider,
model, output or price is a new request with a new `request_id`, so "Approve
once" on a card covers exactly what it showed.

**[pinned]** An Alfonso media hold is never extended. A request with
`media.use: "alfonso"` and `hold_id` is refused `malformed` (`detail.field`
`hold_id`), and so is any request whose `hold_id` names a hold placed for an
Alfonso media request. Each Alfonso media job is one request sized by its
`max_cost_nanos`, so no other spend can join a media rule's hold and no
Alfonso media can hide inside an ordinary hold.

**[pinned]** The person's media rules apply only to requests with
`media.use: "alfonso"`; the ordinary limits (`SpendLimit`) apply to all real
spend as before, media included. A media rule never appears as a
`SpendLimit`, and an ordinary limit is never answered with `ask` or
`declined`. Which media rules apply and in what order is the owner's
decision; it answers one verdict per request:

```
MediaRule = {
  scope:         "alfonso" | "project" | "workspace" | "overall",
  id?:           string,              // agent, project or workspace id; absent for overall
  covers:        "media" | MediaKind, // every kind, or one
  mode:          "ask" | "limit",     // ask every time, or an amount
  default?:      true,                // the person set no rule; the owner asks
  period?:       "day" | "month" | "once", // with mode "limit"
  limit_nanos?:  integer,             // with mode "limit"
  spent_nanos?:  integer,             // with mode "limit": counted spend plus open
                                      // reservations this period, before this request
  resets_at_ms?: integer              // with period "day" or "month"
}
```

- **ask:** the person decides this one request on a card. Do not spend yet.
  The owner answers `ask` when the deciding rule has `mode: "ask"`, when no
  rule covers the request (then `rule` is `{scope: "overall", covers:
  "media", mode: "ask", default: true}`), and when the request would cross a
  `mode: "limit"` rule (then `rule` is that rule). When several rules ask, the
  owner files one card and names one rule.
- **declined:** the person declined that card. Do not spend.

**[pinned]** `ask` and `declined` follow `pending`'s repeat rule: asking again
with the same `request_id` returns `ask` with the same `card_id` while the card
is open, then `allow` with a hold once approved, or `declined`. A repeat never
files a second card. Approving allows that request beyond the rule that asked;
its spend still counts toward every rule and limit that applies. Period
`once` is a one-off amount: it counts from when the person made the rule and
never resets, so it has no `resets_at_ms`. `MediaRule`'s scope, covers, mode
and period are open on read.

**[pinned]** `ask` and `declined` are only ever sent in answer to a request
carrying `media.use: "alfonso"`. Only spenders on this release send that
member, so older readers never meet those decisions.

**[pinned]** The owner lists `budget-media/v1` in its manifest's capability
`provides` beside `budget/v1` once it evaluates `media` and the media rules.
A spender sends `media` only to an owner that lists it; an owner without it
refuses the member as `malformed`. A spender offers Alfonso media only while
such an owner is running.

## When the owner is absent or slow

**[pinned]** A spender bounds its `budget.verdict` call (routing uses about
300 ms). When no module provides `budget/v1`, the route can't be opened, the
call fails or the bound passes, the spender **proceeds and logs one WARN per
outage**, not one per call. Limits are off until the person sets one, an
owner restart is seconds, and holds already bound a burst; this is the one
window where a set limit is not enforced.

**[pinned]** Alfonso media is the exception: with no rule set, it asks the
person every time, so proceeding without the owner would skip that ask. A
request with `media.use: "alfonso"` never proceeds without a verdict. When the
owner (listing `budget-media/v1`) is absent, its route can't be opened, the
call fails or the bound passes, the spender refuses its caller with
`spend_check_unavailable` (retryable), spending nothing.

## `spend_limit_reached`

**[pinned]** A spender refuses a request it did not send because of a limit
with the code `spend_limit_reached` and this `detail`:

```
{ limit: SpendLimit, card_id?: string }
```

**[pinned]** A spender relays the owner's `limit` unchanged, including any
`reason` it doesn't recognise. An omitted reason means `limit_reached`. For
`totals_unsynced`, the spender must not say "limit reached": the limit may
not have been reached; the totals could not be checked.

`card_id` is present while a card is open. The code means "a spending limit
the person set", never "out of quota", and is never mixed with
`account_pool_exhausted`. Routing returns it on `route.account_for` and on a
`mode: continue` request; a runner turns it into the `spend_limit` pause (the
llm-runner contract); media and search providers return it as their refusal.

## Refusals of the owner itself

`budget.verdict` and `budget.release` refuse with `malformed` (a bad member,
named in `detail.field`) and `not_permitted` (a caller other than a reserved
module principal). `budget.verdict` also refuses `unavailable` (retryable) when its answer
needs a card and the approvals service can't file one; it places no hold and
files no card. A spender treats it like a failed call: for Alfonso media, it
refuses its caller `spend_check_unavailable`, never "limit reached".
