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
through the daemon catalog and asks only while it is listed as running. An
owner that serves `budget.withdraw` also lists `budget-card-wait/v1`; a
spender holds single requests on a card only while the owner lists it, and
otherwise refuses them with `spend_limit_reached` as before. An owner that
accepts a request without an estimate also lists `budget-unpriced/v1`, and
`budget-unpriced-extend/v1` if it accepts one that extends a hold. An owner that
serves the strict placement below lists `budget-strict-placement/v1`, one whose
approvals can cover a run lists `budget-run-approval/v1`, and one that says whether any
limit exists lists `budget-limits-known/v1`. One whose approval of a placement can cover the run
lists `budget-run-approval-placement/v1`, only together with `budget-run-approval/v1`. One that knows
`nothing_sent` lists `budget-release-unused/v1`. An owner that lists `budget-limits-known/v1`
lists `budget-strict-placement/v1`, too (from 0.1.26): a spender that waits because of limits may
ask again after its account or price has changed, and needs a comparison with the earlier question.

**[pinned]** The owner admits reserved module principals only; any other
caller (a local app, a flow) is refused `not_permitted`, because a verdict
places a hold. The apps read limits and spend through the owner's own
read surface, which is not part of this contract.

Each operation is a request whose method is the operation name, with the
params object below.

| Method | Params | Reply |
| --- | --- | --- |
| `budget.verdict` | `VerdictRequest` | `Verdict` |
| `budget.release` | `{hold_id, ended_run_id?, nothing_sent?}` | `{released: bool}` |
| `budget.withdraw` | `{request_id}` | `{withdrawn: bool}` |

Consumers use `decode_verdict_reply`, `decode_release_reply` and
`decode_withdraw_reply` on the raw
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
  est_cost_nanos?: integer, // what the spender is about to spend (or add to the hold);
                            // left out only when the price is unknown; see "No estimate"
  max_cost_nanos?: integer, // the most it can cost, when est_cost_nanos isn't a ceiling
  agent_id?:      string,   // the agent the spend is for, from the spender's route stamp
  project_id?:    string,   // the project, when the spender knows it
  credential_id?: string,   // the sign-in that will pay
  decision_id?:   string,   // routing's account decision id, for the record only
  hold_id?:       string,   // extend this hold instead of placing a new one
  media?:         MediaSpend, // only with kind "media"; see "Media spend"
  card?:          "never",  // file no card for this request; see "No card"
  est_covers?:    "run",    // the estimate is for a whole run; see "An estimate for a whole run"
  strict_placement?: true,  // answer only if the earlier request covers this one; see "Strict placement"
  run_id?:        string,   // the run whose step this is; see "An approval for a run"
  run?:           {runner, run_id}  // only from a router; see "An approval given at the placement"
}
```

**[pinned]** `agent_id` is attribution only. The spender takes it from the
daemon's stamp on the route it was called on (`agent_id`, or
`on_behalf_of_agent` for a worker), never from a request body. A spender that
knows no agent omits it; then only the overall, project and sign-in limits
apply.

**[pinned]** A side chat can be billed to the Fonso it works for (added in 0.1.27). The service then
puts that Fonso and its project into the stamp (`billed_to_parent: true`, subconscious
`docs/scopes.md`). The spender takes them from the scope of the chat's **session**, not from the
route of whoever sends into it, and passes each one only if it's there. The owner of `budget/v1` counts such
spending under the Fonso's, the project's and the sign-in's limits. A hold, an approval or an
allowance for a run that was given for one Fonso and project is never used for another, also not
when the chat came from no Fonso before: the spender's rules for that are `llm-runner/v1` §9.40.

**[pinned]** `request_id` is the hold's **match key** (below), so it is unique
on the computer, not only per spender: each spender takes it from its own id
space. Routing uses its admission id (for a run, the runner's run id); a media
provider uses the request id it mints itself, which its usage records carry
as `budget_request_id`; a pushed usage report uses its own request id.

**[pinned]** Asking again with the same `request_id` depends on the earlier
answer:

- After an `allow` that placed a hold, a repeat returns the same `hold_id` and
  `hold_expires_at_ms` and adds nothing, while that hold is open or once a call
  was matched to it. A spender that lost the hold id (a restart) gets it back
  this way.
- After an `allow` whose hold expired without a call, a repeat is checked fresh,
  as after a release (below). Others may have used up the limit meanwhile, for
  example while the computer slept.
- After an `allow` whose hold the spender released, and with no usage recorded
  for it, a repeat is checked fresh, with the sign-in and the estimate it names
  then. A fresh `allow` places a new hold with a new `hold_id`; releasing the
  old one again answers `released: false`. This happens when the sign-in changes
  before the run starts: the released hold reserves nothing any more.
  A repeat of a request that names the released hold in `hold_id` still answers
  with that hold, so after a release a spender asks again without a `hold_id`.
- After a `refuse`, or an `allow` with no hold, a repeat is checked fresh, so a
  raised or newly set limit takes effect. A fresh `allow` may place a hold under
  that `request_id`.
- After a `pending`, a repeat returns the card's state: `pending` with the same
  `card_id` while it is open, then `allow` with a hold or `refuse` once it is
  answered. A repeat never files a second card. Once the card has been filed
  with Approvals, the repeat also names it in `approval` (below).

**[pinned]** Whose terms count on a repeat (added in 0.1.14): the first
request's. While its hold or its card is open, or once a call was matched to the
hold, the owner goes by the `request_id` alone. It answers with that hold, or with
the card's state and after an approval with the hold that the card approved, and
changes nothing, whatever sign-in, estimate, maximum or `est_covers` the repeat
names, also when the first request had no estimate ("No estimate"). So a
spender that lost the answer in a restart gets its hold back, also when it no longer
knows the terms. Only media spend is bound to its facts, which a person may have
approved: the owner refuses a repeat whose `media`, `est_cost_nanos` or
`max_cost_nanos` differs as `malformed`, naming the member; `credential_id` isn't
one of these facts. In every other case a repeat is a new proposal with the terms
it names, and nothing of the earlier request binds it.

**[pinned]** For media spend the sign-in may come later (added in 0.1.15): a
provider often learns only after its first question which sign-in will pay, and a
limit on that sign-in has to hold all the same. The owner checks a repeat with
`kind: "media"` that names a `credential_id` which the hold isn't bound to yet, or
another one, against the limits of that sign-in with the whole amount that the hold
reserves. With room it binds the hold to that sign-in, or places it now if the
earlier `allow` had none. Without room it answers `refuse` with that limit, never
with a card, and the hold stays as it was until it is released. A repeat without
`credential_id`, or with the one that the hold is bound to, changes nothing. For
every other kind a `credential_id` on a repeat changes nothing either: there a
spender names the sign-in of a step when it extends the hold, or releases the hold
and asks again when another sign-in will pay for all of it.

**[pinned]** Asking with zero (added in 0.1.14): a spender that never knew the
terms, for example a runner whose hold routing placed, asks with the same
`request_id` and `kind` and `est_cost_nanos: 0`. If there is no such hold or card,
that is a new proposal for zero: a hold it places reserves nothing until a step
extends it, never what an earlier request reserved. With `card: "never"` it files
no card, so a cleanup can ask this way, too. A spender that knows its terms sends
them and doesn't ask with zero first, or the hold for zero would answer it.

**[pinned]** A cleanup that lost the hold's id (added in 0.1.16): while a card for
the same `request_id` is still open, a request with `est_cost_nanos: 0`,
`card: "never"` and no `credential_id` is answered `refuse` and leaves that card
with its amount as it is, also after a restart of the owner. In every other state
it follows the paragraph above: it returns the hold, takes up an approved card, or
places a hold for zero. Every owner that declares `budget-run-estimate/v1` keeps
this rule, so a spender may rely on it when it sees the group. An older owner may
grant such a request and drop the open card: there a spender releases a hold by its
id, and leaves the request out when the id is lost.

An extension (`hold_id` set) carries its own `request_id`, for example
`<run id>:step-<n>`; a repeat of that extension adds nothing and returns the
hold. Priced spend still matches the hold by the `request_id` it was placed
under, never by an extension's.

**[pinned]** (added in 0.1.18) The `request_id` of an extension stands for exactly
one target: the run and its step, the sign-in that pays (`credential_id`, or that
none is known), and the hold. A run can come back to a paused step under another
sign-in or with another hold. That ask is for another target, so it carries another
`request_id`; a repeat always names the target it named before.

- The spender makes the id from the target, so that a restart arrives at the same one
  without a stored counter, and going back to the first sign-in repeats the first ask:
  for example `<run id>:step-<n>:<digest>`. The digest covers the run id, the step, the
  `credential_id` and the `request_id` of the hold, each with its length in front, and
  says it apart when there is no `credential_id`. A spender that can replace a hold under
  the same `request_id` puts the `hold_id` in, too. The limit of 128 characters holds;
  a run id that doesn't fit stands only in the digest. The owner reads nothing out of
  the id.
- What was granted for the earlier target stays reserved until its bill comes or the
  hold ends. The spender doesn't have to prove that nothing was sent.
- Before it asks for the new target, the spender withdraws (`budget.withdraw`) each
  question that it knows to be open for the earlier one. A question that it lost in a
  crash, or that an older owner can't withdraw, expires. An approval never moves to
  another target because of an id.
- An id that a spender made before it knew this rule isn't repeated once the spender can't
  tell that the hold is still the same. It withdraws the question that it knows under
  that id and asks for the step under an id made as above. What was granted before stands
  on its own hold.

```
Verdict =
  | { decision: "allow",    hold_id?: string, hold_expires_at_ms?: integer, limits?: "none" | "set" }  // limits: see "When the owner is absent or slow"
  | { decision: "refuse",   limit: SpendLimit }
  | { decision: "pending",  limit: SpendLimit, card_id: string, approval?: ApprovalCard, card_expires_at_ms?: integer }
  | { decision: "ask",      rule: MediaRule, card_id: string, approval?: ApprovalCard, card_expires_at_ms?: integer }  // see "Media spend"
  | { decision: "declined", rule: MediaRule, card_id: string, approval?: ApprovalCard }  // see "Media spend"
  | { decision: "placement_mismatch" }  // only to a request with strict_placement
  | { decision: "wait", retry_after_ms: integer }  // only to a spender that reads it, see "When earlier spending isn't added up yet"

