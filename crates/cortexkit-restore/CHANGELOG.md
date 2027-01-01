# Changelog

## 0.1.25

- **For modules:** `Call::parse_with_extras` reads `--facts <JSON>` of `restore --here`, beside `--since`. Until now the contract described `--facts`, and the library refused it.

## 0.1.24

- **For modules:** `todo_sentences` in the answer gives each row of `todo` your own sentence, which `ck restore` prints in a terminal. The library keeps it in `Answer::extra`. Contract text only.

## 0.1.23

- **For modules:** `"check_first": true` in the manifest has your `--check` asked before anything is done for the other modules, if it can rule out the whole restore (`RestoreMember::check_first`).
- **For modules:** a small file of facts in your backup lets you say before the person's yes that a backup doesn't fit this computer (section 5, "Facts for the plan").

## 0.1.22

- **For modules:** `ck` asks only a running module what is newer here than the backup (`restore.here_since`). It asks a stopped one `restore --here`, without `--since`. Contract text only.

## 0.1.21

- **For modules:** the contract says which variables a restore command gets, and that the program of a `running` module also gets `SUBC_CONNECTION_FILE`. Contract text only.

## 0.1.20

- **For modules:** a module that learns only later which of its old rows it still needs may keep the path of the old folder and read there for up to 30 days, instead of copying everything before it is ready. Contract only.

## 0.1.19

- **For Backup and Restore:** the answer to `restore.active` can name the modules whose data a restore has only half replaced (`RestoreActiveReply::half_placed`), also when no run is under way.

## 0.1.18

- **For modules:** the query `restore.here_since` says before the yes what a backup of this computer's own older state would take away because it's newer. `HereSinceRequest` and `Call::parse_with_since` read it. A module that doesn't list it is asked as before.

## 0.1.17

- **For modules:** a start that refuses restored data can say why: `Restored::refuse_with` writes `values` and `causes` beside the code into `restored-refused.json`. `Restored::refusal` reads them. A reader of an older version goes by the code, as before.

## 0.1.16

- Contract: the rule on removed rights is about rights that another module holds or was told about. A permission that only the module itself holds comes back at an undo. Text only.

## 0.1.15

- Contract: a removed right stays removed. A place refuses while its removal still waits for another module; an undo keeps the right removed, sends an unconfirmed removal again and asks for no new right before that. Text only.

## 0.1.14

- Contract: after an undo, a task counts as due when one of its regular times lies between the restore and the undo, also when its saved due time is older. It moves to its next regular time after the undo. No change to the types.

## 0.1.13

- **For modules with `copy`:** after an undo, `ck` leaves `undone.json` in the data folder when the module had run on the restored data. The next start moves everything that was due in between to its next regular time and deletes the file (`folder::Undone`).

## 0.1.12

- **For modules that number things for others:** at an exchange, a plain counter goes on above every number used before, also on a new computer. Text only.

## 0.1.11

- **For modules with `copy`:** receipts of keyed requests can lie in a file of their own that isn't exchanged. Text only.

## 0.1.10

- The contract allows the receipts of keyed requests to go along into the store that takes the place, instead of a list beside it.
- A repeated request may be done again when its whole effect was in the store that left.
- The contract says how work goes on after an undo: as after a restart, without catching up what was due in between.
- The contract says that no id from before an exchange may name something new after it, for modules whose ids come from a counter.
- A store that can't be read stops the exchange only for a module whose repeated request could run a command or cost money, such as a runner. For the others a
  place with a confirmed row `unreadable` goes on, and so does an undo.

## 0.1.9

- The contract says how a module keeps a repeated request from being done twice after a restore or its undo: whoever makes the
  exchange first writes a list of the requests that the outgoing store knew.
- An undo may finish at the module's next start, as a place already could. The answer then says `"pending_start": true`:
  `Answer::with_pending_start` and `Answer::pending_start`.

## 0.1.8

- The contract allows a program that can't read its store beside the running module to refuse
  `restore --here` with `in_use`, if the module lists the live query.
- The contract says that the `undo` of `restored.json` names the folder with what was here before. It can lie inside of the
  undo folder of the step.
- The contract says when a module can't take `copy`, and that `ck` refuses a module without a known good version.

## 0.1.7

- `Handoff::check_source` compares the folder with the confirmed plan: whether both are about
  this computer, and else whether both name the same one. Every module does this in every phase.
- The contract says where the question of the service has its facts from: `restore.backup_seen`
  of Backup and Restore and `restore.computers_seen` of Connected Devices (section 5).
- The contract keeps two things of `lost` apart: `machine_id` says where the backup comes from,
  `account_device` says which entry leaves the account. A backup without a machine id has no `lost`.

## 0.1.6

- The contract says what happens to a Fonso that moved between computers before the loss, lives on a
  third one, or was in the middle of a move when the backup was made (section 2). The code is the same.

## 0.1.5

- `Handoff::verify_with` calls back with the bytes read so far. A command that hashes
  a large database writes its progress lines from it.
- `undelivered` can name the module or the computer that still waits: `Answer::undelivered`.
- The contract asks a command that checked or copied for a while to ask about the run
  once more before it exchanges anything.

## 0.1.4

- `check_relative_path`, the contract's rule for paths, is public, for modules
  that want to check the names below a folder that they bring back.

## 0.1.3

- `Answer::with_causes`: a refusal with a code of the module's own says what it means. The contract asks for it.
- `Restored::refuse_in` writes a module's refusal when `restored.json` itself can't be
  read, for example because its format is newer. `Restored::refuse` needs the read document.
- `Answer::no_room` makes the refusal for too little space with its two sizes in
  `values`. The contract shows the form, which it had left open.

## 0.1.2

- `Restored::already_refused` gives the code of an earlier start that refused the
  data. A module that finds one must not try again.
- The contract says that restored data gives a module no more time to register, that
  `ck` compares the bytes of a `copy` right before it moves them in, and that every
  try to place starts with an empty undo folder.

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
