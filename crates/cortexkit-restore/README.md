# cortexkit-restore

> [!WARNING]
> **Alpha.** cortexkit-restore is in early development and is not yet released for general use.
> Breaking changes will happen between versions, including changes to its settings,
> stored data and interfaces. Pin an exact version if you depend on it.

Shared Rust forms for bringing a computer's data back onto another computer.
The service keeps the run and the person's one confirmation, `ck` does the
steps, Backup and Restore prepares a private folder for each module, and the
module's own program takes its data over. This crate holds the documents, lines
and rules they share. It touches no store, starts no runtime and never opens a
module's database.

The [contract](CONTRACT.md) is normative; this README only shows how to call the crate.

| Module | What it gives you |
|---|---|
| `manifest` | `RestoreMember::from_value(&value, own_module)` and `from_manifest` for the `restore` member of `release-manifest.json`, with typed `ManifestError` and the contract's defaults. |
| `folder` | `Handoff::open(folder, own_module)`, `Handoff::entry(id)`, `Handoff::verify()` for entry digests, `Handoff::write(folder)` for the document's maker, `Restored` for `restored.json`, and `Undone` for `undone.json`. |
| `call` | `Call::parse(args)` on the arguments after `restore`, plus `parse_or_exit` which writes reason and one usage line to standard error and exits with code 2. `Call::parse_with_extras` also reads `--since` and `--facts` of `--here`. |
| `answer` | `Answer`, `AnswerResult`, shared refusal codes in `answer::codes`, `Progress` with an injectable `Clock`, and `read_lines` for reading a program's standard output. |
| `run` | `RestoreRunRequest` and `RestoreRunReply` (`restore.run`), `RestoreActiveRequest` and `RestoreActiveReply` (`restore.active`), and `HereRequest` / `HereReply` (`restore.here`). |
| `plan` | `Plan` (`cortexkit.restore-plan/v1`), canonical RFC 8785 bytes and SHA-256 digest, and `may_delete` checks against `lost_here` of the whole plan. |

## Folder handoff

```rust
use cortexkit_restore::folder::{FolderEntry, Handoff};

let doc = Handoff::new("example", vec![FolderEntry::new("example/store", "example_store")]);
let temp = tempfile::tempdir().unwrap();
let folder = temp.path().join("handoff");
doc.write(&folder).unwrap();

let opened = Handoff::open(&folder, "example").unwrap();
assert_eq!(opened.module, "example");
let path = opened.entry("example/store").unwrap();
assert!(path.is_absolute());
```

- Entry checks use no-follow metadata on `folder` and each part below it and
  treat every Windows reparse point as a link. They trust the caller's choice
  of the folder's ancestors. This is a snapshot, not a lock: somebody able to
  write into the private handoff folder can exchange a component after the
  check. Keep the folder private.
- `open` checks the document, path syntax, duplicates and links. It does not
  hash every entry's files; call `opened.verify()` before using data whose
  entries carry `digest`. `open` refuses format/module mismatches, missing
  `entries`, duplicate ids, duplicate or nested paths (ignoring ASCII letter
  case), bad path syntax, documents over 1 MiB and more than 4096 entries. Each refusal is its own
  `FolderError` variant and maps to `folder_unreadable`, except `other_module`
  (`other_module`). `update_required` is for the module to say from `formats`.

## Calls and answers

- `Call::parse` takes the arguments after `restore` (for example
  `std::env::args_os().skip(2)` in a binary that dispatches `restore` itself).
  Four forms exist: `--here`, `<folder> --check`, `<folder>` (optionally
  `--replace`) and `--undo <folder>`, each with optional `--run <id>` and
  `--json`. `--run` and `--replace` never go together; `--replace` goes with
  neither `--check` nor `--undo`; `--here` takes no folder and goes with none of
  `--check`, `--replace` or `--undo`. `--json` is stored on `Call` and not
  required by the parser.
- A wrong call prints nothing to standard output: `CallError` has exit code 2,
  `reason()`, `usage()` and `write_report`, and `Call::parse_or_exit` does the
  standard-error report and `exit(2)` for you.