ApprovalCard = {
  elicitation_id: string   // the Approvals card on this computer, e.g. "el_2842"
}

SpendLimit = {
  scope:        "alfonso" | "project" | "overall" | "sign_in",
  id?:          string,    // agent id, project id or credential id; absent for overall
  period:       "day" | "month",
  limit_nanos:  integer,
  spent_nanos:  integer,   // counted spend plus open reservations this period, before this request
  held_nanos?:  integer,   // the part of spent_nanos held by open reservations; absent from an
                           // owner that doesn't say
  resets_at_ms: integer,   // when this period ends
  reason?:      "limit_reached" | "totals_unsynced" | "declined"
}
```

Readers keep a scope, period or reason they don't recognise as an unknown
value and still decode the rest of the reply, so a later release can add
values without every reader updating first. The same holds for a member that a
reader doesn't know: it ignores the member or passes it on, and it never throws
an answer away because its own encoding of it looks different.

**[pinned]** Some published spenders don't follow that rule yet: they drop the
whole detail when it has a member that they don't know. So the owner sends the
members that came after the first public release, today only `held_nanos`, to a
spender that names `open-spend-limit/v1` in the `consumer_capabilities` of its
`route.open`, and leaves them out on every other route. A spender names it when
every reader of a `SpendLimit` behind that route ignores or passes on unknown
members, those included to which it hands the limit in an answer of its own. A
later optional member of `SpendLimit` needs no new word. Causes beside a
limit have a word of their own (`causes/v1`, in the `cortexkit-causes` contract).

`resets_at_ms` is the end of the limit's period, not the time at which a refused
request goes through. Money that is only set aside (`held_nanos`) comes free
earlier, when its run ends, so a spender asks again before that and an app
doesn't promise the end of the period as the time when work goes on.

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
  - `declined` (added in 0.1.36): a person answered no to the card of this very
    request. The rules are under "A person's no" below.
- **pending:** a card asks the person, because the at-limit setting is "card"
  (the preset of the strictest safety level, Locked). Do not spend yet. "Allow this once" on the card
  allows that one `request_id` beyond the limit.

**[pinned]** `limit.reason` is set only on a `refuse` verdict and its relayed
`spend_limit_reached` detail, never on a `pending` verdict. A `pending` answer
is never final. A run pauses and asks again with the same `request_id`. A
single request that its caller waits on, such as a search or a connector call
made as a tool call, waits on its card in that same call (below). An approval
binds only to its card's `request_id`, except as "An approval for a run" says, and
an approval nobody asks for again expires with the card.

### A person's no

A card is a question about one request. When the person answers "Don't allow", what asked ends; it doesn't wait for
room under the limit, because the person would find it sent and paid for days later.

- **[pinned]** The owner answers every repeat of a declined `request_id` with `refuse` and `limit.reason: "declined"`, also with
  `card: "never"` and after a restart of its own, for as long as the limits stay as they are. After the person has changed a limit it
  checks the request fresh.
- **[pinned]** Only an answer counts. A card that ran out, was withdrawn, or that nobody could be shown is no `declined`.
- **[pinned]** The no covers this request and nothing else: not another step, not another run, not the next message in line, and
  not another key. Each of them is checked as if there had been no card.
- **[pinned]** A spender ends the work that this request was for, and relays the `limit` unchanged. It doesn't wait, doesn't look for
  another key, model or provider, and doesn't ask again under a new `request_id` by itself. The person may start the same work again on purpose; that
  is a new request with a card of its own.
- **[pinned]** Nobody says "the limit is reached" for it. The cost of this request wasn't allowed.
- A spender that doesn't know the value treats it like any reason that it doesn't know. No capability guards it: a run of
  such a spender waits as at a full limit, and nothing is paid.

### No card

**[pinned]** `card: "never"` asks the owner to file no card for this request.
Where the owner would answer `pending`, it answers `refuse` with the same
`limit` instead and places no hold. Every other answer is unchanged: `allow`
and its hold, `refuse`, `budget.release`, and priced spend matching the hold
by `request_id`. If a card for that `request_id` is already open, it stays open
and unchanged. A repeat with the same `request_id` is checked fresh, as
after any `refuse` other than `declined`. Without `card`, the owner's at-limit setting decides, as
before.

A spender sends it when nobody waits on the answer, or when it has a cheaper
fallback, so a card would only interrupt the person: background indexing, or a
memory search that falls back to keyword search. Embedding and rerank calls
both use `kind: "embedding"`.

- **[pinned]** `refuse` may carry `would_ask: true` beside `limit` (added in 0.1.32).
  An owner sends it only on a refusal of a question with `card: "never"`, and
  only when the same question without `card` would be answered `pending` at
  this moment. It opens nothing and promises nothing: asked without `card`, the
  question is judged anew. Its absence says nothing, because an older owner
  never sends it. Only `true` counts; a reader takes any other value as absent.
  It stands on the verdict, never in `limit` or in `spend_limit_reached`.
- **[pinned]** `card` is an open string with one defined value, `"never"`. An
  owner refuses any other value as `malformed`, so a later value is added
  deliberately, readers first.
- **[pinned]** `card` with `kind: "media"` is refused as `malformed`. Media
  spend has its own rule and ask flow ("Media spend").
- **[pinned]** Readers first: `VerdictRequest` is a closed object, so an owner
  decodes `card` before any spender sends it. A spender sends it only after
  the owner on its computer runs a build that decodes it.

### Another key at a key's own limit

A person can give each paid key a limit of its own. When one key has reached its limit and another
one still has room, the work goes on with the other key, and nobody is asked. It stops, or asks,
only when no key has room. (Added in 0.1.29.)

- **[pinned]** A `refuse` is **the key's own limit** when `limit.scope` is `sign_in`, `limit.id` is the
  `credential_id` of this very question, and `reason` is absent or `limit_reached`. The id matters: a hold
  counts toward every key that it ever named, so an extension that names key B can be refused by
  the limit of key A.
- **[pinned]** Every other limit is a **wider** one here. It holds for each key alike, so it ends the search for another key,
  and the key that was asked about doesn't count as full. The owner names only the first limit that a request
  crosses, a key's own before those of the agent, the project and the computer. So the first key can be
  refused by its own limit and the next one by a wider limit.
- **[pinned]** `declined` ends the search and the work, also when `limit` names a key: the person said no to the cost, not to the key.
- **[pinned]** `totals_unsynced`, `wait`, `pending` and an owner that is away say nothing about a key's own limit. The
  spender keeps to their own rules and to its key, and looks for no other one.
- **[pinned]** A spender that may use another key for the same work asks with `card: "never"` first. Otherwise the at-limit
  setting "card" would ask the person although the work can go on. An approval that the person gave for the run lets such a step through
  as ever, because `card` only turns a new card into a `refuse`. While a card of this work is open, it looks for no other key; it waits
  for the answer or withdraws the card first.
- **[pinned]** When a key is refused by its own limit, the spender asks for the next one. When the search ends without a key, it asks
  once more, without `card`: for the key that a wider limit refused, because its own limit isn't in the way, or, when every key was
  refused by its own limit, for the one that it would have used first. A run that is already going asks for its present key in both
  cases (`llm-runner/v1` §9.41). That answer counts: `allow`, `refuse`, or `pending`
  with one card. The card names the `limit` of the answer and may name further ones that the request crosses; an owner that names only one can
  ask about the next one afterwards. A spender that wants no card at all leaves this question
  out. For it the refusal stands that ended the search: the wider limit's, or the first key's when every key was full.
- **[pinned]** Which keys are "for the same work" is up to the spender's own contract. A key that a person or a caller
  has pinned is never left. For a model it is another key of the same provider for the same model and service
  tier (`routing/v1` §9.1.5). For a search, a key usually belongs to another search service, and the next service of the
  person's order counts, unless the request names one.
- **[pinned]** `card: "never"` isn't accepted for media ("No card"). A media provider with a second key goes to it only
  after a `refuse`; on `pending` and `ask` the card stands.
- **[pinned]** After a `refuse` the same `request_id` may name another `credential_id` ("Whose terms count on a repeat"). After an `allow` or a
  `pending` it stands for that key: asked with another one it can answer `allow` with the earlier key's hold. So before each
  question the spender stores which key it asks about and whether a card was allowed, and after a lost answer
  or a restart it repeats exactly that question before it asks anything else. Asking for several placements under one `request_id` is
  allowed only with `strict_placement: true`, at an owner that lists `budget-strict-placement/v1`. Without that a spender gives each key a
  `request_id` of its own, or doesn't look for another one. An extension of a hold carries another `request_id` for each key.
- **[pinned]** A `refuse` to a question with `card: "never"` doesn't say whether a card is open. Only what the spender stored says that.
- **[pinned]** What the first key's hold still reserves counts toward the wider limits until its release has taken effect, up to two
  minutes. A search can therefore end at a wider limit although the work would just have fitted, never the other way round.
- **[pinned]** `keys_exhausted: true` beside `limit` in the `detail` of `spend_limit_reached` says that every key that the
  request could have used was refused by its own limit. Only a module that knows the answers for all of them says it, or one that passes such
  a statement on. Nobody says it after a wider limit, or after an answer that didn't come, couldn't be read or was `wait`. Its
  absence means "not known", never "there is another key". It is sent only on a route that named `spend-keys-exhausted/v1` in its
  `consumer_capabilities`, because some published readers drop a detail with a member that they don't know.

### No estimate

**[pinned]** A spender leaves `est_cost_nanos` out when it can't know the
price, for example while the model list is withdrawn. Absent means unknown,
never zero, and a spender that knows a price always sends it.

- **[pinned]** The owner checks every limit that applies as it stands. If one
  is already reached, it answers as it does for a request with an estimate:
  `refuse`, or `pending` when the at-limit setting asks the person. Otherwise it
  answers `allow` with a hold. It can't tell whether this one request crosses a
  limit, so a limit can be passed by one such request at a time per spender.
- **[pinned]** The hold is open but reserves nothing. It is matched, released
  and expired like any other hold, and the priced usage report is what counts.
  If it expires with no usage report, the owner records spend of unknown
  amount and adds nothing to any total.
- **[pinned]** Such a request carries no `max_cost_nanos` or `media`; the owner
  refuses each as `malformed`, naming it. While the hold is open, a repeat with
  the same `request_id` that names an estimate gets the hold as it is, still
  without one; an estimate comes with the steps that extend it. (Until 0.1.14
  such a repeat was refused `malformed`.)
- **[pinned]** With `hold_id` it extends that hold, for example by a run's step
  that can't be priced. The owner checks the limits as above and reserves
  nothing for the step. The hold keeps what it already reserves and stays open
  as after any extension. Steps with and without an estimate can follow each
  other on one hold, each under its own `request_id`, also when the hold was
  placed without one.
- **[pinned]** If a hold that has both kinds expires with no usage report, the
  owner records spend of unknown amount. Its estimates count only as for any
  hold: when a paid call was reported for it that the owner can't price.
  Silence alone means that nothing was bought, and a report that comes later
  is still matched and counted.
- **[pinned]** Readers first: a spender sends it only while the owner lists
  `budget-unpriced/v1`. An older owner refuses it as `malformed`. Without that
  capability the spender proceeds as for an absent owner ("When the owner is
  absent or slow"). It adds `hold_id` only while the owner also lists
  `budget-unpriced-extend/v1`; otherwise the owner refuses `hold_id` as
  `malformed`, and the spender places a separate hold for that step and
  releases it when the step ends.

In Rust it is a type of its own (`UnpricedVerdictRequest`), and only
`decode_verdict_ask` returns it. `validate_verdict_request` still refuses a
missing estimate, so an owner that hasn't added support never reads zero.

### An estimate for a whole run

**[pinned]** `est_covers: "run"` (added in 0.1.13) says that `est_cost_nanos`,
and `max_cost_nanos` beside it, are for everything the run will cost and not
only for its next step. Absent means what always held: the estimate is for the
next step. A router knows what such a task costs on average and wants it
reserved when the work starts, but that amount must not be added to the
estimates of the steps that follow.

- **[pinned]** The hold then reserves the larger of two amounts, neither below
  zero: the run's estimate less what its priced calls have cost since the hold
  was first granted, and the sum of the estimates of its steps that have no
  price yet. So a run that cost more than its estimate reserves only its
  unpriced steps.
- **[pinned]** It stands only on a request that places a hold. With `hold_id`,
  without `est_cost_nanos` or with `media`, the owner refuses it as
  `malformed`, naming `est_covers`. Steps extend the hold as before, without it.
- **[pinned]** It is an open string with one defined value, `"run"`; an owner
  refuses any other value as `malformed`. On a repeat the first request's
  value stands (see the repeat rules above).
- **[pinned]** Readers first: a spender sends it only while the owner lists
  `budget-run-estimate/v1`. Without that capability it sends the estimate of
  the first step.

### Strict placement

**[pinned]** `strict_placement: true` (added in 0.1.17) is for a router that places a
hold for somebody else's request and may ask twice, for example after a restart. A
repeat goes by the `request_id` alone (above), so an earlier approval would otherwise
let through a request that now goes to another sign-in or costs more. With the member
the owner compares first, before it changes anything:

- **[pinned]** If the owner knows this `request_id` with an open hold, an open or
  approved card, or a call that was matched to it, the earlier request must cover the
  new one: the same spender, `kind`, `credential_id`, `agent_id`, `project_id` and
  `est_covers` and `run`, both with an estimate or both without, and neither amount higher than
  before. An absent `max_cost_nanos` counts as the estimate; for every other member absent
  and present are different. An approval covers what its card said. What the owner's record
  of the earlier request doesn't say, for example the `kind` of an old hold, counts as
  different.
- **[pinned]** A `request_id` that the owner knows from something else than a placed
  hold of a model, for example from a step that extended a hold or from a media call,
  never covers the new request, also where a plain repeat would be checked fresh.
- **[pinned]** While a person's no to a placement under this `request_id` counts, the answer is
  that refusal, whatever else the owner knows of the `request_id`. A no to a step's extension
  isn't one to a placement.
- **[pinned]** If it covers the new one, the answer is that of any repeat. If not, it is
  `{decision: "placement_mismatch"}`: no hold, no approval used up, no card filed or
  closed, nothing extended and nothing tidied up, not even a hold that has expired.
- **[pinned]** If the owner knows nothing of the `request_id`, or only what a repeat would
  check fresh, it is an ordinary first request.
- **[pinned]** `placement_mismatch` is not permission to spend and says nothing about the
  earlier request's hold or card, which may be in use. The spender starts nothing, and it
  neither releases nor withdraws because of this answer. Asking again with the same
  `request_id` meets the same answer; only a new request, which a person or a caller
  starts, is a new proposal.
- **[pinned]** It stands only on a request with `kind: "model"` and without `hold_id`; the
  owner refuses it elsewhere, and any value but `true`, as `malformed`, naming
  `strict_placement`. Priced and unpriced requests may carry it. A runner's own
  steps don't: they go by the hold.
- **[pinned]** Readers first: a spender sends it only while the owner lists
  `budget-strict-placement/v1`, and no other request is ever answered
  `placement_mismatch`.

### An approval for a run

**[pinned]** Without `run_id`, "Allow this once" covers one `request_id`: a run that pays
for each step would ask the person at every step. With it (added in 0.1.17) the owner may
let one approval cover later steps of the same run, up to the extra amount that the card
named.

- **[pinned]** `run_id` is the runner's own id of the run that takes the step, 1 to 512
  Unicode scalar values without control characters. It stays the same for the whole run,
  through a pause, a restart, another sign-in and a new hold. A side question, a worker's
  run and a warming request are runs of their own, or name none. It is never read out of
  `request_id` or `hold_id`, and one is never made up from them: a run can have several
  holds, and a hold says nothing about its run.
- **[pinned]** Only the runner that takes the step names it, for a `kind: "model"` request
  that names the `credential_id` that pays. A router that places a hold for a run leaves it
  out and may send `run` instead ("An approval given at the placement"). The owner refuses it on any other kind as `malformed`, naming `run_id`.
- **[pinned]** The owner keeps the approval for that spender and that `run_id` on this
  computer. What it covers (one limit, one sign-in, an amount) is its own rule, and the
  card says it. A step that isn't covered is asked as before, with a card of its own. No
  answer says whether an approval was used: `allow` is `allow`.
- **[pinned]** (added in 0.1.18) While the run's question is open, another `request_id` of
  the same run that needs the same question gets `refuse`. It gets no second card, and
  never the `card_id` or the `approval` of the other step. A later repeat is judged by
  itself.
- **[pinned]** The runner tells the owner when the run has ended for good:
  `ended_run_id` on the `budget.release` of its last hold, never on a release that
  makes room for another hold, before a pause or before a restart. The approval ends
  with it. A run whose last hold is gone already sends nothing more; the owner also ends
  an approval when it reads the run's end in the runner's records, and at the end of the
  limit's period.
- **[pinned]** Readers first: a spender sends `run_id` and `ended_run_id` only while the
  owner lists `budget-run-approval/v1`. Without it each approval covers one request, as
  before.

- **[pinned]** (added in 0.1.19) A step's `request_id` that was once asked with `run_id` stays with
  that caller, run, sign-in and hold. A repeat that names another one of them breaks the rule above
  that a repeat names the target it named before: the owner answers `refuse` with the limit it saved,
  and changes nothing. That differs from "Whose terms count on a repeat", which stays as it is for
  a request without `run_id`. Leaving a member out is no contradiction: a spender that lost its terms
  still gets its hold back.
- **[pinned]** (added in 0.1.19) When the owner can't tell whether an expired or released placement of a
  run was used, because its books and the runner's records don't agree yet, it answers `refuse` while a
  limit covers the request, never a fresh `allow`.

**An approval given at the placement** (added in 0.1.33). At a limit the person would otherwise answer one
card for the router's placement and another one at the run's second step.

- **[pinned]** `run: {runner, run_id}` on a placement names the run that this hold is for: `runner` is the module id of the
  runner, as the service attested it to the router, and `run_id` the runner's own id, which it names on every step of the run. Both are
  required, with the bounds of a module id and of `run_id` above. The router takes the id from the runner and never makes one up.
- **[pinned]** The owner takes `run` only from the module that serves `routing/v1`, on a `kind: "model"` request that places a
  hold and names the `credential_id` that pays. It stands never beside `hold_id`, `run_id` or `est_covers`, and may stand beside
  `strict_placement`. Anything else is refused as `malformed`, naming `run`.
- **[pinned]** The owner may then offer the approval for a run on this card, as at a step. It counts for that runner and that
  `run_id`, exactly as if the run's own step had been approved, and ends in the same ways. The run's steps are asked as
  always; nothing in them says where the approval came from.
- **[pinned]** A hold that is **released** before the run has used it takes this approval with it, whoever releases it, because
  nobody else would say that such a run has ended. Used means that a step extended the hold or that a call of the run was
  matched to it. A hold that merely expires doesn't end the approval: the first step doesn't ask, and it may still be running
  or be billed later.
- **[pinned]** `run` is part of the question. An ordinary repeat that names another run, or leaves it out, keeps the terms of the
  first one; a strict one gets `placement_mismatch`.
- **[pinned]** Readers first: a router sends it only while the owner lists `budget-run-approval-placement/v1`, and only when the runner
  named its run (`routing/v1` §9.1.6).

- **[pinned]** (added in 0.1.19) A runner that resumes a paused run looks its placement up first, with zero and
  `card: "never"`. While an unexpired card of a step of that run targets the expired hold, open or approved
  and not used yet, the owner answers that lookup with the hold as it was, instead of checking it fresh:
  a new hold would leave the card without its target. The answer opens nothing again and reserves nothing, it
  is no permission to spend, and it doesn't use the card. Only the ask for the step does.
  The lookup names the `request_id` of the placement, never the step's: the owner may not know the step
  yet, and would allow it for zero. It leaves out `credential_id`, `run_id`, `hold_id` and `est_covers`: with
  a sign-in, zero is a proposal that may place a new hold. The ask for the step follows with its own
  `request_id`, its terms and the hold that the lookup returned.

### The Approvals card

**[pinned]** `card_id` is the owner's own name for the card. It is not the
Approvals card, and it keeps its sameness rule: the same `card_id` while the
card is open. The owner files the card with Approvals after it answers, so the
first `pending` or `ask` has no Approvals card yet. Once Approvals has accepted
the filing, the owner adds `approval: {elicitation_id}` to every later answer
for that card, `declined` included; before that, `approval` is absent. A
spender that shows or forwards a link to the person's card (for example
`awaited_work.approvals[].cardId`) uses `approval.elicitation_id`, never
`card_id`, and sends no link while `approval` is absent. To learn it, the spender
asks again with the same `request_id`, no more than once every 2 seconds while
it waits. A changed request gets a new card, so both ids change. `approval` is
never present on `allow` or `refuse`. Readers ignore it until they need it, so
owners may send it before every spender reads it.

**[pinned]** `card_expires_at_ms` (Unix time in milliseconds, added in 0.1.13)
stands on `pending` and `ask` only: until then the card can still be answered.
It is the card's own end at Approvals as the owner knows it, and it never moves
on a repeat of the same `request_id`. It is absent while the card has not been
filed yet, and from an owner that doesn't state it. After that time an
unanswered card counts as denied: a repeat answers `refuse` (after `pending`)
or `declined` (after `ask`). A spender may use the time to forget a question
that nobody will answer, or to tell the person until when the work waits. It is
not an answer: a card can be answered or taken back earlier, and only the next
reply says so. A clock that differs between the two sides changes when a
spender forgets, never what it may spend. Readers ignore the member until they
need it.

### A single request waits on its card

**[pinned]** On `pending`, the spender keeps exactly the request the verdict
priced: its arguments, the provider it was routed to and the estimate. It asks
again with the same `request_id` about every 2 seconds, for at most 180
seconds from the first `pending`, and keeps the call alive meanwhile. The
tool declares a reply deadline that covers the wait, so a runner does not end
the call first.

- `allow` runs the stored request once. `refuse` refuses the call at once with
  `spend_limit_reached`, and nothing stays resumable.
- When 180 seconds pass with the card still open, the spender ends the call
  with `spend_approval_pending` (below) and keeps the stored request. Ending
  the wait is not a withdrawal: the card stays open until the person answers
  or it expires.
- The caller resumes by calling the same tool again with only `resume_id`. The
  spender accepts a resume only for the same agent, arriving through the same
  runner principal (the daemon's stamp on the route the call came in on), and
  asks again with the original `request_id`: `allow` runs the
  stored request once and forgets it; `pending` waits again for at most 180
  seconds; `refuse` or an expired card refuses the call and forgets the
  request. A resume never runs a new request, a new request never consumes a
  stored one, and two resumes of one id run the request at most once.
- A resumed request goes to the provider the person approved. If that
  provider can no longer serve it, the resume refuses and releases the hold. It
  never re-routes to a different price.
- The stored request survives a spender restart and lives until it runs, is
  refused, or its card expires.
- When the caller cancels a waiting call, the spender withdraws the card with
  `budget.withdraw` and forgets the request, because the person stopped the
  work.
- The owner files one card whose wording covers both moments, for example:
  "Allow once runs this search. If the agent has stopped waiting, it runs
  when the agent resumes it." The card's content never changes while it is
  open, because changing it would re-file it and lose its tie to the
  `request_id`. Approving never runs a different request.
- `budget.withdraw` loses to an answer that settled first: the reply is
  `withdrawn: false` and the answer stands.

**[pinned]** Work that cannot pause (a live call, live dictation) ends
cleanly at a refusal or a pending card instead: the call explains in one
sentence why spending stopped and hangs up, with its usage recorded and its
transcript delivered; dictation ends keeping its text.

### Holds

**[pinned]** A hold reserves what it stands for minus the priced spend matched to
it, never below 0. Matched priced spend counts as spend. A new hold stands for its
estimate. Passing `hold_id` adds `est_cost_nanos` to that hold; a runner extends its
run's hold before each step, a live call each minute.

**[pinned]** An extension always reserves the whole new estimate, also when an earlier
step cost more than expected (changed in 0.1.20; before, the overrun was taken from it):
the owner starts from the higher of what the hold stood for and what has been matched to
it, then adds the new estimate. The owner may do the same afterwards for an extension that
came after a late bill's time. It promises nothing about spending that was never reported
or that has no time. A hold for a whole run ("An estimate for a whole run") keeps its own
rule.

**[pinned]** A continuation that moves a run to another account passes the run's `hold_id` (with its own `request_id` and the
new `decision_id`), and the hold stays one hold under its original match key.
If the owner no longer knows a hold it is asked to extend (after a restart),
it places it again under that id rather than refusing.

**[pinned]** A hold belongs to the owner that gave it (added in 0.1.24). Whoever stores a
`hold_id` stores the owner's module id beside it, as the route names it, and sends the id to
that module only. If another module serves `budget/v1` later, the stored hold is dropped: it
reserves nothing there, it's never extended or released there, and the next question goes
without `hold_id`. A module that hands a hold on to another one, as routing does to a runner,
names the owner with it. A stored hold without an owner is `astrocyte`'s, because no other
owner had been released before this rule. The same goes for a stored approval that was still
`pending` (added in 0.1.26). A question that got no answer has no owner to look up.

**[pinned]** Work that extends a hold, such as a run or a live call, never goes on at another
owner (added in 0.1.25). A hold binds it to the owner that gave it, and so does an approval that
it waits for (`pending`), so the spender stores the owner with both. If another module serves
`budget/v1` when the work needs its next answer, the work ends there with
`spend_check_unavailable`, and nothing more is spent. What is finished stays. New work, with a
match key of its own, asks the owner of now. The same goes for going back to an earlier owner: a
key that it knows would bring back its old hold, card or approval, and no answer says whether it
was decided for this step.

- An owner that is only away, for example while it restarts, isn't another one: the work waits
  for it.
- A question without an answer binds nothing. It is asked again, and the owner of now answers it.
- The spender releases the old hold if its owner still answers; otherwise it expires there.

**[pinned]** The owner matches priced spend to a hold by the hold's match key,
the `request_id` it was placed under. A runner's spend facts carry the run id
(routing's admission id for the run, across account moves), a media provider's
usage records carry the request id it mints itself as `budget_request_id`,
and a pushed usage report carries the `request_id` it was allowed under.
The hold may have been placed by a different module than the one reporting the
usage (routing places a run's hold; the runner reports its spend), which is why
the key is unique on the computer.

**[pinned]** An `allow` that carries `hold_id` carries `hold_expires_at_ms`, too (added in
0.1.34; owners always sent both). The time can lie in the past when the answer repeats a
hold whose call is recorded already. A spender takes it as it stands and doesn't treat it as an
error. A spender that meets a hold without an end counts it as open for at most 24 hours.

**[pinned]** An unmatched hold expires at `hold_expires_at_ms`. A reservation
still open at expiry (a paid call the owner cannot price) is recorded as
counted spend for its period, so unpriced paid spend counts at its estimate.

**[pinned]** `budget.release` stops further extensions of a hold; the spender
calls it when it ends without spending its estimate. The reservation stays
until matched priced spend covers it or two minutes pass, then drops, because
pricing lags the call. Releasing an unknown hold answers `released: false`.
`ended_run_id` says that the run is over ("An approval for a run"); it counts also when
the answer is `released: false`.

**[pinned]** (added in 0.1.35) `nothing_sent: true` says that no request under this hold
has gone to a provider. The reservation then ends at once, not after two minutes, so a
person who stops a message and asks again near a limit doesn't meet the price twice, and a
router that goes on to another key doesn't count both. The spender says it only when it
knows it: a router for a hold that it takes back before it has answered the runner, a
runner that never handed the account to the program that sends. Otherwise it leaves the
member out. A priced record that matches the hold all the same counts as spend, as after
every release. A spender sends the member only while the owner lists
`budget-release-unused/v1`, also when it repeats a stored release: an older owner refuses
it as `malformed`, and the hold would stay reserved.

## `budget.withdraw`

```
WithdrawRequest = { request_id: string }
WithdrawReply   = { withdrawn: boolean }
```

**[pinned]** Withdraws the open card the calling spender's request filed under
`request_id`. The approvals service withdraws the card, and a later ask with
that `request_id` is checked fresh, as after a `refuse`. `withdrawn: false`
means no open card exists for that id from this spender: it was already
answered, expired or withdrawn, or never filed. Asking again is safe. Only the
spender whose ask filed the card can withdraw it.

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
  output_facts?: OutputFacts    // the same in numbers, for a card in another language
}
OutputFacts = {                 // each member only when it is known
  count?, duration_ms?, characters?, width?, height?: integer, 0 to 2^53 - 1
  format?: string               // a MIME type, at most 100 characters
}
MediaKind = "image" | "video" | "speech" | "transcription" | "music"
```

