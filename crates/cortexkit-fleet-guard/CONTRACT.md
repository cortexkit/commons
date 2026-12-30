# Fleet guard core v1

This contract describes `cortexkit-fleet-guard` 0.3.10. It builds on the contract of
`cortexkit-fleet-records`, which defines records, signatures, what a removal reaches and which
denies are in force, and on `cingulate-grant`, which defines the payload of a grant and of a
deny.

Words used here: the **module** guards something and embeds this crate. The **carrier** delivers
records to it and takes its answers. A **grant** is a `fleet-grant/v1`, a **removal** a
`fleet-revoke/v1`, a **deny** a `fleet-deny/v1` and a **lift** a `fleet-deny-lift/v1`. The guard
takes no other kind of record, so not the settings and results that `cortexkit-fleet-records`
defines. A device can have two keys: its **first key** signs only after the person was checked,
its **second key** signs after a tap. A grant with a signature of the second key is a **tapped
grant**.

## Steps

Each operation takes the old state and an `Env` (current fleet, this computer, key book, time,
and whether a tap is enough here) and gives a `Step`: the new state, everything in effect, the answers to report, and a reply.

- The module calls one step at a time, saves `state` and `in_effect` together, and only then
  sends the reply and the answers.
- `state` is `None` when nothing has to be saved. `in_effect` is always the whole set, of what
  is allowed and of what is denied. It's
  `None` only for the two steps that can't change it, `answered` and `signed`.
- `answers` holds the answer about a delivered record, and every other answer that the carrier
  hasn't taken over yet (`answered`). An answer has the members of the carrier's report call
  except its running number, which the sender counts.
- A refusal gives no step: nothing to save and nothing to answer.
- `fleet_id: None` in `Env` means "this computer belongs to no fleet", never "I can't tell just
  now". With `None` nothing from records is in effect, so a module that passed it while its
  carrier restarts would take every permission away for that moment. It keeps passing the last
  known fleet.
- `keys: None` means that the keys can't be read now. What was proven stays in effect, and new
  containers wait for their check. Only before the first book of a run it's paused, see "Fleets and the pause".
- `tap` says what this computer asks for before a permission counts. The module reads it anew for
  each step from the computer's own setting: `Allowed` if a tap is enough for an everyday
  permission, `NeedsCheck` if the person has to be checked, and `Unknown` if the setting can't be
  read. `Env::new` starts with `Unknown`. When the setting changes, call `recheck`.

The result depends on what arrived, not on its order or on how often it came. Only two things
follow the arrival: the order in which `records_held` lists containers, and which of two
different records under one id was there first. The second matters only while both are of equal
standing: a proven record always wins against one that nobody could check. There is one
exception, and it errs towards no: of a lift that two devices signed, the container that was
proven first stays. If its device turns out to have been removed before, the denies count again
until the other container is delivered once more.

## Taking in a container

The checks run in this order, and the first one that fails decides.

| # | Check | Refusal | Class |
| --- | --- | --- | --- |
| 1 | At most 107,350 bytes, a well-formed container, a canonical record | `record_undecodable` | final |
| 2 | The kind is a grant, a removal, a deny or a lift | `kind_invalid` | final |
| 3 | `issuer` is this module | `issuer_invalid` | final |
| 4 | The record names this computer | `wrong_computer` | final |
| 4 | A grant lists its computers | `grant_fleet_scope` | final |
| 5 | This computer has a fleet | `no_current_fleet` | retry |
| 5 | The record belongs to it | `fleet_mismatch` | retry |
| 6 | A device signed the grant or the lift | `signer_kind_invalid` | final |
| 7 | The payload is there and matches the record, and a grant's can be read | `payload_mismatch` | final |
| 8 | No proven record and no own one has this id with another digest | `record_conflict` | final |
| 9 | The signature is good, as far as it can be checked now, by a first key or, for a grant, by a second key (below) | `signature_invalid` | final |
| 10 | No other record under this id still waits for its check, unless this one is proven now | `record_unsettled` | retry |
| 11 | There's room (below) | `state_full` | retry |

- **`final`:** the same bytes will be refused again. Acknowledge the delivery.
- **`retry`:** the cause can go away. Report a temporary failure, so that the record comes again.
- Behind `fleet_mismatch` there's mostly a key book that's a moment old. The layer around the
  guard reads it anew and repeats the step once before it reports the failure.

