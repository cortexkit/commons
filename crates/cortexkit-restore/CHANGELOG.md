# Changelog

## 0.1.1

- A `comes_back` row can say how many of its kind the backup holds but can't
  give back: `not_readable`, with `CountRow::with_not_readable` and
  `CountRow::not_readable`. Readers of 0.1.0 keep the member without knowing it.
- The contract says where a stopped program finds its data (the folder of
  `storage.backend.path`) and that nothing is compared with a backup's `run`.

## 0.1.0

- Add the shared forms of `CONTRACT.md`: the `restore` release-manifest member,
  the handoff folder document with link-free path checks, content digests and
  first-start handoff files, command-line call parsing, progress and answer
  lines with the `ck` reader, and `restore.run`, `restore.active` and
  `restore.here` types with the canonical restore plan.
- Add the `restore-v1` test vectors with `SHA256SUMS`.
- Keep large deletion rows complete by count and digest, refuse ambiguous
  relative paths on every platform, and publish first-start files atomically.
- Use translatable causes for tasks and shared refusals, and publish the open
  set of words for counted rows and progress.
