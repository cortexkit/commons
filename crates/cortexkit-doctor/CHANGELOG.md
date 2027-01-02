# Changelog

## 0.7.13

- The password window of a repair names the part as a person knows it, such as "CortexKit Connected Devices", and no longer by its module id.

## 0.7.12

- Long repairs can stay alive by reporting advancing `module::progress` steps to
  `runner::fix_with_progress`. Each step renews the plan's process timeout, up to
  two hours in total. Plain `runner::fix` and older callers keep a fixed deadline.

## 0.7.11

- A repair's sentence and progress can name help@cortexkit.io, so a part can say where help is when it can't repair something itself. Every other email address is still refused.

## 0.7.10

- Add `FixOutcome::with_sentence` to tell the person what their repair did,
  and call `module::progress` to show work as it happens. Older callers get
  the same answer as before; the helper sends each addition only when asked.
  Callers can read the final sentence with `FixOutput::sentence()` or observe
  updates with `runner::fix_with_progress`. Parts that don't use these additions
  do not need to change.

## 0.7.9

- When a document can't be written, for example to a full disk, the module's doctor says so on stderr. The exit
  code is a failure as before. A reader that stopped early is still met with silence.

## 0.7.8

- `doctor --help` succeeds when its reader stopped early, as in `doctor --help | head -1`.
  Documents still fail then, because a caller waits for them.

## 0.7.7

- Store checks that could not read the database now explain why with structured
  causes, sent to callers that ask with `causes/v1`. The finding IDs and summaries
  are unchanged. The package ships the list as `causes-cortexkit-doctor.json`.

## 0.7.6

- A finding can carry causes so an app can explain it in the person's language.
  The module helper writes them only to callers that ask with `causes/v1`,
  independently of `finding-extras/v1`. The runner asks for both.
- A bad cause does not discard the finding. Reports include only each cause's
  module and code. Plan digests are unchanged.

## 0.7.5

- Windows: a check gets `SystemRoot` and `USERPROFILE`. Without them it looked in a wrong folder for
  programs that the search path in the registry names with `%USERPROFILE%`, such as a PowerShell 7
  from winget, and said that they are missing.

## 0.7.4

- `Store::read` reads a store whose `-wal` file has only its header, which a module leaves behind
  when it ends right after it began a new log. The file holds no change then. Before, SQLite looked
  at the header for about 10 seconds with each read and then reported an error that looks like
  damage to the store.

## 0.7.3

- macOS: running checks from several threads no longer reports now and then that a healthy
  module's check crashed. macOS ended the check's process before it had started, when another
  thread was using the system's notification library for the first time.

## 0.7.2

- `Store::read` answers `LogNeedsWrite` for a `-wal` file whose first bytes are
  damaged. SQLite looked for them for about 10 seconds with each read and then reported
  an error that looks like damage to the store, although the module's next start throws
  such a file away and works.

## 0.7.1

- Check the store of a module that isn't running. The contract said that a
  store with `-wal` or `-shm` files beside it is in use, but a module that ended
  leaves them behind, so most stopped modules' stores were never checked. A
  check now asks the operating system who holds the store, without taking a
  lock, before and after it reads.
- Add `store::Store`, whose `read` does this and gives the module a SQLite URI
  that changes no file, `store::NotRead` with the finding to report when a store
  isn't read, and `store::READ_PRAGMAS`. The crate itself contains no SQLite.
- Add the finding id `store.not_checked` for a store that nobody has in use but
  that can't be read without changing its files. `store.in_use` stays for a
  store that is or may be in use.

## 0.7.0

- A finding can say more than its one-line summary: `with_detail` adds an
  explanation of up to 1,000 characters in paragraphs, and `with_commands` up to
  four commands for a person to read and type. Nothing runs these commands, and
  a program that shows them must not run them either.
- A finding can name a setup step with `with_setup_step(SetupStepId)`. Only the
  id is sent. The reading program offers the step if it knows the id, with its
  own title and commands.
- `Finding::indented_detail` indents every line of the explanation for a
  terminal, so that none can pass for a line of the program that shows it.
- Nothing changes between old and new programs. The runner sets
  `CORTEXKIT_DOCTOR_READS=finding-extras/v1` for `check`, and the module helper
  writes the new members only when it finds that. Modules can always set them.
  A module that writes check documents without the helper must look at the
  variable itself, because `Serialize` writes every member that is set.
- Reports include the three members when a finding has them.
- Existing findings, digests, documents and reports are unchanged.

## 0.6.1

