# Changelog

## 0.1.0

- The core of a guard for signed fleet permission records: it takes in grants and removals,
  answers them, hands them back, works out what's in effect, prepares grants for a card, makes
  removals, and pauses after a restore until it has caught up. It has no store, no clock and
  no network of its own.
- Published cases in `test-vectors/fleet-guard-v1`.
