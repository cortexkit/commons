# cortexkit-doctor-conformance

> [!WARNING]
> **Alpha.** cortexkit-doctor-conformance is in early development and is not yet released for general use.
> Breaking changes will happen between versions, including changes to its settings,
> stored data and interfaces. Pin an exact version if you depend on it.

A kit for the [module doctor contract](../cortexkit-doctor/CONTRACT.md) on Windows,
Linux, and macOS.
Implement `Adapter` and pass it to `run(&mut impl Adapter) -> Vec<RuleResult>`.
Each `RuleResult` has a `name` and an `Outcome`: `Passed`, `Failed { reason }`,
or `Skipped { reason }`. Reasons are fixed codes, not child output or adapter
error messages. A skip is not a pass.

The adapter supplies `program(&self) -> &Path` and
`seed(&mut self, data: &Path, config: &Path) -> io::Result<()>`. Seed the two
empty directories with representative data and settings; do not replace the
directories themselves. The kit creates fresh homes for each check or fix rule,
the shared manifest invocation, and the help rule, with an empty state home
alongside the seeded data and config homes.
`output.valid` validates the quick check document, and `check.read_only` compares
all three home trees before and after a separate quick check. `check.full` validates
the full check document and runs the same before-and-after comparison.
`check.unasked_members` runs both checks without telling the program that the
caller reads a finding's `detail`, `commands`, `setup_step`, and `causes`, and
fails if a finding has one of them, even if `causes` would decode as absent. It
skips a check whose document is already invalid. The
comparison includes relative paths, entry types, exact link targets, file
sizes, and SHA-256 of regular files. It does not follow symlinks or junctions.
The two manifest rules inspect the same manifest invocation: `manifest.digest` is
skipped if `manifest.valid` fails. A stale templates digest fails only
`manifest.digest`. `cli.help` requires nonempty stdout and exit 0 from
`doctor --help`, from `--help` after each of `manifest`, `check`, and `fix`,
and from `doctor check --json --help`.

The adapter has optional `fixable_id()`, `full_fixable_id()`, and `needs_stop_id()`
getters (returning `Option<&FindingId>`) and `liveness()` (returning `Option<&Liveness>`).
`Liveness::PidFile(PathBuf)` and `Liveness::FlockFile(PathBuf)` specify a path
relative to the data home with no `..`. `FlockFile` uses `flock` on Unix and
an exclusive `LockFileEx` lock on the byte at offset `0x7fff_ffff_ffff_fffe`
on Windows. Use only a module test build for fix checks. Its test-only switch
must check `CORTEXKIT_DOCTOR_CONFORMANCE=1` before
reading `CORTEXKIT_DOCTOR_TEST_PRESENCE`; when the switch is `no_presence`,
inject a presence function returning `NoPresence`. Leave the switch out of
release builds. Declare that behavior with `non_prompting() -> bool`; it
defaults to `false`. The runner supplies the switches without terminal or console
access for kit fixes only. Ordinary check, manifest and fix invocations do not get them.

When `non_prompting()` returns `true`, `fix.stale_digest` and
`fix.no_presence_prompt` use the fixable id to check that a changed digest and
a missing Verify it's you prompt each cause the expected refusal (`plan_changed` and
`no_presence_prompt`). `fix.module_running` uses the needs-stop id and
holds the liveness signal while checking for a `module_running` refusal. It
skips if the stand-in makes that finding disappear or changes its digest. A
configured id must appear in the baseline check with a plan, and the needs-stop
id must have `needs_stop` set.

`fix.full_recheck` uses `full_fixable_id()` and skips if no id is supplied.
Seed a finding with a plan that appears only in the full check. The rule passes
its digest to `doctor fix --full` and expects `refused`/`no_presence_prompt`, showing
that the helper found the full-only finding before asking the person to verify
it's them.

`fix.no_change_on_refusal` compares all three homes across every attempted fix,
regardless of the outcome. For the running-module rule, the stand-in is already
active at the first snapshot and stays active through the second. If no fix
runs, the comparison rule skips. Without the non-prompting declaration all
fix rules skip and the kit never invokes `doctor fix`.

Those refusal runs don't announce `fix-sentence/v1` or `fix-progress/v1`.
`fix.unasked_sentence` and `fix.unasked_progress` fail if the program sends
either anyway; `fix.progress_stderr_only` fails if a progress line reaches
stdout. The rules skip when nothing is observed. Test a real repair's sentence
and progress in the part's own tests: the kit does not approve any repair.

The kit uses scratch homes and isolates process trees; it is not a filesystem
sandbox. Only run programs you trust. A before/after comparison does not detect
changes that were fully undone before the child exited.

The `test-fixture` feature builds the kit's fixture executable for its own
integration tests. Adopters do not need that feature.