- `Answer::write_to` (or `Progress::write_answer` after progress lines) writes
  the final JSON line at most 64 KiB and returns its exit code (0 for
  `placed`, `would_place`, `nothing`, `undone`; 1 for `refused`). For good
  results `code` must be the result's own name.
- Use `Answer::with_todo` to add a module-owned `Cause` to `placed` or
  `nothing`, without `module` or `started`. `causes::refusal_cause` maps a
  shared refusal code to a `Cause` from the crate's published list without
  adding a field to the restore answer.
- `Progress::worked(done, total)` writes `{"progress": ...}` only when `done`
  changed since the last written line and at least ten seconds of injected
  clock time passed since that line (the first moved counter writes at once).
- `read_lines(stdout, &call, exit_code)` for `ck` checks line sizes, order,
  `result` against the call and exit code, and row limits, and leaves out any
  count-only row whose `count` cannot be read. A row with ids and an unreadable
  count is refused instead. The `{"what": "unreadable"}` row is kept: it marks
  a store here that can't be read and has no count by design.
- `What` preserves the counted noun in rows and progress; use `for_reader()`
  to select a known noun key or the “other data” fallback.

## First start after `copy`

`ck` uses `Restored::write` to put `restored.json` (the handoff document plus
`restored_at_ms`) in the data folder. A module that finishes at its first start calls
`Restored::take(data_folder)?`:

- Took the data over: `restored.done()?` deletes `restored.json`.
- Cannot use the data: `restored.refuse("update_required")?` leaves
  `restored.json` and writes `restored-refused.json` with `{"code": ...}` beside it.
  If `Restored::take` itself fails, for example on a newer format, there is no
  `restored` to call it on: use `Restored::refuse_in(data_folder, "update_required")?`.
- Needs longer than five minutes: `restored.write_progress(done, total, what)?`
  writes `restored-progress.json` with `{"progress": ...}`; `ck` counts the five
  minutes from its last change.

The writers rename completed sibling files into place so a poll never sees
partial JSON.

`Restored::status(data_folder)` (or `RestoredStatus::read`) is the `ck`-side
reader: it checks refusal first (`Refused { code }`), then `TakenOver` when
`restored.json` is gone, otherwise `Pending { progress }`.

## Run, service and plan

- A module asking about a `--run <id>` run sends `RestoreRunRequest::new(run)`
  on channel 0 of its own connection and decodes the reply with
  `RestoreRunReply::decode(bytes)`. It calls `verify_running(run_id)` (or
  `verify_step_for(run_id, own_module)`) and proceeds only on `Ok`. Every
  error's `code()` is `run_unknown`: there is no way around a no, including an
  older service that answers an error body or doesn't know the op.
- `Plan` uses `serde_jcs` (RFC 8785, the same canonicalizer
  `cortexkit-fleet-records` uses) for `canonical_bytes` and `canonical_digest`.
  Plans are at most 256 KiB in canonical JSON, `backup.commit_hash` and any
  `lost.account_device` (the entry's public key, when known; `None` means nothing
  is removed) must be 64 lowercase hex characters, and `left_out[].code` keeps
  unknown strings readable.
- `HereReply::read(bytes)` reads both query reply
  forms `restore.here` allows: the plain object `{"here_now": ...}` and
  `{"result": {...}}`, even when members sit beside `result`. `HereReply`
  serialization always writes the plain object form.
- Build deletion rows with `HereNow::from_all` so the first 200 ids and names,
  full count and digest agree. `LostHere::try_from` carries such a row into
  the plan without rehashing a partial list. Before deleting, pass `here_now`
  rows to `plan.may_delete(module, &rows)`: ids stand in `lost_here` across modules with
  the same `what`; an unreadable store must stand under `module` itself (`LostHere::unreadable_store`). Large rows must also match count and digest; names must
  match wherever both rows show and name the same id. On `Err(NotInPlan)` use
  `not_in_plan.answer(sentence)` or `not_in_plan.refusal()` to answer
  `refused` / `plan_changed` with the new ids and other names.

## Test vectors

`test-vectors/restore-v1/` at the repository root ships with `SHA256SUMS`.
Run the byte-comparison tests with:

```sh
cargo test -p cortexkit-restore --test vectors --features test-vectors
```
