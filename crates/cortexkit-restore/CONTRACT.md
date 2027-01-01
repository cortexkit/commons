# Bringing a computer's data back: the contract for a module

When a computer is lost, its backup can be brought back onto a new one. The CortexKit service keeps the run and the
person's one confirmation, `ck` does the steps, Backup and Restore prepares a private folder for each module, and the
module's own program takes its data over. This crate has the forms that they share. It touches no store:
how a module takes over a database is the module's business.

Statements marked **[pinned]** are what other programs rely on.

## 1. The member of the release manifest

**[pinned]** A module says how it is brought back in its `release-manifest.json`:

```json
"restore": {
  "how": "command",
  "how_joined": "running",
  "after": ["entorhinal"],
  "replaces": "folder",
  "copies": true,
  "entries": {"example/local-history": "this_computer"},
  "secrets": ["example-service."]
}
```

| Member | Values | Meaning |
|---|---|---|
| `how` | `copy`, `command`, `running`, `nothing` | required. `command`: the program is called while the module is stopped. `running`: the same call while it runs. `copy`: `ck` puts the files into place |
| `how_joined` | the same | instead of `how` when another computer of the person is still in the account |
| `after` | module ids | modules that have to be back before it starts. One that isn't installed or has nothing in the backup is passed over. It's only about the order: all modules with `command` or `copy` are stopped together before the first one is touched |
| `replaces` | `folder` (default), `entries` | only for `copy`: the whole data folder is exchanged, or only the entries that come back. `entries` is for a module that shares its folder with something that `ck` doesn't stop |
| `aside` | relative paths | only with `"replaces": "entries"`: what else has to leave the data folder, without a replacement. An undo puts it back |
| `copies` | boolean, default `false` | the program copies the files instead of moving them, so it needs the room twice for a while |
| `entries` | entry id to `this_computer` | entries that come back only on the computer that they are from |
| `secrets` | prefixes | the beginnings of the names of the module's own secrets that the Credential Vault may bring back |
| `keep_settings` | JSON pointers | settings that belong to one computer, such as a folder or a port. The new computer keeps its own values |
| `check_first` | boolean, default `false` | since 0.1.23. The module's `--check` can rule out the whole restore, for example because this computer isn't connected with the right one. `ck` prepares and checks it before it downloads, places or changes anything for the others |

**[pinned]** At most 32 modules in `after`, 256 `entries`, 16 `secrets`, 16 `aside` and 64 `keep_settings`. A prefix is 2 to 128 characters of
`a-z`, `0-9`, `-`, `_` and `.`, and ends in `.` or `-`, so that `slack.` can't reach `slackbot.`. A module that stands in its own
`after` is refused. Unknown members are passed over; an unknown value of `how`, `how_joined` or `replaces` is an error, because
nobody can guess what it asks for.

## 2. The folder

**[pinned]** The folder holds the module's entries and `restore.json`:

```json
{
  "format": "engram-restore/v1",
  "module": "example",
  "run": "01JTESTACCT00000000000000N",
  "restore_run": "rr_5f0c…",
  "undo": "/private/path/undo/example",
  "computer": {"name": "Study", "machine_id": "01JTESTACCT00000000000000M"},
  "made_at_ms": 1798286400000,
  "this_computer": false,
  "entries": [
    {"id": "example/store", "path": "example_store", "read_at_ms": 1798286390000, "to": "store.db", "to_is": "file",
     "formats": {"store.db": 14, "sessions": 3}, "digest": "…"}
  ]
}
```

- `run` is the backup's id, the same on every computer. Backup and Restore writes 32 lowercase hexadecimal characters, or 26 of an older form. A reader
  takes 1 to 64 letters, digits, `-` and `_`, so that a later form needs no new version of every module. `restore_run` is the id of this restore; the module sends it to the service (section 5). Nothing is compared with `run`:
  that this is the confirmed backup is proven by `document_sha256` of the step.
- `undo` is an empty private folder that the service made, on the disk of the module's data. What the program replaces goes there and
  nowhere else.
- `entries[].path` is a folder inside the handoff and is read, never built from `id`. `to` is the place, relative to the module's data
  folder, where the installed version of the module keeps this entry: for a database the file itself.
  `to_is` says what that place is. `file`: the entry's folder holds exactly one file, and that file becomes `to`, whatever its name was.
  `folder`: what the entry's folder holds becomes the content of the folder `to`. Whoever places by `to` refuses an entry without both, with another
  word, or with `file` and more or less than one file. Nobody guesses it from a name or from what lies there now.
- `entries[].formats` are the numbers that the module declared under `stores` and `formats` in its release manifest **when this entry was
  read**. An entry that was carried over from an earlier backup keeps those of its own time.
- `entries[].digest` is the SHA-256 of the lines `<sha256 of the file>  <path>\n` of all its files, sorted by path as bytes. The path is UTF-8,
  relative to the entry, with `/` between its parts and no leading `./`; a file name with a line break is refused. All digests are lowercase
  hexadecimal, without a prefix.