- Name the OS approval step "Verify it's you" in the contract and public
  docs, replacing "OS prompt" and "confirmation". A refusal
  `no_presence_prompt` can be reported as "Not fixed. Verifying it's you
  didn't complete." Codes, the `presence` feature and behaviour are unchanged.

## 0.6.0

- Breaking: a fix now runs only after the OS prompt (Touch ID, Windows Hello,
  polkit) returns `Approved`. The helper no longer falls back to asking the
  person to type the module id on the controlling terminal or console: any
  program that controls the terminal can type the public id, so a typed line
  is not a person's approval.
- When the computer has no usable OS prompt (`NoPresence`,
  `UnsupportedPlatform`, `SetupRequired`, a provider error, or another
  non-declined authentication error), the helper refuses the fix
  `no_presence_prompt` instead of opening the terminal. Callers that showed a
  message for `no_terminal` should show one for `no_presence_prompt`, for
  example telling the person to carry out the fix's steps themselves. Declined
  prompts and policy grants still refuse `not_confirmed`. `no_terminal` is no
  longer produced.
- Removed `module::Terminal`, `module::TerminalRead`, `Hooks::open_terminal`
  and `Timing::terminal_limit`. Adopters that build `Hooks` or `Timing` by
  hand in tests drop those fields; code that uses `run` or
  `..Hooks::default()` needs no change. The `doctor/v1` document formats are
  unchanged.

## 0.5.1

- Declare Rust 1.91 as the minimum supported Rust version.

## 0.5.0

- Accept a `run` log source for the module's daemon capture, sanitizing the
  structured module log within each capture line.
- Pass an absolute `XDG_STATE_HOME` to doctor programs, with a caller override
  or a default resolved from the caller's environment.
- Document generating one canonical manifest from several Cargo packages.
- Put the OS confirmation prompt (`subc-presence`) behind a default `presence`
  feature. Without it the helper refuses every fix request `not_confirmed`, so a
  module with only fix `none` findings can ship without presence code.

## 0.4.2

- Honor help flags regardless of other doctor arguments, point usage errors to
  the relevant command's help, and report options in the fix ID position as
  unknown arguments without exposing secret values.

## 0.4.1

- Print help at every level of the module doctor CLI and explain usage errors
  on stderr. Document output and the runner's usage-error signal are unchanged.

## 0.4.0

- Run module doctor commands and manage their deadlines on Windows, with
  console confirmation and Job Object cleanup. The `doctor/v1` wire format
  and Unix behavior are unchanged.
- Wait for Windows job members to finish exiting before returning a doctor
  result. If cleanup cannot be verified within five seconds, return an error.

## 0.3.1

- Add `runner::check_cancellable` and a shared `runner::Cancel` handle so
  callers can stop a running check and reap its helper before returning.
  Existing runner calls are unchanged.

## 0.3.0

- Add a read-only full check with a 30-minute limit and support full-mode
  rechecks when fixing a finding. The check, fix, and manifest document
  formats are unchanged.
- Pass the check mode to module callbacks and require it when invoking runner
  checks and fixes. The runner reports `no_doctor` for older helpers that
  reject a full check so the caller can fall back to quick.

## 0.2.0

- Report a missing `doctor` subcommand when `check` exits 2 with empty stdout,
  and retain the I/O error kind when a launch fails.
- Distinguish invalid GitHub repository URLs from other manifest shape errors.
- Build local-only reports from validated check output even without a manifest.
- Document how checks inspect SQLite stores without writing and which storage
  roots the runner exposes. Existing `doctor/v1` wire and report bytes are unchanged.

## 0.1.1

- No output change; drop `serde_jcs` as a normal dependency so dependents don't
  get `serde_json`'s `float_roundtrip` feature.

## 0.1.0

- Add strict validation for doctor check, fix and manifest documents, with fixed
  failure-stage codes and canonical SHA-256 digests.
- Share log field-kind rules and secret-pattern redaction across doctor tools.
- Add a Unix module-side command helper that keeps callback output out of the
  JSON document, confirms through the OS with a terminal fallback, and repeats
  the check and preflight before applying a fix.
- Add a Unix runner for check, fix and manifest with a cleared environment,
  bounded stdout and process-group cleanup, and typed failures without output text.
  The non-default `runner-test-fixture` feature builds a fixture executable
  for integration tests; it is not part of the doctor contract.
- Build canonical, size-bounded reports on all platforms, with allow-listed log
  templates, typed evidence projection, per-report aliases, and secret redaction.
- Document the `doctor/v1` contract, including adopter duties for crash-consistent
  fixes, test-only confirmation hooks, log-path confinement, and report review.
- Add an opt-in `conformance` feature for the kit's isolated, non-prompting
  test fix invocations.
