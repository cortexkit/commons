# `doctor/v1` — module diagnostics contract

A module diagnoses its own on-disk state. `ck doctor` finds the module program
in the daemon configuration and runs it directly, without a daemon connection.
The module can apply an approved fix, and `ck` can build a sanitized report
for public review. Module callbacks own any store access; the doctor library
does not read stores or vaults, or use the network. It can tell a callback
whether somebody has a store in use (see §1).

Rules marked **[pinned]** are binding requirements of `doctor/v1`. The module
helper, runner helper, and conformance kit run on Windows, Linux, and macOS.
The wire types, digests, sanitizer, report builder, and separate
`cortexkit-log-manifest` generator are platform-independent. `cortexkit-log`
is unchanged and does not emit template ids.

## 1. Commands and documents

- [pinned] `<program> doctor check --json` emits one `CheckOutput` document:
  `{"schema":"ck.doctor-check/v1","findings":[Finding]}`. A check changes
  nothing, even when the module is running. It opens stores read-only, never
  takes a lease or lock the running module could need, never migrates a store,
  and never creates or writes a file, including SQLite `-wal` and `-shm`
  files. A check reports on-disk state, not live process state, and must
  finish within 10 seconds.
  The runner clears the environment and sets only `XDG_DATA_HOME`,
  `XDG_CONFIG_HOME`, `XDG_STATE_HOME`, and `CORTEXKIT_DOCTOR_READS` (see
  below), leaving `HOME` unset. On Windows it also passes `SystemRoot` and
  `USERPROFILE` on, because places in the registry are written with them. A
  runner before 0.7.5 doesn't. Checks must
  not look for stores outside those roots, including a module's old storage
  location.
- [pinned] A check reads a SQLite store only if nobody has it in use.
  `-wal` and `-shm` files beside a store don't show that somebody has: a module
  that ended leaves them behind on many systems. The check asks the operating
  system who holds the store and never takes a lock to find out, not even for a
  moment, because a module that starts in that moment would refuse to start. If
  the store is or may be in use, the check returns the `info` finding
  `store.in_use` instead of waiting. That is the case when:
  - somebody holds a `cortexkit-lease` lease exclusively, in the database's
    folder or in the other folder where the module takes it;
  - another process has the database open in SQLite without the lease, such as
    a backup or a person with `sqlite3`;
  - the store is on a network file system, where a module on another computer
    could have it open;
  - the `-wal` file has content but there is no lease file, or a `-wal` or
    `-journal` file with content lies beside a link to the database.
- [pinned] After reading, the check asks again and compares the length and
  times of the database, its `-wal`, `-shm` and `-journal` files, and the lease
  files with those before. If somebody holds the store or a file has changed,
  the check drops everything it learned from the store, errors included, and
  returns `store.in_use`.
- [pinned] A store nobody has in use is opened as follows, by a `file:` URI:

  | Files beside the database | Opened with |
  | --- | --- |
  | `-wal` absent, or 32 bytes or shorter: at most its header, so it holds no change | `mode=ro&immutable=1`, which takes no lock |
  | longer `-wal`, `-shm` present | `mode=ro&readonly_shm=1`; SQLite reads both files and writes neither |
  | longer `-wal`, no `-shm` | Not opened: SQLite would create the `-shm` |
  | longer `-wal`, database under 512 bytes | Not opened: SQLite could delete the `-wal` |
  | longer `-wal` with a damaged header | Not opened: SQLite would look for a good one for about ten seconds and then fail |
  | `-journal` whose first byte isn't zero | Not opened: SQLite would have to undo the interrupted write |

  `immutable=1` is never used with a longer `-wal`, because it shows
  the store without its newest changes. For a store that isn't opened, for a
  link to a database outside the link's folder, and when the operating system
  can't say who holds the store, the check returns the `info` finding
  `store.not_checked` with the reason as its summary. Stopping the module
  doesn't help there. If the `-wal` is absent or not longer than 32 bytes, a check that needs only
  `user_version` may read header bytes 60–63 (zero-based) of the database
  instead of opening SQLite, under the same rules.
- [pinned] The connection is opened read-only, sets
  `SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE`, `busy_timeout=0`, `temp_store=MEMORY` and
  `trusted_schema=OFF`, and is closed before the check asks again. With
  `readonly_shm=1` SQLite holds shared locks on the store meanwhile. A module
  that starts then can still take its lease and open, read and write its
  store; only an operation that needs the whole store to itself, such as
  changing the journal mode, has to wait for the check to end.
- Asking can't show everything. A program that has a rollback-journal store
  open without the lease and isn't reading or writing at that moment isn't seen
  on Unix; if it writes during the check, the comparison shows that. On Linux a
  holder outside the check's PID namespace isn't seen, for example a module on
  the host when the check runs in a container. Holders of a shared lease aren't
  reported. On Windows, where SQLite's shared locks can't be asked about, any
  other process that keeps the database file open for longer than a fifth of a
  second counts as using it.
- `cortexkit_doctor::store::Store::read` implements these rules on Windows,
  Linux, and macOS. The module opens the URI it is given with its own SQLite,
  and reports `NotRead::finding()` when the store wasn't read. Reading a store
  other than through this function is allowed if the rules are kept.
- [pinned] `<program> doctor check --full --json` emits the same `CheckOutput`
  document and includes the quick findings. A full check may take up to 30
  minutes and changes nothing; the same read-only and `store.in_use` rules
  apply even if a deep check needs the module stopped. On `store.in_use`,
  the caller may get the person's consent to stop the module, rerun the full
  check, and restart it; the helper does not stop the module. The limit is
  fixed by this contract; modules do not declare it. An older helper treats
  `--full` as an unknown argument (exit 2 with empty stdout). The runner returns
  `no_doctor`; the caller can then fall back to the quick check.
- [pinned] A `Finding` has `id`, `severity`, `summary`, `evidence`, and `fix`.
  `FindingId` accepts `[a-z0-9_.-]{1,96}` subject to the secret check. An id is
  stable within the module across versions and unique in a `CheckOutput`.
  `Severity` is `error`, `warning`, or `info`. A summary contains 1 to 200
  Unicode scalar values and no characters in U+0000–U+001F or U+007F–U+009F.
  One plain sentence is guidance, not an additional validation rule.
- [pinned] A `Finding` may also have `detail`, `commands`, and `setup_step`,
  each absent when not given:
  - `detail` is a longer explanation: a string of 1 to 1,000 Unicode scalar
    values, where U+000A separates lines.
  - `commands` is an array of 1 to 4 strings, each one line of 1 to 500 Unicode
    scalar values. **They are for a person to read and type. No program runs
    them**: not the module helper, not the runner, and not a program that shows
    them. They are text a module sent, bound to no digest and approved by
    nobody. What a program should do belongs in `fix`.
  - `setup_step` is an object with exactly one member, `id`, in the grammar of
    `FindingId` (the type is `SetupStepId`). It names a step that the reading
    program may know. That program keeps each step's title, packages, and
    commands itself, and offers the step only for an id that it knows. For any
    other id it can only tell the person about it. Any other member is refused,
    so that a module's answer can never bring in a command that somebody later
    runs as administrator. A module names a step only when it can solve the
    finding on this computer.