**A deny whose payload this version can't read is taken in all the same,** as long as the
payload matches the record: its id, issuer, computers and digest. It's then an unread deny (see
"What is denied"). Refusing it would lose what a person forbade.

None of these is answered. Until the signature is checked, a container can be anybody's, and an
answer would vouch for it.

A record that was proven once is answered again at each delivery, whatever container it comes
in. Another record under its id is a conflict for good.

This is different while nobody could check the record that is here. It gives way to one with a
good signature. If the new one can't be checked either, the new one is refused as
`record_unsettled`: either of them may be the false one. That refusal must not be final. Someone
could otherwise send a false record under the id of a removal or a deny before the keys are
there, the genuine one would be refused for good, and the permission would stay. So keep delivering the
refused one. Once the keys are there, the genuine record counts and the false one is gone,
whichever came first.

**A second key signs grants only.** The guard asks `verify` first. Only if that finds the signer
unknown, and the container is a grant with a signature of its own, it asks `verify_tapped`. A
removal, a lift, a deny or a grant in a signed list is never a tapped record: with a signer that
`verify` doesn't know it stays `signer_unknown`. What `verify_tapped` answers counts like the
answer of `verify`, and if it doesn't know the signer either, that's `signer_unknown` as well.

While signatures can't be checked, several containers of one record are kept. As soon as one of
them holds, it stays alone. A container with a bad signature is dropped, and with the last one
the record, as if it had never come. If a first key and a second key signed the same grant, the
container with the first key's signature stays, whichever came first. That also holds for a
tapped grant that is proven, whether it waits or counts already: when the same record comes in a
container that a first key signed, and that signature is good within the delivery time, the new
container takes the place of the old one, and nothing asks for a check any more. What was
accepted stays accepted, with its `replaces`.

**Beside a proven tapped grant, containers that can't be checked yet are kept as well**, until a
first key's signature holds. One of them may be the same permission after a check of the person,
and that must not get lost because the keys were away when it came. Such a container goes when
one of them takes the place of the tapped one, when its signature turns out to be bad, when it's
only another tap or from a removed device, or, once the delivery time has ended, when its room is
needed. `records_held` hands it back as well; `record` and `proven` always speak of the proven
one.

## Answers

| What the guard found | Class | State and reason |
| --- | --- | --- |
| A removal, a deny that counts, or a grant of which something counts | can change | `applied` |
| A lift, and every deny that it names is here | can change | `applied` |
| A lift that names a deny that isn't here yet | asked again | `waiting`, `deny_unknown` |
| An unread deny | asked again | `waiting`, `guard_unavailable` |
| A deny that a lift has ended | ended | `removed` |
| No key book | asked again | `waiting`, `guard_unavailable` |
| A removal, a deny or a lift that waits for room (see "Limits") | asked again | `waiting`, `guard_unavailable` |
| The signer isn't known | asked again | `waiting`, `signer_unknown` |
| `vocabulary_unknown`: a row with action groups, which this version can't resolve | asked again | `waiting`, `guard_unavailable` |
| A tapped grant that is everyday, and `tap` is `NeedsCheck` | asked again | `waiting`, `needs_check` |
| A tapped grant that is everyday, and `tap` is `Unknown` | asked again | `waiting`, `guard_unavailable` |
| A tapped grant that isn't everyday for this version | asked again | `waiting`, `guard_unavailable` |
| The device that signed a grant was removed after it signed | final for this container | `refused`, `signer_removed` |
| A grant or a lift dated more than five minutes ahead, a removal or a deny dated more than 48 hours ahead | asked again | `refused`, `issued_in_future` |
| Delivery time longer than seven days | final | `refused`, `window_too_long` |
| Proven only after its delivery time | final | `refused`, `window_ended` |
| The module says `NotYet` | asked again | `refused` with the module's reason |
| The module says `Never` | final | `refused` with the module's reason |
| Another grant replaced it | ended | `superseded`, with the id of the earliest one that did |
| Removals took all of it away | ended | `removed` |
| Its expiry has passed | ended | `expired` |

An unread deny that a lift has ended is `removed` like any other.

"Asked again" happens at each `recheck`. If several lines fit, a final refusal comes first, then
`superseded`, `removed`, `expired`, then the module's own word, and last what a tapped grant
waits for.