**[pinned]** `media` is allowed only with `kind: "media"`; elsewhere the owner
refuses `malformed` with `detail.field` `media`. A `kind: "media"` request
without `media` is the stack's own use, as before. `MediaKind` and `use` are
open on read: the owner refuses a value it doesn't know as `malformed`, and
other readers keep it as an unknown value.

**[pinned]** `output_facts` (from 0.1.28) goes only to an owner that lists
`media-output-facts/v1`, because an older one refuses a member it doesn't know. They only
choose the words of a card: no amount, limit or rule depends on them, and `output` stays
required and counts where they are missing. A reader ignores a member it doesn't know and
leaves out one that it can't read. A repeated request that differs only in `output_facts` is
the same request, and the first ones stay on the card.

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

A limit that a person set also holds while the owner is away: during an update, after a crash, or
while a lost computer's data comes back. Whoever set no limit notices nothing. Before 0.1.21 a
spender went on without the check in every case.

**[pinned]** A spender bounds each `budget.verdict` call (routing uses about 300 ms). The owner is
**away** when the spender gets no readable verdict: the route can't be opened, the bound passes, the
call fails, the owner refuses it with an error (`unavailable`, `malformed`, `not_permitted` or
another one), or the reply can't be decoded. None of these is a permission by itself; the table
below decides. What a readable verdict said about the same `request_id` before (a refusal, an open
card, `placement_mismatch`) stands until another readable one replaces it.
A spender needs no lasting record of it for each request: after its own restart, the word for the
kind (below) decides, which the refusal or the card has set to `"set"`, and an open card stays with
whoever kept it.