- `computer` is where the data comes from. Never take over its `machine_id`.
- With `copy`, `ck` puts the same document into the data folder as `restored.json`, with `restored_at_ms` added, before the module's
  first start. What was in the data folder before stands in the folder that **this document** names as `undo`, under the same relative path; the module may read
  it there at that start and changes nothing in it. `ck` may name a folder inside of the undo folder of the step, so a module takes the path from `restored.json` and
  compares it with none. The folder is always there; it's empty if nothing was here. **When the module has taken the data over, it deletes `restored.json`; that's how `ck`
  knows.** If it learns only later which of its old rows it still needs, for example because another module has to say so, it keeps the folder's path in its own data
  before it deletes `restored.json` and doesn't wait (since 0.1.20). It may then read there, without changing anything, until it's done and for at most 30 days after
  `restored_at_ms`. The folder can be gone any time; then the module gives up on those rows. A second restore moves the module's data, the kept path included, into a new
  undo folder: at that start the module reads the path there and goes on with both folders. If it can't use the data, it leaves the file, writes `restored-refused.json` with `{"code": "update_required"}` beside it, and
  `ck` puts the old state back. The module writes each of these files under another name first and renames it, because `ck` reads them while the
  module runs. A module that has done neither after five minutes of running counts as failed. One that needs longer writes `restored-progress.json` with
  `{"progress": {…}}` as in section 4, again whenever work went on; the five minutes count from its last change. The codes are those of a refused command (section 4), or
  one of the module's own; each puts the old state back. The file may also carry `values` and `causes` (since 0.1.17), with the meaning that they
  have in a command's refusal (section 4): a code of the module's own needs `causes`, or the person only reads a general sentence. A reader that
  doesn't know them, or can't use them, still goes by `code`.
- **[pinned] The module registers within its usual time, restored data or not.** The service ends a program that hasn't registered within that time (120 seconds, if
  the module's entry sets no other), whatever progress it writes. So what can take longer than a few seconds, such as converting or checking a large database, comes
  after the registration, and the module isn't ready until it's done. A takeover that is quick may come before, as with any start.
- **[pinned] A refusal stays.** The service may start the module once more before `ck` stops it. A start that finds `restored-refused.json`
  opens nothing, tries nothing again and changes nothing: `Restored::already_refused` gives the code. Otherwise a second try could succeed after
  `ck` has already decided to put the old state back.
- For `copy`, `ck` compares every entry's bytes with its `digest` right before it moves the entry into the data folder on the same volume. So what the backup
  checked about a database when it was made still holds, and the module doesn't have to check the whole file again.

**[pinned] A Fonso that moved.** Before the loss a Fonso may have moved from one computer to another. Then the backup and the store here can
both have its conversation, or the Fonso lives on a third computer now, or the backup was made in the middle of the move. Every module that
keeps something for a Fonso or a conversation follows the same rules, because messages, summaries and tasks of different ages don't fit
together:

- **What lives here stays as it is here,** with everything that belongs to it, when the backup is another computer's. The backup's version of it isn't
  used, also when it's newer. It lives here when the module's own store has it and no move has closed it here. If a move closed it here
  and the backup's is open, the backup's is used. A module that can only take over its store as a whole refuses with
  `fonso_not_made_here` instead. With this computer's own backup, the backup's version is used, as for everything else.
- **What came from a backup and wasn't used since is no second version.** The Fonso may live on another computer and move here later. The module then
  answers as for a copy that stands at the cut, and what arrives takes its place. If something was written into it here since the restore,
  these are two versions that went on apart, see the next rule but one. The module remembers over a restart that nothing was written.
- **The module that keeps the messages also compares them.** The lost computer may have gone on with the conversation after the other one had taken
  the Fonso over. If what arrives doesn't contain everything that the restored copy has, these are two versions that went on apart. The module compares the
  messages of the same conversation themselves: an equal number or text of the last one proves nothing. If it can't compare them, it answers
  the same.
- **Two versions that went on apart stay as they are, both.** The move ends, the Fonso stays where it lives, and the person is told that the conversation here
  has messages which the other computer doesn't have. No module picks one by itself. A question that lets the person choose one for all
  modules needs a member of its own in the move contract; until `entorhinal` offers it, the page about restoring says so.
- **A move that wasn't finished when the backup was made ends with the restore.** Nobody goes on with it: the module that led it has forgotten
  it. So a module lifts a freeze for a move that was leaving, drops what it had only received, and keeps no reservation that waits for the
  other computer. Where the Fonso lives then decides alone. `entorhinal` settles that before it says that a Fonso lives here: if the other
  computer had already taken it, it lives there.
- **A restored Fonso acts only after its home is confirmed.** The module that names the owners of conversations to the service (`scope.sync`) names those of a
  restored Fonso and its workers only when `entorhinal` has said, after the restore, that it lives here; without an answer, also offline, it
  names none. So no other module can write into a restored conversation of a Fonso that lives somewhere else.

