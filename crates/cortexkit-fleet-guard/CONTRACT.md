# Fleet guard core v1

This contract describes `cortexkit-fleet-guard` 0.2.0. It builds on the contract of
`cortexkit-fleet-records`, which defines records, signatures and what a removal reaches, and on
`cingulate-grant`, which defines the payload of a grant.

Words used here: the **module** guards something and embeds this crate. The **carrier** delivers
records to it and takes its answers. A **grant** is a `fleet-grant/v1`, a **removal** a
`fleet-revoke/v1`. The guard takes no other kind of record: not the settings and results that
`cortexkit-fleet-records` defines, and in this version not its denies and lifts
(`fleet-deny/v1`, `fleet-deny-lift/v1`) either.

## Steps

Each operation takes the old state and an `Env` (current fleet, this computer, key book, time)
and gives a `Step`: the new state, everything in effect, the answers to report, and a reply.

- The module calls one step at a time, saves `state` and `in_effect` together, and only then
  sends the reply and the answers.
- `state` is `None` when nothing has to be saved. `in_effect` is always the whole set. It's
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
  containers wait for their check.

The result depends on what arrived, not on its order or on how often it came. Only two things
follow the arrival: the order in which `records_held` lists containers, and which of two
different records under one id was there first. The second matters only while both are of equal
standing: a proven record always wins against one that nobody could check.

## Taking in a container

The checks run in this order, and the first one that fails decides.

| # | Check | Refusal | Class |
| --- | --- | --- | --- |
| 1 | At most 107,350 bytes, a well-formed container, a canonical record | `record_undecodable` | final |
| 2 | The kind is a grant or a removal | `kind_invalid` | final |
| 3 | `issuer` is this module | `issuer_invalid` | final |
| 4 | The record names this computer | `wrong_computer` | final |
| 4 | A grant lists its computers | `grant_fleet_scope` | final |
| 5 | This computer has a fleet | `no_current_fleet` | retry |
| 5 | The record belongs to it | `fleet_mismatch` | retry |
| 6 | A device signed the grant | `signer_kind_invalid` | final |
| 7 | The payload is there, matches the record, and can be read | `payload_mismatch` | final |
| 8 | No proven record and no own removal has this id with another digest | `record_conflict` | final |
| 9 | The signature is good, as far as it can be checked now | `signature_invalid` | final |
| 10 | No other record under this id still waits for its check, unless this one is proven now | `record_unsettled` | retry |
| 11 | There's room (below) | `state_full` | retry |

- **`final`:** the same bytes will be refused again. Acknowledge the delivery.
- **`retry`:** the cause can go away. Report a temporary failure, so that the record comes again.
- Behind `fleet_mismatch` there's mostly a key book that's a moment old. The layer around the
  guard reads it anew and repeats the step once before it reports the failure.

None of these is answered. Until the signature is checked, a container can be anybody's, and an
answer would vouch for it.

A record that was proven once is answered again at each delivery, whatever container it comes
in. Another record under its id is a conflict for good.

This is different while nobody could check the record that is here. It gives way to one with a
good signature. If the new one can't be checked either, the new one is refused as
`record_unsettled`: either of them may be the false one. That refusal must not be final. Someone
could otherwise send a false record under the id of a removal before the keys are there, the
removal would be refused for good, and the permission would stay. So keep delivering the
refused one. Once the keys are there, the genuine record counts and the false one is gone,
whichever came first.

While signatures can't be checked, several containers of one record are kept. As soon as one of
them holds, it stays alone. A container with a bad signature is dropped, and with the last one
the record, as if it had never come.

## Answers

| What the guard found | Class | State and reason |
| --- | --- | --- |
| A removal, or a grant of which something counts | can change | `applied` |
| No key book | asked again | `waiting`, `guard_unavailable` |
| The signer isn't known | asked again | `waiting`, `signer_unknown` |
| `vocabulary_unknown`: a row with action groups, which this version can't resolve | asked again | `waiting`, `guard_unavailable` |
| The signing device was removed after it signed | final for this container | `refused`, `signer_removed` |
| Dated more than five minutes ahead | asked again | `refused`, `issued_in_future` |
| Delivery time longer than seven days | final | `refused`, `window_too_long` |
| Proven only after its delivery time | final | `refused`, `window_ended` |
| The module says `NotYet` | asked again | `refused` with the module's reason |
| The module says `Never` | final | `refused` with the module's reason |
| Another grant replaced it | ended | `superseded`, with the id of the earliest one that did |
| Removals took all of it away | ended | `removed` |
| Its expiry has passed | ended | `expired` |

"Asked again" happens at each `recheck`. If several lines fit, a final refusal comes first, then
`superseded`, `removed`, `expired`, and then the module's own word.

A pause doesn't change an answer.

## What counts

**A grant is accepted** once its signature was good before its delivery time ended and the
module's rules knew its rows (`Known`). It stays accepted. If the module says `NotYet` first, it
can say `Known` at any later time, also after the delivery time.

**`replaces` counts from then on, and for good.** A computer whose module doesn't know the new
rows yet keeps the old grant. If the new grant is removed or ends, or its rows stop making
sense, the old one doesn't come back. For the same reason a grant is accepted even when its
removal or its expiry came first: otherwise the old grant would stay or go depending on the
order of arrival.

**Removals** reach what `cortexkit-fleet-records` defines. A removal made on this computer
counts in the same step, before anybody has signed it. It stays in the state, also after the
carrier took it over (`signed`), until its signed container is delivered and proven.