**[pinned]** **Does a limit exist?** (added in 0.1.21) An owner that lists `budget-limits-known/v1`
adds `limits` to every `allow` on a route whose spender names `limits-known/v1` in its
`consumer_capabilities`:

- `"none"`: right now no limit or media rule of any scope, sign-in or period could apply to a question
  of this `kind` on this computer, those that came from the person's other computers included. The
  owner says it only when it read all of them, never before its first complete view of the settings.
- `"set"`: every other case. A reader takes an unknown word, and an `allow` without the member, as
  `"set"`.

It is a fact about the person's rules and says nothing about this request. A hold is no substitute
for it: an `allow` without a hold still doesn't mean "no limit".

**[pinned]** The spender keeps the last word for each `kind` that it asks about, also over its own
restart:

- `refuse`, `pending`, `ask` and `declined` show a limit or a rule, so they set the word to `"set"`
  as an `allow` with `"set"` does.
- `"none"` counts only as the answer to a question that was asked after the last `"set"` arrived. An
  answer that was on its way meanwhile doesn't clear it.
- If it never got a word from such an owner, the word is `"set"`.

A person can set their first limit in a moment in which nobody asks. Then a spender learns it with
its next question, and an outage before that still counts as `"none"`.

**[pinned]** **What a spender does while the owner is away:**

