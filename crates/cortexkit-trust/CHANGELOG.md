# Changelog

## 0.1.6

- `VerifiedKeyList::release_index_for_kept` gives the keys that may prove a list of releases which was checked and kept while its key was active: active and retired ones, never a compromised one.

## 0.1.5

- `VerifiedKeyList::active` gives every key that may sign something new for a purpose, for a signature that doesn't name its key.

## 0.1.4

- `Purpose::AccountKey` for the keys with the purpose `account-key`, which certify
  the signing keys of accounts. `for_new` now finds an active one. Before, the
  crate didn't know the purpose and refused it with `UnknownKey`. As with
  `device-record`, a closed key has no exception for old records, so an entry
  with a `cutoff` is refused.

## 0.1.3

- On Windows, storing a newer list no longer fails with `LocalStateDamaged`
  because another thread or program reads the store at that moment, and neither
  does the reader. Both wait for the other for up to a second.
- An I/O error of the store no longer counts as damage. The call still fails with
  `LocalStateDamaged`, but the next `reload` or `accept` reads the whole store
  again. After a failed read, `current` keeps answering with the list in use.
  After a failed write it refuses until one of these calls succeeds, because
  the store may already hold the newer list. A damaged store still needs `repair`.

## 0.1.2

- Look up the issuer of a publisher certificate that doesn't name it:
  `VerifiedKeyList::publisher_for_new()` returns the active one, and
  `publisher_for_history(sha256)` the closed one that the list names for exactly
  that certificate. Both also return the key's ID.

## 0.1.1

- A damaged store can now be repaired. `KeyListState::repair(bytes, min_seq)`
  replaces it with a signed list that is at least as new as everything the
  program still knows, and keeps the damaged files in `damaged/`.
  `KeyListState::open_for_repair` opens a store that `open` refuses as damaged.
  Files that aren't owner-only, and links, are still never touched. A
  `KeyListStore` of your own compiles unchanged and stays damaged unless it
  implements the new `repair` method.
- A list that contradicts the stored one is still refused, but now it is kept, up
  to four different ones. The next list must follow the current list and every
  refused one, also after a restart. Before, a key that only the refused list had
  closed could come back. `KeyListStore` has two new methods for this, `conflicts`
  and `keep_conflict`; without them, a program remembers the refused lists until
  it ends.

## 0.1.0

- First version: verify a signed list of public keys against a root key supplied
  by the caller, refuse older and contradicting lists, and look up which key may
  sign what. The optional `file-store` feature keeps the accepted list in
  owner-only files that several programs on one computer can share.