**`needs_check` is only for a permission that a tap could give.** Which ones are everyday,
`cingulate_grant::everyday` decides and nobody else. For every other tapped grant the reason is
`guard_unavailable`: such a record can count only after an update of this module that knows it
as everyday. It isn't refused, because then the person's permission would be lost by that
update. And it never says `needs_check`, because the surfaces offer the person to confirm such a
grant: whoever holds only the second key could otherwise put a permission for `sudo` in front of
the person.

A pause doesn't change an answer.

## What counts

**A grant is accepted** once its signature was good before its delivery time ended and the
module's rules knew its rows (`Known`). It stays accepted. If the module says `NotYet` first, it
can say `Known` at any later time, also after the delivery time.

**A tapped grant needs one thing more:** at the step that accepts it, it's everyday and `tap` is
`Allowed`. That can be at any later time as well, for example when the person changes the
setting. Once it's accepted, neither a stricter setting nor a later version that calls fewer
permissions everyday takes it away, just as they take nothing from the permissions that this
computer keeps for itself. A person who wants it gone removes it.

**`replaces` counts from then on, and for good.** A computer whose module doesn't know the new
rows yet keeps the old grant. If the new grant is removed or ends, or its rows stop making
sense, the old one doesn't come back. For the same reason a grant is accepted even when its
removal or its expiry came first: otherwise the old grant would stay or go depending on the
order of arrival.

**Removals** reach what `cortexkit-fleet-records` defines. A removal made on this computer
counts in the same step, before anybody has signed it. It stays in the state, also after the
carrier took it over (`signed`), until its signed container is delivered and proven.

**A removal and a deny that are dated up to 48 hours ahead count at once.** A device whose clock
is wrong must not delay a "no". Such a removal keeps its date, so it also reaches a grant that
is signed before that date, and the person can allow the same again only afterwards. The limit is
there because of that: without it, somebody who holds a lost device could take a permission away
for good. A grant and a lift give something, so they wait for their time.

- **A new "allow" for the same row that is dated before such a removal is `removed`,** whichever of
  the two came first, unless the removal names only another grant that the new one doesn't replace.
  It stays that way: `next_expiry` names no moment for it, and `waiting` leaves it out. The person
  can allow the same with a grant that is dated at or after the removal.
  See `counts_from` in "Making records" to find that date before offering a choice.
- A removal and a deny of this computer count whatever its own clock says. If the clock was more
  than 48 hours ahead and is right again, the signed container waits for its time, and the own
  record counts all the while.
- When the time of a waiting removal or deny comes, it counts at the next step that gives
  `in_effect`, also without keys.
- 0.3.4 and older make each of them wait until five minutes before its date. So for up to 48 hours
  two computers can answer one record differently. It ends by itself.

**In effect** is every action of an accepted grant that isn't replaced, removed or expired, whose
module says `Known`, that belongs to the current fleet and names this computer.

**Several rows can share one `row_key`, and each of them counts.** The key holds the holder, the
subject and the resource, but not everything that a person approved: the destination of a
secret, the HTTP methods and the resource's words aren't in it. If such rows were joined, one
grant would widen the other. Actions are joined only where exactly the same grants give them, so
that `grants` and `expires_at_ms` are right for each action of a row. So look through all rows
with a key, not only the first. A row with `methods` allows these methods and no others.

`next_expiry` names the next moment at which time alone changes something: an expiry, or the
moment from which a record that waits as `issued_in_future` counts. For a removal or a deny that
is 48 hours before its date, for a grant or a lift five minutes before it. Call `recheck` then.

## What is denied

`InEffect::denies` holds every deny in force, as `denies_in_force` of `cortexkit-fleet-records`
defines it: proven or made here, of the current fleet, for this computer, and not ended by a
proven lift. Each has its id, its digest and its payload. Denies have no expiry, and nothing
but a lift ends one.

**`InEffect::denied` answers the one question that a module asks:** does a deny stand against
this request? It compares each deny with the request by `cingulate_grant::covers`, never with a
permission. `Yes` and `CannotTell` are both a no, and it gives the deny that decided, the one
with the smallest id if there are several, `Yes` before `CannotTell`.

- **Ask it before anything else, once for each target of the request.** A deny wins over every
  permission from a record, also a later one, over every permission that the module keeps for
  itself, and over what a person has just allowed once. One denied target refuses the whole
  request. Don't show a card for it: only a lift can change the answer.
- **It counts while the guard is paused, too.** A pause stops permissions, never a no: a deny
  from before can only be too strict.