| What the service's catalog says | What the spender does |
| --- | --- |
| A module that provides `budget-limits-known/v1` is installed and not switched off (`configured_enabled` isn't `false`), whether it runs or not | The last word decides: go on with `"none"`, wait with `"set"`. |
| There is no such module, and `catalog_complete` is `true` | Go on. Nobody keeps limits there, the person switched the owner off, or it is older and behaves as before 0.1.21. |
| `catalog_complete` is absent | Go on. The service is older and can't say what is installed. |
| `catalog_complete` is `false`, or a module without a known declaration is just starting (`starting`, `restarting`), or the service doesn't answer | As for the last of the three answers above that it got, also before its own restart. Without any, wait. |

A module that doesn't run stays in the catalog with what its manifest provides, so one question
answers all of this. The service asks a module that never ran for its declaration, too. Where even
that failed and the module is `failed`, `stopped` or `disabled`, it doesn't count as the owner: it
never kept a limit here. The question is `catalog_snapshot` in the Rust client, or `find_provider` from
`subc-client-rs` 0.52.39 on. Before that version, `find_provider` answers `Unknown` in the last two
rows of the table, which ask for opposite things. When the spender goes on, it logs one
WARN per outage, not one per call.

**[pinned]** **Waiting** means asking again with the same `request_id` and the same terms, after one
second at first and at most 15 seconds apart, and at once when the catalog says that the owner runs
again. Nothing is spent meanwhile. How long depends on who waits:

- **A new question** (a message, a media job, a search, an embedding): up to **60 seconds** from the
  first try, and less where the caller's own request ends sooner, such as a tap that starts a call.
  Then the spender refuses its caller with `spend_check_unavailable`, retryable. Whoever called may
  ask again later.
- **Work in progress:** a run that has finished a model step doesn't fail for this. It pauses and goes on
  by itself as soon as the owner answers, without a limit in time. A run that ends at a
  spending limit instead of waiting (the runner contract, `on_spend_limit: "refuse"`) keeps to the 60 seconds.
- **Something that already runs** and is asked about in between, such as a live call or a stream: it
  goes on for up to **5 minutes** after its last answered question. Then it ends as at a limit, with
  `spend_check_unavailable`.
- **A model request that was allowed** is never cut, and its bill counts when the owner is back.
- **With a fallback:** a spender that would take a cheaper way at a limit takes it at once.

Only one spender waits for one request: the one that was asked by the person, the app or the agent.
A spender in the middle, such as routing, tries once and answers `spend_check_unavailable`,
retryable; the runner that asked it does the waiting. `budget.release` and `budget.withdraw` are never waited
for.

**[pinned]** (added in 0.1.31) **The person's own voice goes on for a small amount.** Voice messages, live dictation and
calls are how a person uses the app, and an update of the owner would stop them in the middle. So for these three a media
spender may go on with the word `"set"` instead of waiting:

- It counts what they cost by its own estimates and stops at **$0.50 for each outage**, all three together. After that it
  waits as above. Work without a known price isn't covered.
- The same `request_id` counts once. The count outlives a restart of the spender, and only an `allow` ends the outage and
  starts a new amount.
- It's not for a person who has reached a limit: after `refuse`, `pending`, `ask` or `declined` for such work, or during a
  `wait`, the spender doesn't use it until a later `allow`. An open card stays open.
- A running call or stream may use it beyond the 5 minutes.
- It never covers `media.use: "alfonso"`, and no other kind of spending.

The owner learns the real costs from the usual reports when it's back and counts them, so a limit can end up exceeded by
at most this amount for each outage. An owner with a damaged database (below) is an outage like any other.

**[pinned]** (added in 0.1.30) **An owner with a damaged database** stays ready and refuses every bind and
every call with `store_damaged`, which isn't retryable. For a spender that is one more way of being away:
the table above decides whether it goes on or waits. But the owner can't answer until somebody has repaired
it, so the wait changes in two points:

- **A new question** may be refused at once, without the 60 seconds. The code stays
  `spend_check_unavailable`, because the same question can succeed after the repair.
- The refusal carries the owner's cause under `detail.causes`, if the owner gave one, so that an app can say
  which part needs a repair.

**Work in progress** still pauses and doesn't fail. Nothing that it finished is lost, and it goes on by
itself after the repair. Any other refusal of a bind that this contract doesn't name counts as no answer, too.

**[pinned]** Alfonso media stays strict wherever an owner is installed: with no rule set, the owner
asks the person every time, so no word lets a request with `media.use: "alfonso"` pass without a
verdict. When the owner (listing `budget-media/v1`) is away, the spender waits up to the same 60
seconds. Then, or at once when the person switched the owner off, it refuses its caller with
`spend_check_unavailable` (retryable), spending nothing. On a computer without any owner the media
goes ahead, because nobody there could ever give an approval.

### When earlier spending isn't added up yet

(added in 0.1.23) The owner can be there and still not know whether a request fits. Right after
midnight, or after its own start, what was spent on this computer may not be added up yet, or a bill
may still wait for its request. This is neither an absent owner nor a limit that was reached.

**[pinned]** For that the owner has the answer `{decision: "wait", retry_after_ms}`. It gives it only
when a limit or a media rule could apply to the request and the missing sum could change the answer.
An answer that doesn't need the sum comes first: a rule that says no, an open card,
`placement_mismatch`, `totals_unsynced`, or `allow` when nothing could apply. With `wait` the owner
places no hold, files no card, uses up no approval and records no limit event. It never keeps a
`wait` as the answer for a `request_id`: the same question is judged anew.

**[pinned]** Only a spender that names `spending-unsettled/v1` in the `consumer_capabilities` of its
`route.open` gets `wait`. Every other spender gets what the owner answered before 0.1.23. An older
spender can't decode the new answer and would take it for an absent owner.

**[pinned]** What the spender does:

- It sends nothing and asks again with the same `request_id` and the same terms: key, model, price,
  estimate and run. It waits `retry_after_ms` between two tries, at least 250 ms and at most 5
  seconds; it reads a missing or unreadable value as one second.
- It does so for up to **30 seconds** after the first `wait` for this request, and less where the
  caller's own request ends sooner. A sooner end that the wait for an absent owner (above) has set
  already counts, too. That end stands, whatever happens meanwhile: a try without an
  answer, a restart of the owner or of a spender in the middle, or another route.
- Until then only a new `allow` lets the request go. The table above doesn't, also when the owner
  is switched off, removed or replaced by an older one meanwhile. Any other readable verdict counts as
  always.
- Then it refuses its caller with `spending_unsettled`, retryable, and says that the earlier spending
  couldn't be checked. That is no limit reached. A run that stops for this keeps what it finished.
- It doesn't take another key, model or paid account instead. A way that costs nothing, such as a
  search by words, it may take at once.
- For the last word about limits (above), `wait` counts as `"set"`.

Only one spender waits for one request, as above. A spender in the middle, such as routing, tries
once and hands the answer on as `spending_unsettled` with the detail `{retry_after_ms, choice}`. It
asks the owner for this answer only on behalf of a caller that named `spending-unsettled/v1` on its own
route, together with that spender's word for an absent owner (routing's `spend-check-wait/v1`). `choice` is a short text that stands for the key, the model and the price that were asked
about. Only the spender in the middle reads it, so it needs no record of the question. The caller
sends `choice` back with the repeated question. Then the spender in the middle grants it only when it
comes to the same choice and the owner answers `allow`.