**[pinned]** A reader refuses: another `format`; a `module` that isn't its own; no `entries` member; an entry id or a path that
stands twice; a path that is not clean and relative; a path that
leaves the folder through a link, or an entry that is itself a link; a document over 1 MiB; more than 4096 entries. A path that
lies inside another entry's path counts as twice; an entry whose `digest` is there and differs. It passes over members that it doesn't
know. `restore_run`, `undo`, `to`, `to_is`, `formats` and `digest` may be missing (a restore by hand, an older backup).

**[pinned]** A clean relative path uses `/` between parts. A reader refuses absolute paths (`/data`), empty parts (`a//b`), `.` (`a/./b`),
`..` (`a/../b`), parts ending in a dot (`a./b`) or a space (`a /b`), parts containing a backslash (`a\b`), a colon (`a:b`) or a control
character (`"a\tb"` in JSON), and Windows device names `CON`, `PRN`, `AUX`, `NUL`, `COM1`–`COM9` and `LPT1`–`LPT9` (any case, even with an
extension, as in `aux.txt`). Entry paths differing only in ASCII letter case (`Data` and `data`) also count as twice. These are all
`folder_unreadable`: a folder from one system must not name a different place or device on another.

## 3. The call

**[pinned]**

```
<program> restore --here [--run <id>] --json                changes nothing; says what a restore would delete here
<program> restore --here --since <ms> --json                the same for a backup of this computer itself, by hand; only for a module that lists `restore.here_since`
<program> restore --here --facts <JSON> --json              the same with the module's own facts from the chosen backup, only if the backup has some (section 5)
<program> restore <folder> --check [--run <id>] --json      changes no data; says whether it would work
<program> restore <folder> [--run <id>] [--replace] --json  takes the data over, all or nothing
<program> restore --undo <undo folder> [--run <id>] --json  puts back what was replaced
```

- `ck` always passes `--run`. The program then asks the service about the run (section 5), over a connection of its own that needs no
  registration, because it's called while its module is stopped. From there it has its step, its folders, where its data lies and what may
  be deleted. It refuses if the arguments say something else.
- **The environment is small.** `ck` passes on `HOME`, `USERPROFILE`, `LOCALAPPDATA`, `APPDATA`, `SystemRoot`, `TMPDIR`, `TMP`, `TEMP`, `XDG_CONFIG_HOME`,
  `XDG_DATA_HOME`, `XDG_RUNTIME_DIR` and `LANG`, nothing else. The program of a `running` module also gets `SUBC_CONNECTION_FILE`, the connection of the service
  that this restore belongs to (from CortexKit 0.25.68 on), because it hands the call to its running module.
- **Without `--run` it's a restore by hand.** If it would delete something for good, the program refuses with `would_delete` and names it in
  `here_now`, unless it's called with `--replace`: "the person has confirmed what `--check` named". `ck` never passes `--replace` in a run.
- `--here` answers `nothing` with `here_now`, or `refused`. It reads the module's data without changing it, whether the module runs or not; a module that lists
  the live query (section 5) may refuse with `in_use` while it runs, if its program can't read the store safely then. `ck` asks it before the
  person's yes unless the running module answers itself (section 5), and again with `--run` once all modules are stopped and before anything is changed. A program with
  something that another module doesn't have yet, such as a usage record, refuses with `undelivered`.
- `--check` may take the module's lock and may make an empty data folder. It changes nothing else.
- The destination is never an argument. By hand the program finds its data by its usual rule; if it has none for a stopped module, it
  refuses with `no_destination`.
- Doing it twice is harmless. `--undo` works on an undo folder that is empty, half filled or full, because the program may have been
  cut off at any point; from an empty one it changes nothing.
- **An undo throws nothing away.** It can come after the module has started with the restored data, when the person takes a whole run back
  because another module failed. What the module has then goes into `taken-back/` inside the undo folder before the old data comes back;
  if `taken-back/` is already there, that part of this undo is done. `ck` says before the person's yes that what was done here since is taken back,
  too, and that it's kept for 30 days. So no program refuses an undo because of newer data, and there's no flag for it. A program needs nothing
  from the new files, which the module may have converted. It opens them only to carry over what must never be lost, such as usage records.
- **A removed right stays removed.** A module may still have to tell another one that a right is gone, for example that the vault takes back a key's grant.
  This is about rights that another module holds or was told about. A permission that only this module holds comes back with the older store: that is what the person takes back, and `ck` says so before their yes.
  - At a place it refuses with `undelivered` as long as such a removal waits: nothing has changed yet, and the person can start the other module first.
  - At an undo it doesn't refuse, because the person may be taking the run back exactly because the other module doesn't work. It writes into the store that
    comes back, in the same step, every removal since the place: the right counts as removed in this module, whatever the older store says, until the person gives it anew.
  - Those that still wait, and those of which nobody knows whether they arrived, are sent again. A removal may name more than one right, such as everything that one installation was
    given. So the module asks for no new right of that kind before the old removal is confirmed; then a late one can't take a newer right away. An id that a removal names is never used
    for something else (see "No old id for something new").
  - A confirmed one is sent again only if the other module's undo brought back an older state in which the right still stands. The Credential Vault stays as it is in a restore, so
    nothing confirmed is sent to it again.
  - If the leaving store can't be read, the rule for that below holds.