**When a computer moves to another account and keeps its work,** the denies of the fleet that it left
no longer count, although the person never took them back. `Guard::denies_kept` reads them from the
state by that fleet's id, before or after the change. The module makes them its own, in the same
transaction in which it ends its permissions, and repeats that later for the ids in `unread`, once a
newer version can read them.

**An unread deny counts for nothing yet**, because nobody here can tell what it forbids. It
stays in the state, and a later version of the module reads it from there.
`InEffect::unread_denies` holds the ids of those that would be in force. Say it in the module's
health, for example "One 'Don't allow' needs a newer version."

**Denies leave grants alone.** They stay in `rows`, get the same answers, and count again after
the lift.

**A lift is checked again after it was proven,** at each `recheck` with keys: a lift from a
device that has been removed is accepted or refused by the known time of the removal, so it can
stop counting. Then its denies count again, and it's answered like a record whose signer isn't
known. Without keys the last result stays. No other proven record is checked again.

**A deny that is dated more than five minutes ahead can't be lifted at once.** A lift ends only denies that aren't dated
after it, and it waits for its own time. So the lift of a deny that is dated ten minutes ahead is
answered `refused`, `issued_in_future` for about five minutes, and then `applied`, and the deny
`removed`. The answer doesn't hold the moment: it's five minutes before the date of the lift, which
the app that signed it knows and says to the person. A lift that is dated before its deny is
`applied` at once, and the deny stays in force for good. So whether a deny has ended is only what
the deny's own answer says.

**A deny that a person says on this computer** counts in the same step (`forbid`), before
anybody has signed it, and stays like an own removal until its signed container is delivered.
The guard never makes a lift: Approvals prepares it, a device signs it, and it arrives like any
other record.

## The carrier's key book

Connected Devices sends one object that says which keys to trust and which fleet this computer
belongs to (`callosum.fleet_keybook_watch`). `CarrierBook` reads it and gives the guard both. **Use it
for every step, and take neither of the two from anywhere else.** A module that takes only the
keys never hears that its computer left the fleet, and the permissions of that fleet would go on
counting for good.

```rust
let mut book = CarrierBook::new(last_fleet);   // the fleet that the module stored, or None
let taken = book.take(message)?;               // each message of the watch, or the reply of a read
let env = book.env(machine_id, now_ms);        // keys and fleet for the next step
book.lost();                                   // the watch has ended
book.question(&mut random);                    // to ask for all records again, see "Fleets and the pause"
```

- The module opens the watch at its start, and again whenever it ended. It hands over every
  message as it came. Each message is a whole book and replaces the one before.
- When `taken` says that something changed, the module calls `recheck` at once and doesn't wait
  for the next record. If the fleet changed, it stores `fleet_id()` together with the guard's state.
- `env` leaves `tap` at `Tap::Unknown`, as `Env::new` does. That setting isn't in the book.

**The fleet.** `fleet_id` can say three things, and only two of them are an answer:

| In the message | Meaning | `Env::fleet_id` from then on |
| --- | --- | --- |
| an id | this computer belongs to that fleet | that id |
| `null` | it belongs to none, for example because the person removed it from the account | `None`: nothing from records counts |
| no such member | the carrier can't tell yet | the last known fleet |

**The membership.** The member `membership` is an opaque text. It stays the same for as long as the
computer belongs to its account, and it's another one after the person removed the computer and it
came back, also to the same fleet. A module that was stopped meanwhile sees only this difference.
`env` passes it on, and the guard keeps it in its state; the module has nothing to store.

- Another one than the kept one pauses everything, as a return that the module saw does.
- The first one that the guard hears of pauses nothing, and the guard keeps it.
- When the member is missing, nothing is compared, and the kept one stays. Connected Devices before
  0.1.8 doesn't send it.
- An empty text or another type is an error, like an empty `fleet_id`.

**The hold.** While the member `hold` stands in the book, permissions from records stand still on this
computer, see "The hold". It's an opaque text of 1 to 64 bytes. A book that has `fleet_id` says for sure
whether there's a hold: missing or `null` means that there is none. A book without it may name one, but its
silence proves nothing: a hold that was known before stays. An empty text, a longer one or another type is
an error, and the hold that was known before stays.

**The keys** are there from the first message that can be read until the watch ends (`lost`). Before and
after, `Env::keys` is `None`: what was proven stays, and new containers wait. The last book isn't
used beyond the end of its watch, because a device could have been removed meanwhile.

