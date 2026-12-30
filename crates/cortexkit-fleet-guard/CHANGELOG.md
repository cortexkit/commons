# Changelog

## 0.3.13

- `Guard::denies_kept` reads the denies of a fleet that the computer may have left, for a module that keeps a "Don't allow" when the computer moves to another account.

## 0.3.12

- The contract no longer lets a module go by the order of messages when a "caught up" names no question.
- A hold is acknowledged only after a book has named the fleet: `CarrierBook::question` gives nothing before.

## 0.3.11

- A removal or a deny of a state that came from another computer no longer keeps a recovery
  waiting for ever: its signed container is taken when the carrier brings it back.

## 0.3.10

- Shared permission rows are paused after a start until the first readable key book that names the
  fleet or says there is none. Modules using `CarrierBook::env` get this without changing their code.
  Denies and local permissions still count. Wait up to five seconds before showing a prompt caused
  only by this pause.
- A hold in the key book saves a pause that lasts through a restart, a restored backup or a lost
  watch. After the hold ends, only a new catch-up ends the pause. The state format is unchanged.
- To declare `record-hold/v1`, save the pause before acknowledging the hold, acknowledge again
  when the first book of a reopened watch names the hold, ask again after it ends, and serve
  `fleet.recovery_inventory` only to Connected Devices with the matching hold and fleet. During
  recovery, resend own removals and denies until their signed containers come back, even if the
  carrier already took them over. See [The hold](CONTRACT.md#the-hold).

## 0.3.9

- **A module that was stopped while its computer was removed and came back pauses at its start.**
  Before, it saw the same fleet as when it was stopped, and its old permissions counted until the
  removals arrived. It needs Connected Devices 0.1.8, which names each `membership`. The guard keeps
  the last one in its state, so a module that takes `Env` from `CarrierBook::env` has nothing to do.
- `Taken::membership_changed` and `Env::membership` are new. `Taken::changed` counts it.
- The state stays readable for older versions. After going back to one, a computer pauses once and
  catches up again.

## 0.3.8

- A backup from before the computer left its fleet starts a pause when it's restored. Its mark
  still fitted, so old shared permissions counted again although removals could be missing.
- `CarrierBook::question` and `CarrierBook::answered` name the question for all records, for a
  Connected Devices that provides `fleet-resync-request/v1`. Without a name, a "caught up" that was
  already on its way could end the pause too early.
- The contract says when to ask again: some time after the last delivered record, because each
  question starts the delivery from the beginning.

## 0.3.7

- Ask `Guard::counts_from` before offering a shared permission. It tells when each draft row
  can keep all its actions despite removals that count now.

## 0.3.6

- **A computer that comes back to its fleet is paused until it has caught up.** Before, its old
  permissions counted again at once, also one that the person had taken back while the computer
  was in no fleet. Going to another fleet and back pauses now even if nothing of the other one was
  caught up with.
- After a change of fleet, ask the carrier for the records again before you pass
  `records_caught_up` on, as after `opened`.

## 0.3.5

- **A removal and a "Don't allow" that are dated up to 48 hours ahead count at once.** Before, a
  "no" from a phone whose clock was more than five minutes ahead counted only when its time came,
  and until then everything went on as if nobody had said it. Grants and lifts still wait.
- One that your saved state holds as waiting counts at the first step after the update, also while
  the keys can't be read. Nothing has to be delivered again, and the update from 0.3.3 or 0.3.4
  starts no pause.
- A new "allow" for the same thing that is dated before such a removal is answered `removed`. The
  person can allow it again only after the date of the removal.
- A "Don't allow" that is dated more than five minutes ahead can't be lifted at once: the lift waits as
  `issued_in_future` until five minutes before its own date. Tell the person when that is.
- Until all computers have this version, some of them can go on waiting for such a record, for up
  to 48 hours.

## 0.3.4

- **`CarrierBook` reads the key book of Connected Devices** and gives the guard the trusted keys and
  the current fleet together. So a module notices when its computer leaves the fleet, for example
  because the person removed it from the account, and nothing shared counts there any more.

## 0.3.3

- One signing device can take at most a quarter of the room for removals, and a quarter of the
  room for denies and lifts. The last eighth of both is for this computer's own records. Before,
  one paired device could fill the room, and then the person could take nothing away.
- This also holds for a removal, deny or lift whose signature can be checked only later. If it
  finds no room then, it waits as `guard_unavailable` and doesn't count. Before, it always
  counted.
- The new limits are public constants, `MAX_REMOVALS_PER_SIGNER`, `REMOVALS_KEPT_FOR_OWN` and their
  counterparts for bytes and for denies.
- The mark also names removals, denies and lifts whose signature couldn't be checked yet. A
  backup from before their arrival is noticed now. A computer that holds such a record pauses
  once after the update.
- The contract says that after a pause by `opened`, a module passes `records_caught_up` on only
  once it has asked for the records again.

## 0.3.2

- **Permissions that a person gave with a tap.** A grant that a device signed with its second key
  counts if the permission is an everyday one (`cingulate_grant::everyday`) and this computer
  takes a tap. Set `Env::tap` for each step from the computer's own setting. Without it such a
  grant waits as `guard_unavailable`; where the person has to be checked it waits as
  `needs_check`.
- When the same grant also comes in a container that a first key signed, that container takes the
  place of the tapped one, whichever came first, also when the keys were away meanwhile.
- One signature over a list can cover up to 64 records.
- The stored state has format 3 while it holds a proven grant of this kind.

## 0.3.1

- The same as 0.3.0, which never reached crates.io: its release stopped before the upload.

## 0.3.0

- **A shared "Don't allow".** The guard takes in denies (`fleet-deny/v1`) and their lifts
  (`fleet-deny-lift/v1`). `InEffect` has `denies`, always the whole set, and `denied`, which
  answers whether one stands against a request. **Ask it before anything else, for every target
  of a request:** a deny wins over every permission, also your module's own, and it counts while
  the guard is paused. Without this call a shared "Don't allow" does nothing in your module.
- New: `Guard::forbid` for a "Don't allow" that a person says on this computer. It counts in
  the same step.
- **Breaking:** `removals_to_sign` is `records_to_sign` now and gives removals and denies, each
  with its kind.
- A deny that this version can't read stays in the state for a later version.
  `InEffect::unread_denies` names it; say so in your module's health.
- `records_held` hands back removals, denies, lifts and grants in this order.
- The stored state has format 2 while it holds a deny or a lift, and format 1 otherwise.

## 0.2.0

- Permissions for emails and websites count. Before, a permission with a resource of the kind
  `email` or `website` was refused for good as `payload_mismatch`. Your `Rules::review` now
  gets them, so decide there which of them your module knows.
- **Breaking:** this crate builds on `cingulate-grant` 0.6 and re-exports it. `ResourceKind` has
  the two new variants. A `Draft` with one of them needs the label that `resource_label` gives
  for the key; `prepare` refuses any other.
- New: `Guard::record` gives the signed container of one grant by its id, exactly as it was
  delivered, also after its delivery time and when it counts no more.
- New: `Guard::waiting` lists the grants that don't count now but still can, with the same
  reason as their answer.
- **Both say `proven: false` when nobody has checked the signature yet.** What such a grant says
  is only the claim of whoever sent it. Never show it as something that the person approved,
  and never offer to confirm it.
- When several containers of one record came before the keys and the record is dated ahead, only
  the one with the good signature stays, as the contract says. The others used to stay, too,
  until the record's time came. It also stays checked while the key book is away.

## 0.1.0

- The core of a guard for signed fleet permission records: it takes in grants and removals,
  answers them, hands them back, works out what's in effect, prepares grants for a card, makes
  removals, and pauses after a restore until it has caught up. It has no store, no clock and
  no network of its own.
- Published cases in `test-vectors/fleet-guard-v1`.
- A record whose id is held by another one that nobody could check yet is refused as
  `record_unsettled` and can come again, so a false record can't push a genuine removal aside
  before the keys are there.
- `State::usage` tells how full a state is, with its limits.
