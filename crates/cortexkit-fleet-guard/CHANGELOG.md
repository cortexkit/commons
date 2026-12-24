# Changelog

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