**A row that can't be read is left out, and `taken.unread` names it.** Its device or computer then
counts as unknown, so what it signed waits and can still count later. That holds for a key in a
form that this version doesn't know, for a `fingerprint` that isn't the one of the key, and for
a missing member. The other rows count: otherwise one new device would also stop the removals that
the person signs with the others. The module says in its health that a device can't be checked and
that it needs a newer version.

- **Two readable rows about the same device or computer in one list count as one:** a device has the
  earliest registration and the latest removal of the two, and a computer has the keys of both.
- **If one row about a key or a computer can be read and another one can't, neither counts,** also
  when one is in `devices` and the other in `tap_devices`. The unread row may say that the device was
  removed, or that the key signs after a tap.
- Members that this version doesn't know are ignored, in the object and in its rows.
- `tap_devices` may be missing. Then no second key is known.
- A device that was removed stays in the book with `removed_after`, because the removals, denies and
  lifts that it signed before still count.
- `box_id` names the computer that the book is for. If it isn't the `machine_id` of the step, the keys
  don't count for that step.

**A message that isn't such an object is an error.** So are an empty `fleet_id`, one of another
type, a `box_id` that isn't a string, and `devices`, `tap_devices` or `computers` that aren't lists.
The keys are gone then until the next message that can be read, and the last known fleet stays.

**What no guard can know.** A computer that was removed from the fleet and never gets online again
hears of nothing. The same holds while Connected Devices doesn't run. A permission counts there
until it expires, and one without an expiry goes on counting. A removal and a return that both
happened before Connected Devices named a `membership` leave no trace for a module that was stopped.

## Fleets and the pause

Only records of the current fleet are in effect, answered and handed out. Those of another fleet
stay in the state and come back when it's the current one again.

Every row is `paused` unless the guard has caught up with the current fleet. The state keeps one
value for that, the fleet that it last caught up with and the `membership` during which it did:

- `records_caught_up` sets it, but only when `fleet_id` is the current fleet. A message about
  another fleet, or without an id, changes nothing.
- `opened` clears it when the mark file is missing or differs from the state, and so at the
  first start, too. It then repeats every answer, because the carrier may have heard newer ones.
- Each step whose `Env` has another `fleet_id`, or none, clears it. So a change to another fleet
  pauses by itself, and so does coming back to a fleet, also from no fleet at all. While the
  computer was away, nobody brought it that fleet's removals.
- Each step whose `Env` has another `membership` than the kept one clears it for the same reason.
- Each step whose `Env` has a hold clears it, see "The hold".

**After `opened` paused, and after a change of fleet, only a catch-up that answers a question
asked since then ends the pause.** The carrier doesn't know that the state came back from a backup.
By its own books this computer may have everything, and it can say so before the module has asked
for the records again. So the module asks first, and until then it doesn't pass `records_caught_up`
on to the guard.

**Name the question.** A "caught up" can already be on its way while the module asks, and it looks
like the answer. So only an answer that names the question counts. Every public version of
Connected Devices since 0.1.0 names it (`fleet-resync-request/v1` in the manifest's
`capabilities.provides`):

```rust
let request = book.question(&mut random);      // `request` in callosum.fleet_resync
if book.answered(message_request) {            // `request` in fleet.records_caught_up
    guard.records_caught_up(&state, through, fleet_id, &env)?;
}
```

- `question` gives the same id until the fleet, the hold or a known membership changes, the watch ends or the
  module starts again (the first membership that is named changes nothing).
  So a module may ask twice, and the answer to either ends the pause.
- While nothing is paused, a catch-up needs no question, and passing it on changes nothing.
- If `callosum` doesn't provide it, stay paused. Never go by the order in which question and
  message came: the message can be the late answer to an earlier question.

**When no answer comes, ask again, and count the time from the last record that was delivered, not
from the question.** Each question starts the delivery from the beginning. A module that asks again
while the records are still coming never lets a slow delivery end.

**Until the first book of this run, every row is paused, too.** What happened while the module was
stopped, such as a removal of the computer or a hold, stands in the book. So after a start nothing
from records counts before `CarrierBook::take` has read one message without an error that says which fleet
this computer belongs to, or that it belongs to none. Denies count all the time, and so do the module's own
local permissions. This pause ends by itself with that message;
it isn't in the state, needs no catch-up, and `Guard::paused` says nothing about it
(`CarrierBook::awaits_first_book` does). A book that was read before counts on after `lost`.