**Something that already runs**, such as a live call, goes on only for as long as the owner has
allowed already; `wait` allows no more time. So its provider asks for the next stretch at least 30
seconds before the allowed one ends, with one `request_id`. When that one ends without an `allow`, the
call ends as at a limit, with `spending_unsettled`.

A request that nobody needs now, such as one that keeps a cache warm, is left out and asked about at
its next time.

## `spend_limit_reached`

**[pinned]** A spender refuses a request it did not send because of a limit
with the code `spend_limit_reached` and this `detail`:

```
{ limit: SpendLimit, card_id?: string, keys_exhausted?: true }  // keys_exhausted: see "Another key at a key's own limit"
```

**[pinned]** A spender relays the owner's `limit` unchanged, including any
`reason` it doesn't recognise. An omitted reason means `limit_reached`. For
`totals_unsynced`, the spender must not say "limit reached": the limit may
not have been reached; the totals could not be checked. The same holds for
`declined`: the person didn't allow the cost.

`card_id` is present while a card is open. The code means "a spending limit
the person set", never "out of quota", and is never mixed with
`account_pool_exhausted`. Routing returns it on `route.account_for` and on a
`mode: continue` request; a runner turns it into the `spend_limit` pause (the
llm-runner contract); media and search providers return it as their refusal.
A single request that waited on its card ends with `spend_approval_pending`
instead while the card is still open.

## `spend_approval_pending`

**[pinned]** A spender ends a call that waited 180 seconds on a still-open card
with the retryable code `spend_approval_pending` and this `detail`:

```
{ limit: SpendLimit, card_id: string, resume_id: string }
```

It means the person may still approve. `resume_id` is the spender's own id for
the stored request (1-128 printable ASCII, 0x21-0x7E), never its
`request_id`. The message tells the model the person was asked
and that, once they allow it, calling the same tool with only `resume_id` runs
the reviewed request.

## Refusals of the owner itself

`budget.verdict`, `budget.release` and `budget.withdraw` refuse with `malformed` (a bad member,
named in `detail.field`) and `not_permitted` (a caller other than a reserved
module principal). `budget.verdict` also refuses `unavailable` (retryable) when its answer
needs a card and the approvals service can't file one; it places no hold and
files no card. A spender treats it like a failed call: for Alfonso media, it
refuses its caller `spend_check_unavailable`, never "limit reached".
