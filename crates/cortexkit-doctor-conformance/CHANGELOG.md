# Changelog

## 0.7.13

- Uses `cortexkit-doctor` 0.7.13.

## 0.7.12

- Uses `cortexkit-doctor` 0.7.12.

## 0.7.11

- Uses `cortexkit-doctor` 0.7.11.

## 0.7.10

- The kit now checks refusal runs for unasked fix sentences and progress, and
  for progress on stdout. Parts that don't send either get skipped rules, not
  failures. Test the sentence and updates from real repairs in the part's own
  tests; the kit still never approves a fix. Uses `cortexkit-doctor` 0.7.10.

## 0.7.9

- Uses `cortexkit-doctor` 0.7.9.

## 0.7.8

- Uses `cortexkit-doctor` 0.7.8.

## 0.7.7

- Built with `cortexkit-doctor` 0.7.7. The kit tests that the doctor's published
  cause list can be read; module conformance rules are unchanged.

## 0.7.6

- Built with `cortexkit-doctor` 0.7.6. `check.unasked_members` now rejects an
  unasked `causes` member, even if the decoder would ignore its contents.

## 0.7.5

- Built with `cortexkit-doctor` 0.7.5.

## 0.7.4

- Built with `cortexkit-doctor` 0.7.4.

## 0.7.3

- Built with `cortexkit-doctor` 0.7.3.

## 0.7.2

- Pin `cortexkit-doctor` 0.7.2. Rule names, codes and checks are unchanged.

## 0.7.1

- Pin `cortexkit-doctor` 0.7.1, whose contract lets a check read the store of a
  module that isn't running. Rule names, codes and checks are unchanged.

## 0.7.0

- Pin `cortexkit-doctor` 0.7.0, whose findings can carry `detail`, `commands`
  and `setup_step`.
- Add the rule `check.unasked_members`. It runs the quick and full checks as an
  older caller would, without `CORTEXKIT_DOCTOR_READS`, and fails with
  `unasked_members` if a finding has one of the three. Such a caller would lose
  the module's whole answer. Modules that use the module helper pass without a
  change, and so do modules built with an earlier version.

## 0.6.1

- Pin `cortexkit-doctor` 0.6.1, which names the OS approval step "Verify it's
  you" in its docs. Rule names, codes and checks are unchanged.

## 0.6.0

- Pin `cortexkit-doctor` 0.6.0, whose helper refuses `no_presence_prompt`
  instead of falling back to a terminal when no OS prompt is available.
- Rename the rule `fix.no_terminal` to `fix.no_presence_prompt`; it and
  `fix.full_recheck` now expect `refused`/`no_presence_prompt`. Update any
  tooling that matches rule results by name.

## 0.5.1

- Declare Rust 1.91 as the minimum supported Rust version.

## 0.5.0

- Pin `cortexkit-doctor` 0.5.0 and cover valid and invalid `run` log sources.
- Isolate and snapshot an empty scratch state home alongside data and config
  so read-only and refusal checks catch changes there too.

## 0.4.2

- Require help to succeed in `doctor check --json --help` and pin
  `cortexkit-doctor` 0.4.2.

## 0.4.1

- Require help at every level of the module doctor CLI and pin
  `cortexkit-doctor` 0.4.1.

## 0.4.0

- Run the same conformance rules on Windows and pin `cortexkit-doctor` 0.4.0.

## 0.3.1

- Pin `cortexkit-doctor` 0.3.1. The conformance checks are unchanged.

## 0.3.0

- Pin `cortexkit-doctor` 0.3.0 and check full-mode output, read-only behavior,
  and rechecking of findings during a full fix.

## 0.2.0

- Pin `cortexkit-doctor` 0.2.0. The wire contract is still `doctor/v1`.
- Report `no_doctor` when the check command exits 2 with empty stdout and
  `repository` when the manifest contains an invalid repository URL.

## 0.1.1

- No output change; pin `cortexkit-doctor` 0.1.1 so dependents no longer get
  `serde_json`'s `float_roundtrip` feature through `serde_jcs`.

## 0.1.0

- Add a Unix adapter for isolated check and manifest conformance rules.
- Compare both scratch homes by path, type, symlink target and file content.
- Check stale-digest, running-module and no-terminal refusals on declared
  non-prompting test builds, and compare both homes across every attempted fix.