A module that would ask the person about something only because of this pause waits first, up to five
seconds, for the first book. Otherwise each of its starts would show cards about things that are
allowed already.

## The hold

Connected Devices sets a hold when it can't say for a while which removals exist, for example because
the shared history of the person's computers was damaged and lost some of its last entries. It needs
the manifest capability `record-hold/v1`: a module that declares it does everything in this section. With this
crate, declare it from 0.3.11 on.

- **A step whose `Env` has a hold pauses every row at once**, also when this is the first that the
  guard hears of it. It clears the same value as another fleet does (section before), and the mark
  changes, so the pause outlasts a restart, a restored backup and the end of the watch.
- **Denies and lifts work as always, and so do `record_deliver`, `records_held`, `remove` and `forbid`.**
  During the hold, `records_to_sign` also lists the own removals and denies that the carrier had already
  taken over but whose signed containers have not come back. Its queue may have been lost. Send them again.
- **An own removal or deny that names other computers only** can stand in a state that came from another computer (a copy, a
  restored backup). During a hold it's in `records_to_sign` as well. The carrier signs it and brings the container back to this
  module like any other. If it's the signed form of that very record and the signature stands, the guard lets go of its own
  one, keeps no container and answers without a refusal; as long as the keys can't tell, `record_unsettled` (retry). Every other
  container for other computers is refused as `wrong_computer`, as always. Before 0.3.11 this one was, too, and `to_sign` stayed above 0.
- **While the hold stands, `records_caught_up` doesn't end the pause**, whatever question it answers.
  Like every step, it still saves the pause if it's the first one to see the hold.
- **When it ends, nothing counts yet.** The rows stay paused until a catch-up that answers a question
  asked after the end. `question` gives another id whenever the hold in the book changes, comes or goes.
- Two holds one after the other are two changes, also without a book in between that has none.

**The acknowledgment.** Once the step with the hold is saved, or needed no saving, the module calls

```json
{"method": "callosum.fleet_resync", "params": {"request": "<question>", "hold": "<the hold of the book>"}}
```

and Connected Devices takes that as: "nothing from records counts in this module, and it stays so". It
delivers nothing for it. The module sends it whenever a hold comes or changes (`Taken::hold_changed`), and
when the first book after each opening of the watch has a hold, even if it is the same hold. A restarted
carrier may have forgotten the acknowledgment. Repeat it when no reply came. Never send the member without
a hold in the book or before the state and its mark are on disk.
With a hold, `question` gives an id only after a book of this run has named the fleet. A hold that comes
without a fleet pauses at once and is acknowledged later. A module that has nothing saved acknowledges, too:
it saves the pause first, so that what arrives later is paused as well.

**The inventory.** Connected Devices has to know when it has seen everything that a module holds.
`records_held` can't tell it, because the state may change between two pages. So the module answers,
only for `reserved:callosum` and only while a hold stands:

```json
{"method": "fleet.recovery_inventory",
 "params": {"hold": "…", "fleet_id": "…", "snapshot": "…", "cursor": "…"}}
{"result": {"snapshot": "<64 hex>", "containers_b64url": ["…"], "next_cursor": "…", "to_sign": 0}}
```

- `snapshot` and `cursor` are missing in the first call. Each further call has the `snapshot` of the first
  answer and the last `next_cursor`. The last page has no `next_cursor`. The inventory and `records_held`
  have different cursors that cannot be used in place of each other.
- `Guard::inventory` makes the page: the same containers in the same order and with the same page limits as
  `records_held`. `snapshot` is the SHA-256 over the current fleet, this computer, and the kind, id and
  digest of every container that belongs into the whole answer, and of every own removal and deny whose signed
  container hasn't come back yet. `to_sign` counts these, also the ones that the carrier has taken over already.
  Saving something else, taking over an answer or an own record, or asking for a page more or less doesn't change it.
- If the snapshot isn't that of the state any more, the call is refused as `snapshot_changed` (retry), and the
  caller starts again without `snapshot` and `cursor`. A grant whose delivery time ends in between does that, too.
- **The answer is complete when the last page came and `to_sign` is 0 in it.** All pages had the same snapshot, so
  they are one picture. With more than 0, the module's own records come first to their signature.
- With another `hold` or another `fleet_id` than those of the module's book it's refused as `hold_unknown` (retry).