- [pinned] Apart from U+000A in `detail`, both texts refuse every character
  that ends a line or can't be seen: general categories Cc, Cf (including
  direction marks), Zl, and Zp, and characters with the Unicode property
  Default_Ignorable_Code_Point. Both, and the setup step's id, also refuse text
  that matches a [secret pattern](#7-redaction-and-value-projection). That
  includes a run of 32 or more hex digits, so a command can't contain a
  checksum, and text that looks like an email address.
- [pinned] A program that shows `detail` in a terminal indents every line of
  it, including the pieces of a line that it wraps or that is wider than the
  terminal. Otherwise a line of a module's text could look like a line of the
  program itself. `Finding::indented_detail` indents the lines but doesn't know
  the terminal's width. The program sets `commands` apart from its own text too,
  and doesn't present them as something that ran or will run.
- [pinned] Readers built before these three members refuse a document that has
  one, and lose all of the module's findings with it. So the caller says what it
  reads: the environment variable `CORTEXKIT_DOCTOR_READS` holds a
  comma-separated list without spaces, and the entry `finding-extras/v1` stands
  for the three members. A module writes them only when that exact entry is in
  the list. Without it, the module's output is byte for byte what it would be if
  the finding never had them. The module helper does this where it writes the
  document, so a module sets the members without checking anything. A module
  that writes its own documents has to look at the variable. Modules built
  before the variable ignore it, and readers accept their findings as before.
- [pinned] (added in 0.7.6) A `Finding` may also have `causes`, the list of the
  `cortexkit-causes` contract: what the finding says as facts, so that an app can
  say it in the person's language. `summary`, `detail` and the steps of a plan
  stay English; `ck doctor` and a report show those. An app shows the causes'
  words and falls back to `summary`. A finding's `id` is no key for words: it says
  which finding to repair, has no values, and one id may stand for several causes.
  - The caller asks with the entry `causes/v1` in `CORTEXKIT_DOCTOR_READS`, as
    for the members above but apart from them. The module helper leaves the member
    out for any other caller, so a module sets it without checking anything.
  - A decoder never loses a finding because of its causes. It skips an entry that
    the causes contract skips, and also an entry with a string that matches a
    [secret pattern](#7-redaction-and-value-projection). If none is left, the
    finding has no causes.
  - A report for others names the `module` and `code` of each cause and never
    their values. `causes` don't change a plan's digest.
- [pinned] The evidence member of `Finding` is required. It contains 0 to 16 `Evidence`
  entries, each an object with `name`, `kind`, and `value`. Names are unique
  within the list and match `[a-z0-9_]{1,64}` subject to the secret check.
- [pinned] A `Fix` has `class`, a boolean `needs_stop`, and an optional `plan`.
  `FixClass` is `none`, `safe`, or `risky`. A plan is absent for `none` and
  required for `safe` or `risky`. A `safe` fix deletes or rewrites none of the
  person's data (messages, memories, settings they wrote, sign-ins, files) and
  never widens access or trust. It may restart the module, rebuild what the
  module can recreate from what it keeps, or tighten permissions, and running
  it twice does no harm. A `risky` fix may lose something or widen access or
  trust, and its steps say which, in sentences an app can show as written. A
  module that cannot tell classes the fix `risky`. A `Plan` carries `steps`, `digest`, and
  `timeout_ms`. There are 1 to 16 steps, each subject to the summary rules.
  The timeout is an integer from 1,000 to 600,000 milliseconds.
- [pinned] `plan_digest` hashes the RFC 8785 canonical JSON
  of `{id, steps, needs_stop, class, timeout_ms}` with
  SHA-256. `detail`, `commands`, and `setup_step` don't change it.
  `is_digest` accepts only `sha256:` followed by 64 lowercase hex
  digits. `CheckOutput::decode` recomputes the digest, so even a timeout-only
  change invalidates it. The digest binds the described operation, not its
  evidence. The fix flow binds the confirmed finding.
- [pinned] `<program> doctor fix <id> --digest <digest> [--full]` emits one `FixOutput`
  document: `{"schema":"ck.doctor-fix/v1","result", "code"?, "evidence"?, "sentence"?}`.
  `FixResult` is `fixed`, `refused`, or `failed`. A code matches
  `[a-z0-9_.-]{1,64}` subject to the secret check. It is absent for `fixed`
  and required for `refused` and `failed`. Evidence follows the finding rules;
  the module helper omits the member when the list is empty.
- [pinned] A `FixOutput` for any result may carry a `sentence`: 1 to 600
  Unicode scalar values of plain text for the person, explaining what the fix
  did or didn't do. One or more sentences are guidance, not a punctuation rule.
  Like a finding's extra text, it refuses Cc, Cf, Zl, Zp, default ignorable
  characters and [secret patterns](#7-redaction-and-value-projection). Unlike
  `detail`, it allows no LF. `FixOutput::decode` refuses an invalid sentence
  with `shape`, like any other invalid member.
- [pinned] One email address is allowed in a fix's `sentence` and in a progress
  sentence (added in 0.7.11): `help@cortexkit.io`, in exactly this spelling and
  not as part of a longer address. CortexKit 0.25.80, the first release that
  reads these sentences, allows it. A finding's `detail` still refuses it,
  because earlier releases refuse the whole document over it; name it in `summary`.
- [pinned] Older readers reject the whole fix document if it has a `sentence`.
  A module writes it only if the caller's `CORTEXKIT_DOCTOR_READS` includes the
  exact entry `fix-sentence/v1`. The helper leaves it out otherwise, and also
  leaves it out if it cannot write it within the text or document bounds.
  Refusals made by the helper itself have no sentence. Older modules ignore the
  entry and answer as before.
- [pinned] The module helper writes `check` and `fix` documents with one final
  LF, and writes the embedded `Manifest` bytes unchanged for
  `<program> doctor manifest`. It exits 0 for a document, including `refused`
  or `failed`. If `--help` or `-h` appears anywhere in the arguments, even
  where a value is expected, the helper writes usage to stdout and exits 0
  without validating the manifest or running any callbacks. It prints usage
  for `manifest`, `check`, or `fix` if that subcommand is the first argument,
  and for `doctor` otherwise. For usage errors such as a missing `--json`,
  a malformed `--digest`, an invalid `FindingId` (including one that matches
  a [secret pattern](#7-redaction-and-value-projection)), or an unknown or
  extra argument, the helper exits 2 with empty stdout and one line on stderr.
  The line ends with
  `run "<program> doctor <subcommand> --help" for usage` for a known subcommand
  and `run "<program> doctor --help" for usage` otherwise. The `ck doctor`
  runner never passes a help flag and ignores stderr except for fix progress.
- [pinned] For a document request the module helper decodes the embedded
  `Manifest`, takes its `ModuleId`, and checks that its bytes equal
  `Manifest::to_canonical_bytes`.
  A bad or noncanonical embedded manifest exits 1 with empty stdout. The
  adopter embeds the generator's file with `include_str!`. `manifest` opens no
  store, daemon connection, or network.
- [pinned] Dispatch `doctor` before any normal module initialization,
  including setting up logging or opening stores. At entry the module helper
  saves a non-inheritable copy of stdout and redirects stdout to the null
  device without restoring it. Unix redirects fd 1; Windows redirects both
  the standard output handle and the C runtime's stdout descriptor. The helper
  writes the document or help on the saved descriptor or handle. Callback output,
  even if buffered until exit, does not enter the document.

## 2. Validation order and evidence kinds

- [pinned] `CheckOutput::decode`, `FixOutput::decode`, and `Manifest::decode`
  return only the first applicable `DecodeError` stage code, never input text.
  The order is:
  1. `too_large`: input exceeds `MAX_OUTPUT_BYTES` (1,048,576 bytes), counting
     any trailing whitespace. The runner enforces this limit while reading.
  2. `not_json`: input does not begin with one JSON value.
  3. `extra_output`: bytes other than RFC 8259 JSON whitespace (space, tab, CR,
     LF) follow that value.
  4. `shape`: the wire shape, member names, grammars, ranges, uniqueness, order,
     kinds, or structural-string secret checks fail. An unknown or repeated
     member at any depth is invalid. JSON `null` is never valid, including
     in place of an optional member. Integer kinds and members require an
     integer token; `10.0`, `1e3`, and `-0` are invalid. Malformed digests and
     template ids outside `[0-9a-f]{12}` fail here, not at a digest stage.
     A finding's `causes` value is read leniently as described in §1.
  5. `repository` (`DecodeError::Repository`): a manifest repository string
     is not an accepted GitHub repository URL (see §5). Missing or non-string
     repository members still fail at `shape`.
  6. `plan_digest`: a well-formed plan digest does not match `plan_digest`.
  7. `template_id`: a well-formed id does not match `template_id`.
  8. `templates_digest`: a well-formed digest does not match `templates_digest`.
- [pinned] A `FindingId`, evidence or manifest field name, fix-result code,
  or `ModuleId` that matches `redact_secrets` is invalid (`shape`). In a
  decoded manifest, a matching repository owner or repo segment is invalid
  (`repository`). The `sk-` credential pattern starts at a word boundary
  (see §7). `task-queue_backlog` is a valid finding id; `sk-example` and an id
  containing a 32-hex run are not. `FindingId` and `ModuleId` enforce these
  checks wherever those types are constructed.
- [pinned] A wrong-kind `EvidenceValue` invalidates a whole document, not just
  that entry. `Evidence`, `EvidenceKind`, `EvidenceValue`, and `PathCategory`
  implement the evidence shapes below. The report builder uses the same kinds
  for admitted log fields, but drops an invalid field value and counts it in
  `dropped_values` instead of rejecting the report. Numeric and boolean log
  values parse the decoded field text as JSON, including the integer-token rule.

| Kind | Accepted value | Report value |
| --- | --- | --- |
| `count`, `bytes` | Integer from 0 to 2^53 − 1 | Value as given |
| `duration_ms` | Finite non-negative number | Value as given |
| `ratio` | Finite number | Value as given |
| `bool` | Boolean | Value as given |
| `code` | `[a-z0-9_.-]{1,64}` | String after `redact_secrets` |
| `version` | `[0-9A-Za-z.+-]{1,64}` | String after `redact_secrets` |
| `timestamp_ms` | Integer from 0 to 2^53 − 1 | Relative age |
| `path` | `{category, path}` with a path of 1 to 4096 UTF-8 bytes and category `data`, `config`, `project`, `temp`, or `other` | `<category>/#<alias>` |
| `ref` | Opaque string of 1 to 256 UTF-8 bytes | `<prefix>#<alias>` |

## 3. Applying a fix

Use `cortexkit_doctor::module::run` in the module's CLI and return its
`ExitCode` from `main`. The argument slice excludes `doctor` itself:

```rust,ignore
fn run(
    args: &[impl AsRef<OsStr>],
    check: impl FnMut(Mode) -> Result<Vec<Finding>, CheckError>,
    preflight: impl FnMut(&Finding) -> Result<(), PreflightError>,
    fix: impl FnOnce(Finding) -> FixOutcome,
    manifest: &str,
) -> ExitCode
```

`PreflightError` is `ModuleRunning`, `FilesInUse`, or `Failed`. Construct
the callback result with `FixOutcome::fixed(Vec<Evidence>)` or
`FixOutcome::failed(code: impl Into<String>, Vec<Evidence>)`, which return
`Result<FixOutcome, DecodeError>`, or with
`FixOutcome::refused(FixRefusal) -> FixOutcome`. `FixRefusal` is
`ModuleRunning`, `FilesInUse`, or `PlanChanged`.
Use `FixOutcome::with_sentence` to add text to any callback outcome. It returns
`DecodeError::Shape` for invalid text; keep the outcome without a sentence if a
sentence cannot be constructed. Read the text with `FixOutput::sentence()`.

- [pinned] The check callback receives `Mode::Quick` by default or `Mode::Full`
  with `--full`, for both `check` and each recheck in `fix`. Use `--full` to
  fix a finding selected from a full check. The check callback returns
  findings or an error. Preflight gets a `&Finding` and returns success,
  `module_running`, `files_in_use`, or an error. The fix callback gets the
  confirmed `Finding`. It returns `fixed`
  with evidence, `refused` with one of `module_running`, `files_in_use`, or
  `plan_changed`, or `failed` with a code and evidence. The callback result
  type admits no other refusal. A callback's own failure code is the module's.
- [pinned] On `check`, a callback error, invalid output (including duplicate
  finding ids), or panic exits 1 with empty stdout. The runner reports
  `crashed` with `exit_code: 1`. On `fix`, a check error or invalid result
  gives `failed`/`check_failed`. A preflight error other than a refusal gives
  `failed`/`preflight_failed`. A panic in any callback gives
  `failed`/`callback_panicked`; the helper catches unwinding panics with
  `catch_unwind`. No refusal or failure calls a later callback.
- [pinned] The module helper measures time from its own entry and follows
  these steps in order:
  1. Run the check callback. Refuse `unknown_finding` if the id is absent.
     Refuse `plan_changed` if the plan has no digest matching `--digest`,
     including a class-`none` finding.
  2. Run preflight with the verified `Finding`. Refuse `module_running` when
     `needs_stop` is true and the module is alive; refuse `files_in_use`
     when another process holds a file the fix changes. Preflight always runs
     before asking the person to verify it's them.
  3. If more than 10 seconds (quick) or 30 minutes (full) have elapsed since
     entry, refuse `out_of_time` without asking the person to verify it's
     them. Otherwise ask as below.
  4. Run the check callback again. Refuse `unknown_finding` if the finding
     disappeared, or `plan_changed` if its digest or summary changed. Run
     preflight again with the original, confirmed `Finding`.
  5. If more than 140 seconds (quick) or 62 minutes (full) have elapsed since
     entry, refuse `out_of_time`.
  6. Call the fix callback with the original confirmed `Finding` and its plan.
     Changes to evidence alone on the second check do not replace it. The
     callback applies that plan and does not resolve the id again.
- [pinned] Confirmation is the OS's Verify it's you prompt, so a person can
  approve the fix even when the daemon is down. The helper never connects to
  the daemon, and launching the program from a shell is not approval. The helper calls
  `subc_presence::prompt(text, publish)` from `subc-presence` 0.2.x
  on a separate thread off any async executor. The prompt is exactly
  `CortexKit <name>: <summary> Fix: <steps joined with "; ">`, where `<name>`
  is the part's plain name (`src/module/names.rs`), or the module id of a module
  that isn't CortexKit's own, using the
  embedded manifest's module id and the verified finding's fixed summary and
  steps. Only the first 400 Unicode scalar values are sent to the OS, without
  a truncation marker. The helper keeps the withdrawal handle published by the
  prompt. After 120 seconds it withdraws the handle if published, refuses
  `not_confirmed` without joining the thread, and ignores a late result.
- The Verify it's you prompt is the crate's default `presence` feature. A
  module built without it links no `subc-presence` code, and its helper refuses every fix
  request `not_confirmed` after the first check, without asking. Only a
  module whose findings all have fix `none` turns it off.
- [pinned] Only `Outcome::Approved` confirms. `Declined`,
  `LocalAuthenticationError` with failure `Declined`, and
  `AuthorizedWithoutPrompt` refuse `not_confirmed`; a policy grant is not a
  person's approval. `NoPresence`, `UnsupportedPlatform`, `SetupRequired`,
  `ProviderError`, `ProviderErrorWithReason`, any other
  `LocalAuthenticationError`, and unknown outcomes refuse
  `no_presence_prompt`: the computer can't show the Verify it's you prompt.
  The caller can tell the person "Not fixed. Verifying it's you didn't
  complete." and suggest carrying out the fix's steps themselves. Nothing else
  confirms a fix. The helper never opens the controlling terminal or console
  to ask instead, because a typed line proves only that some program controls
  the terminal, and a program can type the public module id.
- [pinned] `Timing` defaults to the 120-second prompt limit and the
  10-second and 140-second quick gates. It also provides the full gates
  of 30 minutes and 62 minutes. The helper takes an injected monotonic
  clock, presence function, and `Timing` for tests. Gates read the injected
  clock. The prompt limit is a real wait of the configured length; tests
  shorten it. Module helper tests use the injected presence rather than
  showing real Verify it's you prompts. None of the seams is a runtime flag
  or environment setting in production. `run_with` takes the same arguments and final
  `hooks: Hooks<'_>`, returning `ExitCode`. `Hooks` contains `now: &dyn Fn() ->
  Instant`, `presence: Arc<Presence>`, and `timing: Timing`. `Presence` is
  `dyn Fn(&str, PublishWithdraw) -> Outcome + Send + Sync`; `PublishWithdraw`
  is `Box<dyn FnOnce(Arc<dyn Withdraw>) + Send>`.
  Production code calls `run`. Wire the conformance kit's test-only presence
  switch to `run_with` only in the module's test binary (see §9). Compile the
  switch out of release builds; a runtime marker check alone is not enough.
- [pinned] Preflight is advisory. The fix callback must hold the same lock
  or lease the running module takes for the entire apply. If it cannot
  obtain that exclusion, it refuses `module_running` or `files_in_use`
  without writing. If the target depends on evidence, it revalidates that
  target under exclusion and refuses `plan_changed` without writing if the
  target no longer holds. Keep writes crash-consistent: a fix can be killed
  at any point, so use transactions, temporary-file replacement by rename,
  or another method that leaves stores consistent. The report records
  `timed_out` when the runner kills a fix at its deadline; it cannot tell
  whether the fix took effect.
- [pinned] While the fix callback runs, the module may send progress only if
  the caller announced the exact entry `fix-progress/v1` in
  `CORTEXKIT_DOCTOR_READS`. Each update is one LF-terminated JSON object on
  stderr, never stdout, with `schema: "ck.doctor-fix-progress/v1"`, `sentence`,
  and optionally both `done` and `of`. No other members are allowed. The
  sentence follows the fix-result text rules with a limit of 200 scalar
  values. Counts are unsigned 64-bit JSON integer tokens with `0 <= done <= of`
  and `of >= 1`. Older modules send no updates; older runners don't ask for them.
- [pinned] Call `module::progress(sentence, Option<(u64, u64)>)` from the fix
  callback or a thread it uses. It ignores invalid updates and does nothing
  without the announcement. Updates are best effort: a full or closed pipe
  does not delay a repair beyond a short, bounded handoff or fail it. A new
  sentence does not wait for the count interval; for the same sentence,
  updates to the counts are at least 200 ms apart and the newest counts win.
- [pinned] During a long repair, report a step at least every few minutes,
  and only when work moves forward. With `fix_with_progress` in 0.7.12 and
  later, those steps renew the process limit as described below. A caller
  before 0.7.12 still ends the repair at the plan's limit (plus the usual
  runner allowance), regardless of progress.

## 4. Running a doctor program

The `cortexkit_doctor::runner` takes the same `cortexkit_doctor::Mode`
as the module helper:

```rust,ignore
fn check(program: impl AsRef<Path>, mode: Mode, options: &Options) -> Result<CheckOutput, RunError>;
fn check_cancellable(
    program: impl AsRef<Path>,
    mode: Mode,
    options: &Options,
    cancel: &Cancel,
) -> Result<CheckOutput, RunError>;
fn manifest(program: impl AsRef<Path>, options: &Options) -> Result<Manifest, RunError>;
fn fix(
    program: impl AsRef<Path>,
    id: &FindingId,
    digest: &str,
    timeout_ms: u64,
    mode: Mode,
    options: &Options,
) -> Result<FixOutput, RunError>;
```

Start with `Options::new()`. `with_data_home` and `with_config_home` take an
absolute path (`impl Into<PathBuf>`); `with_force_setsid(bool)` disables the
terminal handoff for fixes when set to `true`. `with_limits(Limits)` overrides
the contract defaults for tests. For `fix`, use the digest and `timeout_ms`
from the selected plan, and the mode from the check that reported it. The
runner must own waiting for its child; on Unix don't have a separate SIGCHLD
handler reap it or enable automatic reaping. Serialize fixes that share a
terminal or console.

Create a `Cancel` with `Cancel::new()` and pass a shared reference to
`check_cancellable`. Clones share the same cancellation state and can be
sent to another thread or task. Calling `cancel()` sets the state permanently;
use a new handle for an independent check. `check`, `manifest`, and `fix` do
not take a cancel handle. `check_cancellable` otherwise uses the same
arguments, limits, and output interpretation as `check`.

`fix_with_progress` takes the same arguments as `fix`, followed by an
`impl FnMut(FixProgress) + Send + 'static`. Read `FixProgress::sentence()` and
`counts()`. The callback runs on its own thread. A bounded queue drops older
steps when full, even if the sentence changed; progress is the newest state,
not a record of everything the module did. Once `fix_with_progress` returns,
no new callback starts, but one in progress may still finish. A panicking
callback ends delivery, not the fix.

- [pinned] The runner clears the environment and sets absolute
  `XDG_DATA_HOME`, `XDG_CONFIG_HOME`, and `XDG_STATE_HOME`. Supplied homes take
  precedence. The defaults for data and config are
  `cortexkit_store_types::resolve_data_home` and
  `cortexkit_store_types::resolve_config_home`. The state home uses the first
  applicable nonempty value: `XDG_STATE_HOME`; on Windows, `LOCALAPPDATA` or
  `USERPROFILE` with `AppData/Local` appended; then `HOME` with `.local/state`
  appended. An unresolved or relative home refuses to run with `home_relative`.
  For `check` in either mode the runner also sets
  `CORTEXKIT_DOCTOR_READS=finding-extras/v1,causes/v1` (see §1), and on Windows it passes
  `SystemRoot` and `USERPROFILE` on when they are set. It passes no other
  variables to `check` or `manifest`. For `fix` in either mode, even with no
  progress listener, it sets `CORTEXKIT_DOCTOR_READS=fix-sentence/v1,fix-progress/v1`
  instead. For `fix` the runner also preserves these prompt
  variables when set: on Linux `DBUS_SESSION_BUS_ADDRESS`, `XDG_RUNTIME_DIR`,
  `DISPLAY`, and `WAYLAND_DISPLAY`; on macOS none. macOS itself can add
  `__CF_USER_TEXT_ENCODING` at process startup; the runner does not pass it.
  On Windows the prompt allowlist is `SystemRoot`, `windir`, `USERPROFILE`,
  `LOCALAPPDATA`, and `TEMP`. A missing variable can stop the Verify it's you
  prompt from showing, which refuses the fix `no_presence_prompt`; it cannot
  confirm a fix.
- [pinned] The runner connects stdin to the null device, and stderr too for
  `check` and `manifest`. For `fix` it drains stderr throughout the run even
  without a listener. It ignores non-progress lines, malformed progress and
  lines over 2 KiB excluding LF, skipping the rest of a long line without
  retaining it. It does not wait for stderr EOF after stdout and the direct
  child have finished. Neither stderr nor the callback changes how the
  result is decoded or the process tree is cleaned up. Only advancing
  progress can renew the deadline, and only with `fix_with_progress`.
  `check` and `manifest` have no controlling terminal or console. On Unix
  they start with `setsid`.
  For a Unix `fix`, the child gets its own process group and becomes foreground
  on the terminal before exec only if the runner has a controlling terminal, is
  foreground on it, and `force_setsid` was not set. It blocks `SIGTTOU` for
  `tcsetpgrp` and restores the inherited signal mask before exec. The runner
  restores its own foreground group with `SIGTTOU` blocked on every return
  path, including timeout and kill. Otherwise the child uses `setsid` and has
  no controlling terminal. Either way the child pid equals
  the managed group id. On Windows there is no foreground process group: a fix
  shares the runner's attached console unless `force_setsid` was set, and all
  other launches start detached. The Windows runner creates the child suspended
  in a new process group, assigns it to a new kill-on-close Job Object with no
  breakaway, then resumes the child.
- [pinned] `Limits` defaults to 10 seconds for `check`, 30 minutes for
  `full_check`, and two seconds for `manifest`. The quick fix limit is
  `Plan::timeout_ms` plus 150 seconds. That allowance covers five seconds
  before helper entry, ten seconds to start Verify it's you, one full
  120-second Verify it's you step, ten seconds for rechecking, and five
  seconds to write the result and exit. The full fix limit is `Plan::timeout_ms`
  plus 62 minutes and 10 seconds: five seconds before helper entry, 30 minutes
  to start Verify it's you, one full 120-second Verify it's you step, 30 minutes
  for rechecking, and five seconds to write the result and exit. The module
  must dispatch `doctor` immediately. The helper does not know the launch time;
  the entire callback budget is guaranteed only if helper entry is within five
  seconds of launch. A slower start can end in `timed_out`.
- [pinned] On Unix and Windows, `fix_with_progress` starts with the same
  process limit as `fix`. The first valid step, and then each valid step with
  a different sentence or a higher `done` than the previous valid step,
  renews that limit from receipt. Repeating a step or changing only `of`
  does not renew it. The runner counts progress before queuing it for the
  callback, so dropping updates or blocking the callback does not change the
  limit. The deadline is never later than two hours from launch by default
  (`Limits::fix_progress_total`). The ordinary `fix` deadline does not change,
  even if the helper writes progress to stderr.
- [pinned] `Limits` also defaults to a two-second post-exit read grace and a
  two-second interval between `SIGTERM` and `SIGKILL`. On Unix, the runner
  observes the direct child with `waitid(WEXITED | WNOWAIT)` and reaps it only after its last
  signal to the group, so its group id cannot be reused while signalling.
  If the direct child has not exited by the deadline, the runner stops
  reading, sends `SIGTERM` to the group, waits the interval, sends `SIGKILL`
  even if the child died in between, and reaps the child. Otherwise it reads
  to stdout EOF or the end of the read grace after exit, whichever is earlier,
  even if the grace crosses the deadline. It then sends `SIGKILL` and reaps.
  With the defaults, the call returns by the deadline plus two seconds and
  reaping time. The runner sends `SIGKILL` to the managed group before it
  returns; the system reaps orphaned descendants. A descendant that escapes
  the group with its own `setsid` is outside the teardown guarantee. On Windows,
  the runner observes the direct child through its process handle and terminates
  its own job instead of signaling a Unix group. On timeout, it first sends
  `CTRL_BREAK_EVENT` to a child group sharing its console and waits the same
  grace interval before terminating the job; a detached child job is terminated
  immediately. The Windows helper uses the default control-break termination,
  so fixes must be crash-consistent, just as for Unix signals.
- [pinned] If cancellation is requested before launch, `check_cancellable`
  returns `cancelled` without starting the helper. If the runner observes
  cancellation while the direct child is still running, it stops reading. On
  Unix it sends `SIGTERM` to the group it created, waits `term_to_kill`, sends
  `SIGKILL` to that group while the direct child is still unreaped, then
  reaps the child. On Windows it terminates the detached job immediately and
  waits for the child to exit. Both return `cancelled`. Cancellation after
  the direct child exits does not interrupt the read grace or change the result.
- [pinned] For runs not cancelled, the runner decides the result after
  reading, not at the provisional exit notification. Bytes received during
  the grace count. Cleanup after the decision does not change it. The first
  applicable result wins:
  1. Spawn failed: `launch_failed`, with the I/O error kind available to the
     caller.
  2. Stdout exceeded 1 MiB before reading ended: `invalid_output` with reason
     `too_large`. Reading stops and teardown starts immediately; no decoding
     is attempted.
  3. The direct child had not exited by the deadline: `timed_out`.
  4. On Unix, the child died from a signal: `crashed` with the integer `signal`.
  5. `manifest` exited nonzero with empty stdout: `no_doctor`.
  6. `check` exited 2 with empty stdout: `no_doctor`.
  7. Any other nonzero exit: `crashed` with the integer `exit_code`.
  8. Exit 0 with invalid stdout: `invalid_output` with the first
     `DecodeError` stage as its reason. Otherwise the runner returns the
     parsed document. No failure carries child output text.

Unlike `manifest`, `check` treats only the usage exit (2) as evidence of a
missing subcommand or unsupported `--full`, so a panic or other failed check
with empty stdout still surfaces as `crashed`. The runner doesn't fall back
to a quick check by itself; the caller decides.

`RunError` has variants `LaunchFailed(std::io::ErrorKind)`, `HomeRelative`,
`Crashed(Crash)`, `TimedOut`, `InvalidOutput(DecodeError)`, `NoDoctor`, and
`Cancelled`. `Crash` is either `ExitCode(i32)` or `Signal(i32)`. Windows reports
the native process status as a signed `exit_code` and cannot distinguish a crash
from a deliberate exit with the same code; Unix reports a terminating signal
as `signal` and a normal exit code as `exit_code`.
`RunError::as_str()` returns the failure name without details (`cancelled` for
`Cancelled`), and reports omit the launch error kind.

## 5. Manifest and template generator

- [pinned] `Manifest` has `schema: "ck.doctor-manifest/v1"`, `module_id`,
  `repository`, `logs`, `templates`, and `templates_digest`.
  `Manifest::to_canonical_bytes` writes RFC 8785 canonical JSON and exactly
  one final LF, all within `MAX_OUTPUT_BYTES`.
- [pinned] `ModuleId` accepts `[a-z][a-z0-9-]{0,63}`. The repository is
  `https://github.com/<owner>/<repo>` with owner `[A-Za-z0-9-]{1,39}` and repo
  `[A-Za-z0-9._-]{1,100}`. The repo is not `.` or `..` and does not end in
  `.git`. No extra path, query, or fragment is allowed. The module id, owner,
  and repo are subject to the structural-string secret check.
- [pinned] `logs` contains 1 to 8 `LogSource` objects. A `dir: "data"` source
  has `format: "cortexkit-log/v1"` and a `glob` of 1 to 256 bytes relative to
  the module's data directory. Every `/`-separated segment is nonempty,
  consists of `[A-Za-z0-9._*-]`, and is not `.` or `..`. Absolute paths and
  `**` are invalid. A `dir: "run"` source has `format: "subc-stderr/v1"` and
  its `glob` must be exactly `<module_id>.stderr.log`, using the manifest's
  `module_id`. It identifies the daemon's capture at
  `<XDG_DATA_HOME>/cortexkit/run/logs/<module_id>.stderr.log`.
- [pinned] The caller (`ck`) resolves the paths, reads the files, and passes
  raw tails to `ReportInput::with_log_tails`; the report builder does no file
  I/O. The caller must confine resolved paths to their declared roots (the
  module's data directory or `<XDG_DATA_HOME>/cortexkit/run/logs`), including
  when resolving symlinks, before reading. For `subc-stderr/v1` the daemon
  prefixes each captured stdout or stderr line with its capture time as
  `YYYY-MM-DDTHH:MM:SS.mmmZ` and one ASCII space, followed by the child's line
  and LF. Older captures can contain unstamped lines.
- [pinned] `templates` is an array sorted by unique id. A `Template` has
  `id`, `target`, `text`, and `fields`. A target takes 1 to 256 UTF-8 bytes;
  text takes 1 to 1024. Neither permits a control character. `TemplateField`
  objects have `name` and `kind`, sorted by unique `[a-z0-9_]{1,64}` names.
  An unkinded name, a different kind from `field_kind`, or a secret match
  is invalid even if the digests agree. Templates carry no log level.
- [pinned] `template_id` is the first 12 lowercase hex digits of SHA-256 over
  the target, one NUL byte, and the string literal's value after resolving
  escapes and collapsing `{{` and `}}`. The id is a key in the manifest and
  report, never a field on a log line. `templates_digest` is `sha256:` plus
  the lowercase hex SHA-256 of the canonical JSON of the template array.
  `Manifest::decode` recomputes the ids and then the digest.
- [pinned] `field_kind` applies the following rules in order. Prefixes win
  over exact names and suffixes. An unlisted or invalid name is never kept.
  1. Prefixes `is_` and `has_` give `bool`; `n_` gives `count`.
  2. Exact names: `ok` gives `bool`; `elapsed_ms`, `duration_ms`, and
     `timeout_ms` give `duration_ms`; `bytes`, `count`, and `ratio` give
     their own kinds; `code`, `reason`, `state`, `cause`, `outcome`, `level`,
     and `kind` give `code`; `version` gives `version`; `path` gives `path`;
     `session`, `agent`, `project`, and `scope_ref` give `ref`.
  3. Suffixes, tried in order: `_at_ms` gives `timestamp_ms`; `_ms` gives
     `duration_ms`; `_bytes` gives `bytes`; `_count` gives `count`; `_ratio`
     gives `ratio`; `_code`, `_reason`, or `_state` give `code`; `_version`
     gives `version`; `_path`, `_dir`, or `_file` give `path`; `_id` or `_ref`
     give `ref`. For example, `has_file` is `bool` and `n_bytes` is `count`
     by the prefix rules.

### Generating the file

- [pinned] Generate the file with `cortexkit-log-manifest` rather than writing
  templates by hand. The generator scans the selected crates' lib and bin
  targets as Cargo resolves them. It uses explicit `[lib]` and `[[bin]]` names and paths
  and auto-discovers `src/lib.rs`, `src/main.rs`, `src/bin/<name>.rs`, and
  `src/bin/<name>/main.rs` as applicable, honoring `autobins = false`.
  It excludes `tests/`, `benches/`, `examples/`, and `#[cfg(test)]` items,
  but includes other cfg-gated modules. Unselected crates, including dependencies,
  contribute no templates.
- [pinned] Recognition is syntactic: the generator looks for `trace!`,
  `debug!`, `info!`, `warn!`, `error!`, and `event!`, bare or
  `tracing::`-qualified. It does not resolve names. It includes a local macro
  of the same name and misses a renamed tracing import. An `event!` level
  must be a path ending in `Level::TRACE`, `Level::DEBUG`, `Level::INFO`,
  `Level::WARN`, or `Level::ERROR`.
- [pinned] The target is an explicit string-literal `target:` or the path
  that `module_path!()` would give. The generator rebuilds it from the lib
  or bin name (hyphens become underscores) and the module tree, including
  file modules, `mod.rs`, `#[path]`, and inline modules. `name:` and `parent:`
  do not affect templates.
- [pinned] The generator records the field name tracing records for `name = v`,
  `name = ?v`, `name = %v`, `?name`, `%name`, `?name = v`, bare `name`, a
  quoted key with or without a value sigil, and dotted keys and shorthand
  such as `%self.session_id`. It keeps only names with a `field_kind`, so a
  dotted name can be recognized without being listed.
- [pinned] In both modes the generator skips an event with format arguments
  (including inline captures), no message, a `message =` field, a nonliteral
  or invalid target, an invalid message literal, a literal starting with `[`,
  or a nonconstant `event!` level. A leading bracket is ambiguous with the
  log format's bound fields. It also skips a call inside `macro_rules!` and
  a supported macro name followed by `!` inside another invocation's tokens.
  Each skip is printed to stderr as `path:line: <reason>` and does not fail
  `--check`. Adopting the contract requires no rewrite of logging calls.
- [pinned] Calls with equal target and text merge, even across levels and crates.
  The merged field list is the intersection of their kinded fields. If two
  unequal target-and-text pairs get the same id, write mode exits 1 and
  names both call sites without touching the file; `--check` also fails.
- [pinned] The command accepts `--check`, repeated `--crate <dir>`, `--out <path>`,
  `--module-id <id>`, `--repository <url>`, and repeated `--log-glob <glob>`.
  The crate defaults to `.`. With one crate, the output defaults to
  `doctor-manifest.json` at the crate root and generation is unchanged. With
  several crates, `--out` is required. The order of `--crate` flags does not
  affect the canonical manifest bytes or the templates digest.
  In write mode, flags replace the corresponding metadata;
  otherwise the file supplies it. Creating a manifest without this metadata
  is a usage error (exit 2). An invalid or oversized result exits 1 without
  touching the file. `--check` validates the checked-in file, then compares
  its exact bytes to the regenerated manifest with the same metadata. In this
  mode, metadata flags assert the stored values rather than replacing them.
  `--check` exits 1 on a difference, including a missing final LF. The generator
  shares `Manifest`, `field_kind`, `redact_secrets`, `template_id`, and
  `templates_digest` from `cortexkit-doctor`.

## 6. Sanitizing log tails

- [pinned] Split each tail at LF. An empty tail and the empty piece after a
  final LF emit nothing and do not count as omissions. Pass every other
  piece, including an interior empty line or a line ending in CR, to
  `cortexkit_log::parse_line`. The parser checks the UTC millisecond timestamp,
  logger, and level, and separates the bound bracket. Admit the module id
  itself, or that id followed by dot-separated `[a-z0-9_-]` segments. A bad line or
  another logger contributes one to `omitted_lines`. The logger itself is
  not reported. Rust-path targets use the bare logger; explicit dotted
  targets use `<module>.<target>`, and dependency events use
  `<module>.dep.<crate>`. All are admitted under that same rule. The input
  has already passed through the built-in `cortexkit-log` redaction (see §7)
  and any module-specific log redactor. If the manifest declares a `run`
  source, the builder also accepts lines with one valid `subc-stderr/v1`
  capture prefix before an otherwise valid `cortexkit-log/v1` line. The
  inner line supplies the time, level, logger, and body. Raw text that does
  not parse as a module log (including capture notices) is omitted, not
  matched against templates.
- [pinned] Match the template text against the start of the line's body,
  with each backslash in the template doubled as the log writer does. The
  match must end at the end of the body or just before the space introducing
  the first field. The remaining text must lex as fields. Prefer the longest
  matching text. If several templates share that text, use the lowest id and
  keep only fields listed with the same kind by every matching template.
- [pinned] Fields lex as a sequence of ` key=value`. The key is a nonempty
  run of characters other than space, `=`, and `"`. An unquoted value is a
  nonempty run of characters other than space and `"`. A quoted value
  supports `\\`, `\"`, `\r`, `\n`, and `\uXXXX` with four lowercase hex
  digits. Its closing quote must be followed by a space or the end of the
  body. A malformed remainder does not match the template.
- [pinned] A matched line emits `{age, level, template, text, fields}`. Use
  the line's lowercase level and the chosen template id and text. `fields`
  is an object, empty if nothing is kept. A repeated field keeps its first
  occurrence, even if that value is invalid. Count a drop only when a value
  admitted by the template match fails validation. Unlisted, non-shared,
  repeated, bound, span, and unmatched-line fields do not count. An admitted
  line with no match emits only `{age, level, text: "text omitted"}`.
- [pinned] Events from the module's other crates supply no templates. Their
  admitted lines normally appear as `text omitted`, as do other messages with
  no matching template. Matching observes rendered bytes, not call sites:
  formatted, dependency, and redaction-altered messages can collide with a
  template and be reported as that template, with only its allowed fields.
  For example, a formatted message rendering `check n_bytes=2` can match the
  literal `check` with a listed `n_bytes`.

## 7. Redaction and value projection

- [pinned] `redact_secrets` copies the built-in patterns from `src/redaction.rs`
  in `cortexkit-log` 0.3.7. It runs them in the same order: Authorization,
  Bearer, JWT, `ckh_`, `sk-`, GitHub tokens, URL userinfo, and credential query
  values. Next it redacts PEM private-key blocks from
  `-----BEGIN [A-Z ]*PRIVATE KEY-----` through the first following
  `-----END [A-Z ]*PRIVATE KEY-----`,
  regardless of label. Without an END line it redacts through the end of the
  string. Text after the END line is preserved.
- [pinned] After PEM blocks, `redact_secrets` matches email addresses with
  `[A-Za-z0-9._%+-]+@[A-Za-z0-9-]+(\.[A-Za-z0-9-]+)+`. Last, it considers
  each maximal run of `[A-Za-z0-9+/_=-]`. It redacts the entire run if it
  has at least 40 characters and contains a digit, uppercase letter, and
  lowercase letter, or if it contains a run of 32 or more hex digits in
  either case. A digest in free text becomes `sha256:[redacted]`.
- [pinned] Each match becomes `[redacted]`. As in `cortexkit-log`, the Bearer,
  URL userinfo, and credential-query rules retain their captured prefixes.
  The report builder runs the pass on the title, description, summary, each
  step, retained template text, and projected `code` and `version` values.
  It does not redact generated aliases, template ids, or numbers. Structural
  strings that match a secret pattern are rejected at decode instead.
- [pinned] `ReportContext` takes a 32-byte `report_key`, `report_time_ms`,
  `data_home`, `config_home`, and `temp_dir`. The caller draws a fresh random
  key for each report. Fixtures
  may supply fixed keys and times. An alias is eight lowercase hex digits
  of HMAC-SHA256 keyed by `report_key` over the ASCII kind (`path` or `ref`),
  one NUL byte, and the value's UTF-8 bytes. The path category is not hashed.
  The same kind and value reuse the same alias within a report. If a
  different pair already holds the first eight-digit window anywhere in the
  report, across both kinds, use the next free consecutive eight-digit window.
- [pinned] Assign aliases in encounter order: findings then fix results
  (each evidence list in order), then log lines in report order before
  eviction, with fields in line order. Eviction does not recompute aliases.
  A ref prefix is its name with a trailing `_id` or `_ref` removed, or `ref`
  if empty. The same ref under two names shares the alias, not the prefix.
- [pinned] Project a log path from the decoded field text. A whole-component
  prefix match (`Path::starts_with`) against `data_home`, `config_home`, or
  `temp_dir`, in that order, gives category `data`, `config`, or `temp`.
  Otherwise use `other`. Only module evidence can supply `project`.
- [pinned] Relative age uses `report_time_ms` minus the timestamp. A
  nonnegative difference gives `before`, and a negative one gives `after`.
  Using the absolute difference, use `s` below 60 seconds, `min` below 60
  minutes, `h` below 48 hours, and `d` otherwise. Round the count down in the
  chosen unit. A zero difference is `0 s before`; −500 ms is `0 s after`.
- [pinned] Strict decoding validates untrusted output's shape, not where
  its text came from. Trust the module publisher to supply fixed source
  text for summaries, steps, and templates, not user or store data. The
  person supplies the title and description. The secret pass cannot remove
  all private text: for example, a lowercase file or host name can pass as
  `code` or `version`, and rendered log text can collide with a template.
  Module-chosen finding ids and fix codes that pass validation are published
  as written. `ck` must show the person the full report before filing.

## 8. Report

- [pinned] `build_report` takes a `ReportContext`, the selected `ModuleId`,
  the manifest, title and description, a `CheckOutput` or runner failure,
  fix results paired with their `FindingId`, log tails, and `max_body_bytes`.
  A manifest with a different module id gives `module_mismatch` without a
  report. On success it returns RFC 8785 canonical JSON with
  `schema: "ck.doctor-report/v1"`, `module_id`, `repository`, `title`,
  `description`, `check`, `findings`, `fix_results`, `logs`, `dropped_values`,
  `omitted_lines`, and `evicted_lines`. The caller renders the report.
- [pinned] `check` contains `outcome`, which is `ok` or the runner failure
  name. For `invalid_output` include the stage code as `code`. Only a crash
  includes an integer `exit_code` or `signal`. `findings` is empty unless
  the check outcome is `ok`. Findings stay in check order and keep `id`,
  `severity`, `summary`, projected `evidence`, and `fix` with `class`,
  `needs_stop`, and `steps`. Class `none` has empty `steps`. The report
  includes neither the plan digest nor timeout. `detail`, `commands`, and
  `setup_step` follow unchanged when the finding has them, and are absent
  otherwise. The caller renders `commands` as what the module suggested to the
  person, never as something that ran or will run.
- [pinned] `fix_results` stay in input order and contain `finding_id`,
  `outcome`, optional `code`, `exit_code` or `signal`, and projected
  `evidence`. The outcome is `fixed`, `refused`, or `failed` from a
  `FixOutput`, or the runner failure name. The code is the fix-result code
  or an `invalid_output` stage. Only a crash includes `exit_code` or
  `signal`; absent evidence is an empty array. Projected evidence stays in
  `{name, kind, value}` entries. The fix sentence and progress are for the
  person running the fix, not part of the report. No runner failure carries
  output text.
- [pinned] `logs` are sorted oldest first by line timestamp, with ties in
  input tail order and then line order. Measure `max_body_bytes` on the
  final redacted encoding. Evict the oldest lines first until the report
  fits, incrementing `evicted_lines`. `dropped_values` includes drops from
  lines that were evicted. If the report is too large with no log lines,
  return `too_large`; do not truncate findings.

The Rust API is `build_report(&ReportContext, &ReportInput)`, with the selected
module, manifest, text, check result and budget supplied to `ReportInput::new`.
Use `with_fix_results` and `with_log_tails` to include those inputs. The returned
bytes have no trailing newline. `RunError` and `Crash` are platform-independent;
the `runner` module also exports the same types.

When no valid manifest is available, `build_local_report(&ReportContext,
&ModuleId, &CheckOutput)` returns a local note in the same canonical JSON form
but omits `repository`. It uses the same finding projection and secret pass.
The title, description, fix results, and logs are empty, and the builder
imposes no separate byte limit. This form is never filed as a GitHub issue.

If all eight HMAC windows for a new path or ref are already in use, the builder
returns `alias_exhausted` without a report. It never reuses another value's alias
or emits the original value to resolve a collision.

## 9. Checking an adopter with the conformance kit

- [pinned] `cortexkit-doctor-conformance` runs a module program through an
  adapter. The adapter seeds scratch data and config homes; the kit creates
  an empty scratch state home. The adapter may name a
  quick fixable finding id, a full-only fixable id (`full_fixable_id()`), and
  a `needs_stop` id. A `needs_stop` id needs a liveness signal: a pid file
  (decimal pid and LF) or a `FlockFile` lock at a path relative to the data
  home with no `..`. `FlockFile` uses `flock(LOCK_EX)` on Unix and an exclusive
  `LockFileEx` lock at offset `0x7fff_ffff_ffff_fffe` for one byte on Windows.
  A Windows byte lock blocks ordinary reads of the locked range, so the reserved
  byte lies past the file contents the kit hashes. A module's whole-file lock
  (offset zero, maximum length) covers the reserved byte too.
- [pinned] The kit never shows a real Verify it's you prompt. It runs no
  `doctor fix` unless the adapter declares that the module test build injects a
  non-prompting presence function. In the module's test build, only when
  `CORTEXKIT_DOCTOR_CONFORMANCE=1` is set, read the test-only switch
  `CORTEXKIT_DOCTOR_TEST_PRESENCE`. Inject a function returning `NoPresence`
  only when its value is `no_presence`. Leave this switch out of release
  builds. The runner's non-default `conformance` feature supplies the two
  values only to kit fixes, in place of the Verify it's you prompt's
  environment variables. All kit
  fixes run without a controlling terminal or console. Do not enable this
  feature in the ordinary doctor caller.
- [pinned] The stand-in opens each liveness path component relative to its
  open parent without following symlinks or reparse points. Unix uses `openat`
  with `O_NOFOLLOW` and `O_NONBLOCK`; Windows opens the reparse point itself
  and refuses to traverse it. Every parent must be a directory; the final
  entry must be absent or a regular file. If not, fail with
  `unsafe_liveness_path` without writing anything.
- [pinned] Each rule gets newly seeded homes. If a fix needs the stand-in,
  start it before the before snapshot and stop it only after the after
  snapshot. Compare all three home trees without following symlinks. The relative
  paths, entry types, symlink and junction target strings, regular-file lengths,
  and regular-file SHA-256 hashes must match. Never open other entry types
  such as FIFOs, sockets, and devices, or read unrecognized Windows reparse
  points; fail with `unsupported_entry`.
- [pinned] `output.valid` checks that the quick check output decodes.
  `check.read_only` checks that the quick check leaves all three homes unchanged.
  `check.full` checks that a full check decodes and leaves all three homes unchanged.
  `check.unasked_members` runs the quick and full checks without
  `CORTEXKIT_DOCTOR_READS` and fails with `unasked_members` if a finding has
  `detail`, `commands`, `setup_step`, or `causes`, even if `causes` would
  decode as absent. It leaves out a mode whose own rule failed, and is
  `skipped` when both did.
  None of these rules uses the stand-in. `fix.stale_digest` and
  `fix.no_presence_prompt` use the quick fixable id; `fix.module_running` uses the
  `needs_stop` id. `fix.full_recheck` uses the full-only fixable id. A named
  id must appear in a check of the newly seeded homes before starting any
  stand-in: a full check for `fix.full_recheck` and a quick check otherwise.
  A missing id or class `none` fails with `bad_adapter_input`, as does a
  `needs_stop` id without `needs_stop: true` or a full-only fixable id also
  reported by a quick check.
- [pinned] `fix.stale_digest` expects exactly `refused`/`plan_changed`.
  `fix.no_presence_prompt` expects exactly `refused`/`no_presence_prompt`.
  `fix.module_running` expects exactly `refused`/`module_running`, which
  distinguishes preflight from asking the person to verify it's them first.
  With the stand-in active, the check must report the `needs_stop` finding
  with the same digest, or the rule is `skipped` as `setup_not_observable`.
  `fix.full_recheck` expects exactly `refused`/`no_presence_prompt` with the full-only
  finding's digest and `--full`. It skips if no full-only id is declared or
  if `check.full` failed.
  `fix.no_change_on_refusal` compares snapshots for every fix run no matter
  its result, and is `skipped` when no fix runs.
- [pinned] Kit refusal runs do not announce `fix-sentence/v1` or
  `fix-progress/v1`. `fix.unasked_sentence` and `fix.unasked_progress` fail
  if they observe an unasked sentence or a progress line on stderr;
  `fix.progress_stderr_only` fails if a progress line reaches stdout. Each
  rule is `skipped` when its feature is not observed. Test sentences and
  updates from real repairs in the module's own tests; the kit never approves
  a repair.
- [pinned] `manifest.valid` fails for any manifest run failure except
  `invalid_output` with reason `templates_digest`. `manifest.digest`
  fails on that reason and is skipped if `manifest.valid` failed. Absent
  inputs or declarations and failed prerequisites yield `skipped`, not
  a pass. Fix rules are skipped after a failed `output.valid`. Report
  each rule by name, never with the child's output text.

Shared fixtures belong under `test-vectors/doctor-v1/` at the repository
root, with a `SHA256SUMS` file. They cover manifests, raw log tails, fixed
report contexts, expected reports, redaction canaries, and one check answer
with and without the optional finding members.
