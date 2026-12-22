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
cortexkit-trust = "0.1.0"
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
- `FileStore` (feature `file-store`) keeps the accepted list in owner-only files
  under `<data folder>/trust/<root key id>/`. Several programs on one computer
  can share it.

## What the caller must do

- Pin the root key in the program. Never take it from a download.
- Treat `Busy` and `LocalStateDamaged` as "not known", and install nothing new
  while they last. A damaged store is never reset to an older list.
- Fetch the list; this crate doesn't. If a refresh fails, keep the stored list
  for what is installed, and don't install anything new on it.
