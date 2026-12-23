# cortexkit-trust

> [!WARNING]
> **Alpha.** cortexkit-trust is in early development and is not yet released for general use.
> Breaking changes will happen between versions, including changes to its settings,
> stored data and interfaces. Pin an exact version if you depend on it.

Checks a signed list of public keys, and never goes back to an older one.

A program that downloads signed files needs to know which keys to accept, and to
learn about a new or withdrawn key without being replaced itself. For that, one
root key signs a short list of the keys in use. This crate checks such a list
against a root key that the caller supplies, compares it with the last list the
program accepted, and answers which key may sign what.

It contains no key: the caller passes the root as a `TrustRoot`. Without the
`file-store` feature it uses no files, clock, network or async runtime.

```toml
[dependencies]
cortexkit-trust = "0.1.1"
```

## Use

- `verify(bytes, &root)` checks the signature over the exact bytes of the list
  before it reads them, and returns a `VerifiedKeyList`.
- `KeyListState::open(root, store, bundled)` loads the last accepted list from a
  store, then tries the lists that were shipped with the program. `accept(bytes)`
  takes a newly downloaded list: a newer one is stored before it is used, the
  same one changes nothing, and an older or contradicting one is refused.
- `VerifiedKeyList::for_new(purpose, key_id)` returns the key only if it is
  active: use it for anything you download or install now. `for_installed_peer`
  also accepts a retired key, for a program that is already on the computer.
  `for_history` returns a key that is no longer active only for the exact older
  file that the list names. No lookup returns a withdrawn key for a new file.
  Publisher certificates don't name their issuer: `publisher_for_new()` returns
  the active one, and `publisher_for_history(sha256)` the closed one that the
  list names for exactly that certificate.
- `FileStore` (feature `file-store`) keeps the accepted list in owner-only files
  under `<data folder>/trust/<root key id>/`. Several programs on one computer
  can share it.

## What the caller must do

- Pin the root key in the program. Never take it from a download.
- Treat `Busy` and `LocalStateDamaged` as "not known", and install nothing new
  while they last. A damaged store may only be replaced by a list that is at
  least as new as everything the program still knows; see the next section.
- Fetch the list; this crate doesn't. If a refresh fails, keep the stored list
  for what is installed, and don't install anything new on it.

## Two lists with the same sequence

If a signed list has the sequence of the stored one but other contents, `accept`
refuses it with `ConflictingList`, and the current list stays in use. The refused
list is remembered, because it may have closed a key that the current one still
allows: the next list must be a valid successor of the current list and of every
refused one, or that key could come back.

- At most four different lists are remembered. A further one is refused in the
  same way, but later lists aren't compared with it.
- `FileStore` keeps them beside the record, so that a restart and other programs
  on the computer know them too. They are removed once a list that follows all of
  them is stored. One that can't be read or verified any more makes the store
  damaged.
- With a `KeyListStore` of your own, a state remembers the lists it refused itself
  until the program ends. Implement `conflicts` and `keep_conflict` to keep them
  longer.

## Repairing a damaged store

A damaged store means "we no longer know the newest list we saw". `accept` can't
get out of it, and deleting the files is worse: then the program forgets how new
its last list was. `KeyListState::repair(bytes, min_seq)` replaces the damaged
record.

- The only reason to call it is `LocalStateDamaged` from `open`, `accept`,
  `reload` or `current`. `Busy`, a refused list or a failed download is not. After
  a failed `open`, get a state with `KeyListState::open_for_repair(root, store)`.
- An error while reading or writing the files gives `LocalStateDamaged` too, but
  the store may be sound. Try `reload` (or `open`) again first: it reads the
  whole store, and if that works, there is nothing to repair. After a failed read,
  `current` keeps answering with the list in use. After a failed write, it refuses
  until the store has been read again.
- `min_seq` is the highest list sequence that the caller knows from somewhere
  other than the store: for example the one named in its own signed release list,
  or the highest one among the lists shipped with the program. A list below it is
  refused. Pass the best value you have: if nothing in the store is readable, this
  is all that keeps an older list out.
- The new list must be signed by the root and be a valid successor of everything
  that is still readable: the recorded sequence (and, at the same sequence, the
  recorded digest), the stored list if it still verifies, the refused lists kept
  beside it, and the current and refused lists this process holds in memory.
  Otherwise the call fails with the matching error and
  the store stays damaged.
- `FileStore` copies the damaged files to `damaged/` beside the record, in place
  of an earlier set, so that somebody can look at them. If the program stops
  during a repair, the store is either still damaged or repaired, never empty.
- A store whose folders or files aren't owner-only, or are links or other file
  types, is never repaired. That isn't damage but somebody else's change, and it
  stays `LocalStateDamaged` until a person has looked at it. The same holds while
  the disk returns read errors, because the files may still be intact.
- On a store that isn't damaged, `repair` is `accept` with the `min_seq` check.

A `KeyListStore` of your own can offer this by implementing its `repair` method.
Without it, a damaged store stays damaged.