**A module that was stopped for the whole time of a hold** never hears of it. So Connected Devices names another
`membership` in the first book after a hold ended, and such a module pauses at its start and catches up.

## The mark

`State::mark` is 64 lowercase hex characters: the SHA-256 of a random number, and of the id and
digest of each removal, each deny, each lift and each accepted grant with `replaces`, sorted by
id. Unread denies are in it, too, and so are removals, denies and lifts whose signature couldn't
be checked yet: a module has acknowledged them, so a restored backup must not lose them unseen.
Of such an unchecked record each container is in it, because any of them can turn out to be false.
One that is good and waits for room (see "Limits") is unchecked in this sense as well.
A record that waits as `issued_in_future` comes into the mark when its time comes, not before.
A state that 0.3.3 or 0.3.4 saved has the same mark in 0.3.5, so that update pauses nothing. If
such a state holds a removal or a deny as waiting that is dated up to 48 hours ahead, that one
counts at the first step after the update and comes into the mark with that step.

While there is no deny and no lift, and nothing unchecked of these three kinds, it's the same mark
as in 0.2. A state that holds something unchecked was marked differently by 0.3.2 and older, so
the first `opened` after the update pauses such a computer once. The random number is new after
each pause that `opened` starts. When a change of fleet pauses, the SHA-256 of `left the fleet` and
of the number before takes its place, cut to 32 characters. A hold does the same with `held`. So a state from before the change
doesn't fit the file either, and restoring it starts a pause, too. Store the mark in `fleet-guard.mark` beside the state, after the
state itself, and keep the file out of every backup.

## Handing back

`records_held` returns the delivered bytes, never encoded again: first all removals, then all
denies, then all lifts, then the grants up to and including `deliver_until_ms`, each of the four
in the order of arrival. A page ends at the given number of
containers or bytes, but holds at least one container. The cursor is opaque and stays valid
after a restart. A changed one is `cursor_invalid` (final). Without a current fleet the page is
empty.

## Reading one record

`record` gives the signed container of one grant or one deny by its id: the delivered bytes, never encoded
again. It also gives one whose delivery time has ended, that counts no more, or that waits, as
long as it belongs to the current fleet. A device can then sign the same permission anew, or
lift the deny. Of a
record that nobody could check yet it gives the container that came first, and says so with
`proven: false`. An id that the state doesn't hold gives nothing.

## What waits

`waiting` lists every grant of the current fleet that names this computer, doesn't count now and
still can. Its answer is one that the table above calls "asked again". Left out are unchecked
grants that no key can help any more: those whose delivery time has ended or is longer than
seven days. A proven tapped grant that waits is in it. Their answer still says `waiting`. A grant that is replaced, removed, expired or
finally refused isn't in it either. Each entry has the id, the digest, the payload, the reason
from the answer and `proven`; the list is sorted by id.

**`proven: false` means that nobody has checked the signature yet.** What the payload says is
then only the claim of whoever sent the container. Never show it as something that the person
approved, and never offer to confirm it.

**Offer to confirm an entry only if its reason is `needs_check`.** Its `proven` is always `true`.
The person then approves the same payload with a first key, either as the same record or as a new
grant that replaces it.

Both only read: they take the state and `Env` and change nothing.

## Making records

| Refusal | Class | From | Cause |
| --- | --- | --- | --- |
| `no_current_fleet` | retry | `prepare`, `remove`, `forbid` | There's no fleet that the record could belong to. |
| `vocabulary_unknown` | final | `prepare` | A row has action groups. |
| `grant_invalid` | final | `prepare` | The payload's rules refuse `field`. |
| `removal_invalid` | final | `remove` | No cancel or more than 64, a malformed one, or more than 16 KiB. |
| `deny_invalid` | final | `forbid` | The payload's rules refuse `field`. |
| `record_conflict` | final | `remove`, `forbid` | The random source gave an id that's known already. |
| `state_full` | retry | `remove`, `forbid` | There's no room for another one. |

A prepared grant can be delivered for seven days. `prepare` stores nothing. A removal and a deny
are for the whole fleet or for this computer only, the two scopes that the carrier signs.

Ask `counts_from` before offering a choice that the person signs for all computers. It gives one
entry per draft row, in draft order. Each time is the earliest Unix millisecond when a grant can
keep all the row's actions; some may count earlier. The guard checks the removals that a step
would count now, even while paused or without keys. A row gets `None` if it loses no action now,
the payload rules refuse it, or the draft doesn't apply to this computer or has no current fleet.
If any row has a time, offer only what counts on this computer and say from when the shared choice
works. This changes nothing in the state and doesn't stop `prepare`. Ask `denied` separately: a
deny doesn't end on its own.