**In effect** is every action of an accepted grant that isn't replaced, removed or expired, whose
module says `Known`, that belongs to the current fleet and names this computer.

**Several rows can share one `row_key`, and each of them counts.** The key holds the holder, the
subject and the resource, but not everything that a person approved: the destination of a
secret, the HTTP methods and the resource's words aren't in it. If such rows were joined, one
grant would widen the other. Actions are joined only where exactly the same grants give them, so
that `grants` and `expires_at_ms` are right for each action of a row. So look through all rows
with a key, not only the first. A row with `methods` allows these methods and no others.

`next_expiry` names the next moment at which time alone changes something: an expiry, or the
moment from which a record that is dated ahead counts. Call `recheck` then.

## Fleets and the pause

Only records of the current fleet are in effect, answered and handed out. Those of another fleet
stay in the state and come back when it's the current one again.

Every row is `paused` unless the guard has caught up with the current fleet. The state keeps one
value for that, the fleet that it last caught up with:

- `records_caught_up` sets it, but only when `fleet_id` is the current fleet. A message about
  another fleet, or without an id, changes nothing.
- `opened` clears it when the mark file is missing or differs from the state, and so at the
  first start, too. It then repeats every answer, because the carrier may have heard newer ones.
- A change to another fleet pauses by itself, also a change back once the guard has caught up
  with the other one. Removals may have been missed meanwhile.

## The mark

`State::mark` is 64 lowercase hex characters: the SHA-256 of a random number, and of the id and
digest of each removal and each accepted grant with `replaces`, sorted by id. The random number
is new after each pause that `opened` starts. Store the mark in `fleet-guard.mark` beside the
state, after the state itself, and keep the file out of every backup.

## Handing back

`records_held` returns the delivered bytes, never encoded again, in the order of arrival: all
removals, and grants up to and including `deliver_until_ms`. A page ends at the given number of
containers or bytes, but holds at least one container. The cursor is opaque and stays valid
after a restart. A changed one is `cursor_invalid` (final). Without a current fleet the page is
empty.

## Reading one record

`record` gives the signed container of one grant by its id: the delivered bytes, never encoded
again. It also gives one whose delivery time has ended, that counts no more, or that waits, as
long as it belongs to the current fleet. A device can then sign the same permission anew. Of a
record that nobody could check yet it gives the container that came first, and says so with
`proven: false`. An id that the state doesn't hold gives nothing.

## What waits

`waiting` lists every grant of the current fleet that names this computer, doesn't count now and
still can. Its answer is one that the table above calls "asked again". Left out are unchecked
grants that no key can help any more: those whose delivery time has ended or is longer than
seven days. Their answer still says `waiting`. A grant that is replaced, removed, expired or
finally refused isn't in it either. Each entry has the id, the digest, the payload, the reason
from the answer and `proven`; the list is sorted by id.

**`proven: false` means that nobody has checked the signature yet.** What the payload says is
then only the claim of whoever sent the container. Never show it as something that the person
approved, and never offer to confirm it.

Both only read: they take the state and `Env` and change nothing.

## Making records

| Refusal | Class | From | Cause |
| --- | --- | --- | --- |
| `no_current_fleet` | retry | `prepare`, `remove` | There's no fleet that the record could belong to. |
| `vocabulary_unknown` | final | `prepare` | A row has action groups. |
| `grant_invalid` | final | `prepare` | The payload's rules refuse `field`. |
| `removal_invalid` | final | `remove` | No cancel or more than 64, a malformed one, or more than 16 KiB. |
| `record_conflict` | final | `remove` | The random source gave an id that's known already. |
| `state_full` | retry | `remove` | There's no room for another removal. |

A prepared grant can be delivered for seven days. `prepare` stores nothing. A removal is for the
whole fleet or for this computer only, the two scopes that the carrier signs.

## Limits

A state takes in at most:

| | Records | Bytes |
| --- | --- | --- |
| Proven grants | 16,384 | 32 MiB |
| Removals, delivered and own | 16,384 | 16 MiB |
| Containers that couldn't be checked yet | 1,024 | 8 MiB |

The bytes are those of the containers, and of the record for an own removal. Beyond that a new
one is refused with `state_full`. **Nothing is dropped to make room for it**, with one
exception: unchecked grants whose delivery time has ended, which can't count any more.

The three are separate on purpose. Neither grants nor containers that nobody has vouched for can
take the room of a removal. The signed container of an own removal always finds room, and so
does a container that was unchecked and turns out to be good.

`State::usage` tells how full each of the three is, with its limits, so that a module can say so
in its health, for example from three quarters on, before `state_full` keeps a new permission out.

Proven grants aren't dropped when they end, because `replaces` and the answers depend on them.

A step takes time in proportion to the records in the state, plus the replacements that lead from
a grant in effect back to removed ones.

## The stored state

`State` serializes to one JSON object with the member `format`, now 1. Any other number is
refused before anything else is read, and so is a state with an unknown member or a damaged
record. A version that has to remember something new, for example another kind of record, raises
the number. The other members belong to this crate.

`Step`, `InEffect`, `Row`, `Answer`, `Record`, `Waiting`, `Usage` and `Refusal` can grow without
breaking a caller. A later kind of record can take rows out of `in_effect`. Since that is
always the whole set, a caller needs no change for it.