- **What was sent once isn't sent again after a swap.** A place and an undo both exchange a store for one that is older in part, and the
  modules around it may still repeat a request that the other store had accepted (a runner's `send_id`, for example). So whoever makes the exchange, the stopped
  program or the module at its next registered start, first reads the store that leaves. A module knows its keyed requests again in one of three ways:
  - **Simplest: the receipts aren't exchanged.** They lie in a file of their own that is no entry of the backup, so a place and an undo leave them where they
    are. That's the way for a module with `copy` and `replaces: entries`, for which `ck` makes the exchange. It fits receipts that say nothing on another computer.
  - **If the store is exchanged as a whole: the receipts go along.** They are written into the store that takes the place, in the same step as the files. A repeat then gets the
    answer of the first time.
  - **Otherwise a list beside the store**, which no swap exchanges. It holds what is needed to know the requests again, never their content, is on disk before the first
    file moves and stays at least 30 days after the last swap. After a swap the module answers a repeated request from the store's own receipt if there is
    one. If only the list knows it, the outcome is unknown: it says so for good, and neither does it again nor asks for another try.

  **This is about requests whose effect lies outside of the data that the exchange replaces**, such as a paid request, a message to another computer
  or service, or something new that others already know. A request whose whole effect was in the store that left, such as a message in an inbox
  of this module, may be done again: its effect left with it, and answering "unknown" would lose it for good. Something that may already have been handed to another module, such as a message
  to a runner, is of the first kind, also if no answer came: whoever sends it again keeps the sender and the id, and takes the other module's "unknown" as final.
  A module that can't tell the two apart treats a request as the first kind.

  Ordinary work writes nothing for this.

  **If the store that leaves can't be read**, it depends on what a repeat would do:
  - **A module whose repeated request could run a command or cost money exchanges nothing**, neither at a place nor at an undo, and says so. A runner is such a
    module (`llm-runner/v1` §9.8). The confirmed row `unreadable` (section 4) doesn't change that.
  - For every other module a place goes on after the person confirmed the row `unreadable`, and an undo goes on, because a store that came back damaged is the best
    reason for one. The unreadable files stay with the others that left. The `sentence` of the answer says that it isn't known what was sent in the
    meantime, a list that is kept notes that it's incomplete, and what is in no receipt and in no list counts as new. Without that confirmation a place exchanges nothing.
- **No old id for something new.** Ids that other modules store must never name a second thing, also not after a swap: a tool call's `call_key`, a run, a card,
  a request to the Spending Tracker. A counter in the older store starts again at a number that the store which left has used since. So a module whose
  ids come from a counter mints something unique at each exchange and puts it into every id that it makes from then on, or takes random ids. It never tries to go on
  from the highest number in a store, because a store that can't be read doesn't tell it. A module that has to keep plain numbers, because other modules compare them,
  keeps the highest one in a file that no exchange touches, and at each exchange goes on from the larger of the next number and the current Unix time in
  milliseconds: on a new computer nobody knows how far the lost one had counted.
- **After an undo the module goes on as after an ordinary restart**, with the work that it had before the restore: that is what the person took back.
  Two limits hold if it admitted any work on the restored data in between:
  - It does nothing that its receipts or its list name as accepted in that time. A runner starts no waiting send by itself (`llm-runner/v1` §9.8).
  - It catches up nothing that was due in that time, such as a timer: the restored one may have done it. The next one is the first after the undo.
  A module with `copy` can't know this by itself, because `ck` puts its data back. So `ck` puts `undone.json` into the data folder before the module starts again:
  `{"v": 1, "restore_run": …, "restored_at_ms": …, "undone_at_ms": …}`. The module moves what was due between the two times to its next regular time after the undo, in one
  commit, and
  then deletes the file (`Undone`). It does the same with everything that is due if it can't read the file. A task with a regular time between the two counts as due then, also when its
  saved due time lies before the restore: the restored data may have worked it. `ck` writes none if the module never ran on the restored
  data, waits for nobody to delete it, and takes an old one away at the next restore.
- **An undo may finish at the next start in the same way.** `--undo` then checks the open step (section 4), moves the old files out of the undo folder into a
  place of the module's own, writes a receipt that names the run and both stores, and answers `undone` with `pending_start` (section 4). What the module has now stays where it is until that start makes the exchange; before it, the module admits no work. The start goes by the receipt and doesn't ask for the run again, which may be
  over. Called again before that, `--undo` changes nothing and answers `undone`. As long as the exchange is open, `--here` refuses, so no other restore begins, and the
  module says in its health what it waits for. Such a module keeps what leaves out of use in its own folder, outside its backups, and deletes it 30 days after the
  exchange itself, by its own receipt; a missing path is never a reason to delete anything.
- After a restore nothing runs, sends, asks or rings by itself. What was under way is marked as "may have been done".

**[pinned]** Exit codes: 0 when it answered `placed`, `would_place`, `nothing` or `undone`; 1 when it answered `refused`; 2 for a wrong
call, with the reason on standard error and no answer. Everything else counts as failed.

## 4. What it prints

**[pinned]** Lines of JSON on standard output, each at most 64 KiB. Progress lines, then one answer as the last line:

```json
{"progress": {"done": 1, "total": 2, "what": "chats"}}
{"result": "placed", "code": "placed", "sentence": "Two chats came back.",
 "comes_back": [{"what": "chats", "count": 2}],
 "here_now": [{"what": "fonsos", "count": 1, "ids": ["agent_1"], "names": ["Juniper"]}],
 "needs_bytes": 0, "undo": "/private/path/undo/example", "todo": [{"code": "switch_on", "group": "settings", "values": {"count": 3}}]}
```

- **A command that checked or copied for longer than a few seconds asks the service about the run once more, right before it exchanges
  anything** (section 5). If the run no longer runs, its step or `document_sha256` is another one, or the service doesn't answer, it refuses with
  `run_unknown` and has changed nothing. `ck` ends a command with all its children before the run goes on, so this counts for the case that `ck` itself was ended.
- **A progress line says that work went on.** It's written only when something was done since the last line, never by a timer, and at
  most every ten seconds. `ck` ends a program that says nothing for five minutes. `total` may be missing. Waiting for another module is no
  progress, here and in `restored-progress.json`: after five minutes the run stops with that reason, and the person can go on later.
- `result` is `would_place` (only with `--check`), `placed`, `undone` (only with `--undo`), `nothing` or `refused`.
  `undone` can carry `"pending_start": true`: the module makes the exchange at its next start (section 3), and `sentence` says so. A reader that
  doesn't know the member treats the undo as done, which is right for its order of steps, because the module admits no work before that.
- `code` is 1 to 64 characters of `a-z`, `0-9` and `_`, the first a letter; its meaning never changes, and apps word it. For the
  four good results it's the result's own name. Shared codes for `refused`: `update_required` (the backup is from a newer
  version), `other_module`, `folder_unreadable` (the folder breaks a rule of section 2), `in_use` (the module still runs), `no_room`,
  `no_destination`, `would_delete` (section 3), `here_unreadable` (what is here now can't be read, so nobody can say what would be lost), `undelivered` (section 3), `plan_changed` and `run_unknown` (section 5).
  These shared codes belong to `cortexkit-restore` in `causes-cortexkit-restore.json`; a reader uses that list to make a cause without
  changing the outer answer. Two of them have values, all optional, in a member `values`: `undelivered` names who hasn't received it yet, a `module` (`{"id": "…"}`) or a computer as
  `to_computer` (`{"id": "…", "name": "…"}`), and `no_room` has the sizes `needs_bytes` and `free_bytes`:
  `{"result": "refused", "code": "no_room", "values": {"needs_bytes": 23, "free_bytes": 3}, "sentence": "…"}`. The `needs_bytes` beside `result` belongs to the good results.
- **A refusal with a code of the module's own carries `causes`,** rows of the form `cortexkit.causes/v1` with that code, its group and its
  values, from the module's own list: `"causes": [{"code": "needs_recovery_key", "group": "vault_locked"}]`. Nobody else knows the
  group of such a code. A reader fills in the module, takes `causes` before `code`, and without it shows a general sentence. A refusal
  with a shared code doesn't need the member.
- `sentence` is English and names no module.
- `comes_back` and `here_now` count things. If a count can't be read, a reader leaves out a row without `ids`, but refuses a row with `ids`.
  **`here_now` names by `ids` and
  `names`, in the same order, what the restore would delete for good;** everything else only as a count. `names` may be missing where the caller
  shouldn't read them; the person then sees the count.
- **What the backup holds but can't give back** stands beside the count, already in the preview: `{"what": "credentials", "count": 38,
  "not_readable": 3}` (since 0.1.1). `count` never includes it. An app says the number before the person's yes. After `placed`, the module
  says the same as a row of its `todo`, if the person can do something about it.
- **A row with `ids` always stands for all of them.** Up to 200 it names each one, and `count` is their number. With more than 200 it names the
  first 200, `count` says how many there are, and `ids_sha256` is the SHA-256 of **all** ids, sorted by bytes, each followed by `\n`. A row whose
  `count` is higher than the number of its ids and that has no `ids_sha256` is invalid. An id is 1 to 200 bytes of UTF-8 without control
  characters and stands only once in its row.
- **A store here that can't be read** is a row of its own: `{"what": "unreadable"}`, without a count. The person confirms it in words ("What's here can't be read.
  It's kept for 30 days, and the backup takes its place"), because a damaged store is a good reason for a restore. A module refuses with `here_unreadable`
  only if something could then be lost that nobody may confirm away, such as spending records.
- **Only what would be lost stops a restore.** What a module keeps or carries over, such as a usage record that another module hasn't read yet, is no reason.
- `needs_bytes` is the room that the program needs beyond the folder.
- **`todo` counts only with `placed` and `nothing`.** A row uses the `cortexkit.causes/v1` form, with a code from the module's own
  list, a group and typed values, but never `module` or `started`. In those two results a malformed row makes the answer invalid;
  otherwise a reader ignores `todo`. An app that doesn't know the code shows its group's sentence.
- `todo_sentences` is optional beside `todo`: an object with one sentence for a row's code, such as
  `{"switch_on": "Three automations are switched off. Switch on those you want."}`. It says what the person has to do, in plain
  words, in one paragraph of at most 600 characters. `ck restore` prints it, because a terminal has no cause lists of other modules.
  It names no command and no place in an app. A reader passes over a code without a row, and anything that isn't text.

**[pinned]** `what` says what a row counts or what a progress counter is working on. A reader keeps unknown words as sent and shows
their number with “other data”.

| `what` | What it counts |
|---|---|
| `chats` | Recorded conversations of any kind; `quick_sessions` counts only those that belong to no Fonso. |
| `quick_sessions` | Conversations that belong to no Fonso. |
| `fonsos` | Fonsos. |
| `profiles` | Profiles. |
| `projects` | Projects. |
| `workspaces` | Workspaces. |
| `packages` | Catalog packages. |
| `automations` | Automations. |
| `connections` | Connections to other services. |
| `permissions` | Permissions that are in effect. |
| `answers` | The history of what the person allowed and declined. |
| `removals` | Permissions that were taken back. |
| `devices` | Devices. |
| `credentials` | Saved logins and other credentials. |
| `sign_ins` | Websites where a Fonso's own browser was signed in; those sign-ins are lost and only their number is known. |
| `memories` | Memories. |
| `notes` | Notes. |
| `records` | Records with no more specific word. |
| `settings` | Settings. |
| `files` | Files. |
| `unreadable` | An unreadable store, without a count. |

## 5. The run and the person's yes

**[pinned]** The person confirms once, for the whole run. A module that would ask for a question of its own (removing a computer,
taking over agents, bringing back secrets) asks the service instead, on channel 0 of any connection of its own:

```json
{"op": "restore.run", "run": "rr_5f0c…"}
{"op": "restore.run", "run": "rr_5f0c…", "state": "running", "confirmed_at_ms": 1798290000000,
 "plan_sha256": "…", "plan": {"schema": "cortexkit.restore-plan/v1", …},
 "step": {"module": "example", "phase": "check", "folder": "/private/…/example", "undo": "/private/…/undo/example",
          "document_sha256": "…", "storage": {…}}}
{"op": "restore.active"}
{"op": "restore.active", "run": "rr_5f0c…", "half_placed": ["example"]}
```

- `state` is `running`, `finished`, `stopped` or `expired`. **Only `running` allows anything, and there is no way around a no:** for an unknown run,
  another state, or a service that doesn't know the question, the module refuses with `run_unknown`. The person can still do the
  same in the module's own page, with the module's own question.
- `step` is the module that is being worked on, absent between two. `phase` is `here`, `prepare`, `check`, `place`, `start` or `undo`. A module acts only
  in its own step. The order is: stop all modules, `here` for each, `remove_lost`, `prepare` for each, `settings`, then `check`,
  `place` and `start` for one module after the other. The service gives out a step only when every step before it is done, so the step itself says that they are. Steps that belong to no data of a module (`remove_lost`, `settings`) have `module` and `phase: "place"` without folders.
- **A module with `check_first` is prepared and checked before the rest** (since 0.1.23), right after `remove_lost`. If it refuses there, the run ends, every module starts again as it was,
  and the person reads the module's sentence. It's checked once more right before its `place`, because a long download can lie in between. Use it only if your check can judge at that
  moment: nothing of any other module is back yet.
- `folder` and `undo` are the only folders that count. `document_sha256` is the digest of `restore.json` as Backup and Restore wrote it; the
  service has it from that module itself. With `entries[].digest` it proves the contents.
- `storage` is what the service gives the module at its registration, so a stopped program finds its data in the same place. The data
  folder is the folder of `storage.backend.path` (`…/cortexkit/<module id>`), also for a module that keeps no database there. Without
  `storage`, the module goes by its normal default. `ck` doesn't hand the variables of the module's entry in the settings to the program.
- The module does exactly what the plan names. **It deletes for good only ids that stand in `lost_here` of the plan, under whichever module**;
  with one more it changes nothing and refuses with `plan_changed`.
- `restore.active` names the run that is under way, or has no `run`. Backup and Restore asks it before every backup and makes none meanwhile. `half_placed` lists the modules whose data a restore or its undo has begun to replace and not finished. It stands there without a `run` too, after a stopped restore for example, until the module is whole again: back with the restored data, or as before. Backup and Restore leaves such a module's folder unread and keeps its last copy. A module that is only held, with its data untouched, isn't in the list. An older service sends no `half_placed`; `[]` says that every module is whole.

**Facts for the plan** (since 0.1.23). A module that can tell from a small piece of its data whether a backup fits this computer doesn't have to wait for the whole download.
It writes at most 1 KB of its own into the entry `<module id>/plan-facts` of its backup, a `filetree` with the one file `plan-facts.json` that holds a JSON object. It writes the file at
its start and whenever the facts change (under another name first, then renamed). Backup and Restore hands it out with the list of the chosen backup, and `ck` gives it back to the same module in its question before the yes:
`{"method": "restore.here", "params": {"facts": {…}}}`, and to a stopped module's program as `--facts <JSON>` of `restore --here`.

- It's a hint and no proof: the file can be a moment older or newer than the database beside it, and another version of the module may have written it. So the module checks it like
  foreign data, may refuse early because of it, and checks its real data again later.
- `facts` is absent if the backup has none. That alone is never a reason to refuse.
- Nothing secret belongs in it. A restore never places the file.

**What a restore would delete, asked before the yes.** A module that may delete something for good **lists the query `restore.here` in the management
surface of its manifest**. While it runs, `ck` asks it there: `{"method": "restore.here", "params": {}}` on a management route, as an ordinary local
program (principal `direct`, no scope); `ck` calls Backup and Restore and Connected Devices in the same way. The answer is `{"here_now": [ … ]}`, rows
as in section 4 with `ids` and `names`, or `{"here_now": [], "refused": {"code": "…", "values": {…}}}` with one of the shared codes or one of the
module's own: then there is no plan at all, and the person sees why. It may stand alone or in `{"result": <object>}`; the reader takes both.

- **[pinned]** The manifest decides, not the refusal: modules refuse a method that they don't know in many ways, and `ck` couldn't tell those from
  "I couldn't look". A module that lists the query has to answer it; any refusal of the call ends the plan.
- If the module doesn't list it, or is stopped, `ck` calls `restore --here --json` of its program (`command` and `running`). So that call has to work
  beside the running module.
- **A backup of this computer's own older state (`this_computer: true`) takes away what is newer than the backup** (since 0.1.18). A module where that is more
  than a person would expect lists a second query, `restore.here_since`. For such a backup `ck` asks it before the yes, and then **in place of** `restore.here`:
  `{"method": "restore.here_since", "params": {"since_ms": <n>}}`, with the same answer. `since_ms` is the start of the backup minus one hour. The module names everything
  that was begun at that time or later, and everything whose begin it doesn't know. It may so name something that the backup has after all: less lost than agreed is allowed, more is `plan_changed`.
  `restore --here --since <n> --json` of the program gives the same answer
  by hand. `ck` doesn't call it: only a running module can say that it lists the query. If the module is stopped, `ck` asks `restore --here --json`, and
  its check before the change (`--here --run`) refuses if more would be lost than that named.
  A module that doesn't list the query is asked `restore.here` as always, and never gets `--since`.
- `ck` calls no program of a `copy` module. If such a module deletes something for good at its next start, it has to list the query.
  Nobody asks it again once all modules are stopped, and a stopped one counts as empty. So a module that has to stop a restore because of what it
  holds here, such as a record that another module doesn't have yet, takes `command`.
- `ck` knows the first version of each module that follows this contract, and refuses a backup with data of an older one, of one that declares no
  restore, and of one for which no such version is public yet. A module that brings nothing back declares `"how": "nothing"`.

**What the question says about the backup and the computers.** The plan comes from `ck`, and any program of the same user can write one. So the
service takes no date and no name for its question from the plan. It hears them from the two modules that know, on a connection of the module itself:

```json
{"op": "restore.backup_seen", "account_id": "…", "device": "…", "manifest_id": "…", "commit_hash": "…",
 "made_at_ms": 1798286400000, "fingerprint": "<32 hex>", "machine_id": "…"}
{"op": "restore.computers_seen", "account_id": "…",
 "computers": [{"account_device": "<64 hex>", "fingerprint": "<32 hex>", "name": "Study"},
               {"account_device": "<64 hex>", "fingerprint": "<32 hex>", "name": "Kitchen", "this_computer": true}]}
```

- **Backup and Restore** sends the first one before it answers `ck` about a backup, for exactly the backup that the answer is about, never for "the
  newest one". `device` is the backup's own device. `fingerprint` is the one that the computer's key in the account had when this backup was made. Backup and Restore
  asks Connected Devices for it at each backup and keeps it encrypted with exactly that backup. It is absent when it couldn't be asked then, and is never filled in
  later: a computer can get a new key, and an old backup would then name the wrong one. `machine_id` says where the backup comes from. It stands in the same encrypted record of exactly
  this backup, and is absent when it doesn't. The service keeps the last 64.
- **Connected Devices** sends the second one after each registration, as soon as it has a list that the account service signed, and whenever the list changes: this
  computer and all others of the account that serve, with today's names. A `name` can be missing. `this_computer: true` stands at the one entry whose key this
  computer holds now, and at no other.
  Signed out, or without an account, it sends `"computers": []` without `account_id`, and the service forgets the list before.
- **The service compares the plan with them.** Its `backup` has to be one that was seen, with the same five values, and `lost.machine_id` the one that was
  told for it; if none was told, the plan has no `lost`. Otherwise `restore.begin` is refused with
  `plan_not_confirmed`, and `ck` makes a new plan. Right after a computer has joined, the list takes some seconds, so `ck` tries again for up to 30 seconds before it says so.
- **Which computer the backup is from:** the one entry with the backup's `fingerprint`. If the backup has none, or no entry or several have it, nobody knows it. Nothing else
  counts: neither the backup's device, nor a machine id, nor a name. A computer that was removed and joined again keeps its key, so it's still found.
- **The question names a computer only if it is known in this way.** Otherwise it says "a backup of 27 December" and no name.
- **Only this entry is removed from the account, and never the one with `this_computer`.** A plan whose `lost.account_device` is another one is refused with `plan_not_confirmed`. If nobody knows the computer, or it is this one with the key
  that it still has, nothing is removed. The person can remove an entry under Computers.
- **`joined` is compared, too.** It is true if the account has one more computer besides this one and the one that leaves.
- Both calls answer `{"op": "…"}` and never ask the person anything. A service from before them answers that it doesn't know the operation, and only that means "not needed
  here". Any other error of a service that knows them is a failed report: Backup and Restore then refuses `ck`'s question, too.

## 6. The plan

**[pinned]** `cortexkit.restore-plan/v1`, canonical JSON (RFC 8785); `plan_sha256` is the digest of exactly these bytes.

```json
{
  "schema": "cortexkit.restore-plan/v1",
  "this_computer": false,
  "lost": {"name": "Study", "machine_id": "…", "account_device": "<64 hex>"},
  "here": {"machine_id": "…"},
  "joined": false,
  "backup": {"account_id": "…", "device": "…", "manifest_id": "…", "commit_hash": "…", "made_at_ms": 1798286400000},
  "modules": [
    {"module": "example", "version": "0.2.0", "how": "command", "after": ["entorhinal"], "replaces": "folder", "bytes": 5242880,
     "entries": ["example/store"], "comes_back": [{"what": "chats", "count": 2}],
     "lost_here": [{"what": "fonsos", "ids": ["agent_1"], "names": ["Juniper"]}]}
  ],
  "secrets": {"example": ["example-service."]},
  "settings": {"plan_sha256": "…", "changes": 14, "left_out": [{"module": "example", "key": "folder", "why": "path"}]},
  "left_out": [{"module": "other", "code": "not_installed"}],
  "space": [{"disk": "/", "needed_bytes": 10485760, "free_bytes": 209715200}]
}
```

- `modules` stand in the order in which they are brought back.
- `lost` says two separate things. **Where the backup comes from:** `machine_id`, as the backup itself has it. A module compares it with its own data, for example the vault with the source of its copy.
  **What leaves the account:** `account_device`, the public key of that entry, 64 lowercase hexadecimal characters. It's there only when the backup's fingerprint names exactly one entry (section 5); without it nothing is removed, and the
  restore goes on. `name` is the name that the account has for this entry now, empty without `account_device`. A computer that lost its data folder stands in the account a second time, so `lost` can be there with `this_computer: true` as well.
- **A backup without a machine id has no `lost`, and `this_computer` is false.** Nobody guesses the id from this computer, another one or a name. Nothing is removed from the account then. A module brings back the same as from another computer
  that is known, for example "Always allow" and "Don't allow" of a Fonso, except for what hangs on that computer itself: its identity, its pairings, and what was permitted to one computer.
- **Where the copy comes from has to agree, with `this_computer: false`:** the handoff's `computer.machine_id` and the plan's `lost.machine_id` are the same, or both are absent. Anything else is refused as `folder_unreadable`. With `this_computer: true` the
  handoff names this computer, and the plan has `lost` only if the account has a second entry for it, so only `this_computer` itself is compared. `Handoff::check_source` does all of this. A module
  calls it in every phase that has the folder and the plan, the first start too.
- `backup` names exactly one signed backup of one computer of the account. `commit_hash` is the digest in the backup's signed header (BLAKE3 with a
  domain, 64 lowercase hexadecimal characters). `modules[].entries` may be empty: nothing is downloaded for
  that module.
- `modules[].bytes` is absent when the module's size is unknown, and is zero only when it is known to be zero. A `space` row can
  say `"at_least": true` when some part of the sum is unknown: `needed_bytes` is then only the known part. Without `at_least` the sum is exact.
- `lost_here` is what is deleted for good on this computer. A new id or another name needs a new plan and a new yes. It takes over `count` and
  `ids_sha256` of a row that has more than 200 ids. The module then deletes only if both are still the same: one thing more or fewer needs a new plan.
  Names can only be compared for ids that both rows show and name.
  A store here that can't be read stands there as `{"what": "unreadable"}`, under its own module, and the yes counts for that module only.
- `left_out[].code`: `not_installed`, `nothing_in_backup`, `update_required`, `other_maker`, `key_needed`, `this_computer_only`; unknown ones are
  shown as they are. `settings.left_out[].why`: `path`, `program`, `this_computer`, `other_system`, `service`, `refused`.
- At most 256 KiB.