`records_to_sign` lists the own removals and denies that the carrier hasn't taken over, removals first,
each with its kind, its record and, for a deny, its payload. `signed` takes the id of either and marks
it taken over. During a hold, even ones marked taken over are listed until their signed containers
come back. An unchecked copy isn't proof that a signed container has come back.

**A final refusal to sign such a record changes nothing here.** It goes on counting, and it stays in `to_sign`: an earlier attempt, or another computer with the
same state, may have signed it. The module only stops offering it outside a hold. A recovery that can't end because of it names it.

**One deny for each choice of the person.** A deny is lifted whole, so rows that a person could
want back one by one belong into denies of their own.

## Limits

A state takes in at most:

| | Records | Bytes |
| --- | --- | --- |
| Proven grants | 16,384 | 32 MiB |
| Removals, delivered and own | 16,384 | 16 MiB |
| Denies and lifts, delivered and own | 4,096 | 8 MiB |
| Containers that couldn't be checked yet | 1,024 | 8 MiB |

An unchecked container beside a proven tapped grant counts among those that couldn't be checked
yet, and so does a good one that waits for room (below). The bytes are those of the containers.
For an own removal they are those of the record, for an own deny those of the record and the
payload. Beyond that a new one is refused with `state_full`. **Nothing is dropped to make room for it**, with one
exception: unchecked containers of grants whose delivery time has ended, which can't count any
more.

The four are separate on purpose. Neither grants nor containers that nobody has vouched for can
take the room of a removal or a deny. The signed container of an own removal or deny always
finds room once its signature can be checked, if this computer signed it. Signed by another
device it needs room like any other. The own record counts all the while. A grant that was
unchecked and turns out to be good always finds room, too, also the container that takes the place
of a tapped one.

**A removal, deny or lift that turns out to be good only later needs the same room as one that is
good on arrival.** Without it, it stays among the containers that couldn't be checked yet: it's
held, handed back and in the mark, it doesn't count, its answer is `waiting` with
`guard_unavailable`, and each `recheck` looks at it again. Delivered again meanwhile, it's
`state_full`.

**Nobody can fill the room for removals or for denies alone.** Of each of these two parts:

- One signing device or computer, whichever of its keys it uses, takes at most a quarter: 4,096
  removals with 4 MiB, and 1,024 denies and lifts with 2 MiB.
- The last eighth is for the own records of this computer: 2,048 removals with 2 MiB, and 512
  denies and lifts with 1 MiB. An own record may use the whole part, and the quarter doesn't
  hold for it. Everything else is refused once the whole part, with the own records in it, would
  be more than seven eighths full.
- **Every container that this computer signed counts as an own record,** also when the state holds
  no own record for it. That's how its own removals come back after a restore. "This computer" is
  the one that `Env` names; while that names none, such a container counts like any other.

So the person can always take a permission away at this computer, also when one of the other
devices was stolen and signs removals of things that nobody has. What a state already holds stays,
also when it's more than that. A record that finds no room is `state_full`, as before, and
`State::usage` counts the whole part.

`State::usage` tells how full each of the four is, with its limits, so that a module can say so
in its health, for example from three quarters on, before `state_full` keeps a new permission out.

Proven grants aren't dropped when they end, because `replaces` and the answers depend on them.

A step takes time in proportion to the records in the state, plus the replacements that lead from
a grant in effect back to removed ones.

## The stored state

`State` serializes to one JSON object with the member `format`. It's 3 while the state holds a
proven tapped grant, whether it counts or waits. Otherwise it's 2 while the state holds a deny or
a lift, also one that nobody could check yet, and else 1. Format 2 is byte for byte what 0.3.1
writes, format 1 what 0.2 writes. So a module can go back to a version before this one until the
first such record arrives.
Any other number is refused before anything else is read, and so is a state with an unknown
member or a damaged record. A version that has to remember something new raises the number. The
other members belong to this crate.

`Step`, `InEffect`, `DenyInForce`, `Row`, `Answer`, `Record`, `Waiting`, `RecordToSign`, `Usage`,
`Refusal`, `Taken`, `Unread`, `UnreadReason` and `BookError` can grow without breaking a caller.
