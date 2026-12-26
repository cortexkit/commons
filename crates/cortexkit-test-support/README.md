# cortexkit-test-support

> [!WARNING]
> **Alpha.** cortexkit-test-support is in early development and is not yet released for general use.
> Breaking changes will happen between versions, including changes to its settings,
> stored data and interfaces. Pin an exact version if you depend on it.

Portable CortexKit test helpers. **Use as a dev-dependency only**, not in production.
Licensed under MIT. This crate contains no application-store dependencies.

```toml
[dev-dependencies]
cortexkit-test-support = "0.1.20"
```

## Scratch fixtures

`ScratchDir::new("label")` creates a unique directory beneath the shared
scratch root and a `k<PID>-<kernel-start-identity>` process directory. Normal
drop removes it. `keep()` and panic unwinding preserve it and print its path.
Failed tests therefore retain their evidence. Unsupported process-identity
platforms use an unknown start marker; such roots are never reaped on uncertain
evidence.

On Unix, the `ckdev_binary` copy cache and macOS `ScratchDir` root use `$TMPDIR`
when it is non-empty, absolute, and canonicalizes outside `/private/var/folders`;
otherwise they use `/tmp`. Canonicalization also catches macOS paths spelled
through `/var/folders`. This keeps worker task temp roots writable while avoiding
macOS's assessed user-temp tree; Windows keeps its existing system-temp behavior.

Initialization sweeps process roots only when `subc_os::process_identity::liveness`
positively reports Dead. Live owners, unknown or incompatible identities,
malformed process-root names and legacy encodings survive. Non-process fixtures
retain the 24-hour age rule; directories with young descendants and symlinks
survive. The `stable-bin` executable directory is exempt from the entire sweep.
`wait_until_gone` uses the same liveness API;
unknown is never considered gone (including unsupported platforms).

## Executables and spawn guard

`ckdev_binary(built)` publishes a content-addressed, read-only **copy**, never a
hard link, including for a binary already named `ckdev-*`, so a test never runs
an executable from its build folder. `ckdev_file_name` maps `ck-example` to `ckdev-example`, `ck` to
`ckdev-ck`, and preserves `.exe`. Windows staging ensures an `.exe` suffix.
`stage_test_binary` is the narrower compatibility helper: only `ck-*` names
are staged; other names pass through.

By default, Unix staging uses a per-user root under the selected temporary base
described above; Windows uses the system temp directory. Fenced children use
`CORTEXKIT_CKDEV_ROOT` to share the parent's executable cache without sharing
its `TMPDIR`. The override must name an existing, absolute directory, not a
symlink. On Unix, the directory must belong to the current user and not be
writable by anyone else; Windows does not check ownership or ACLs.
A `cp` child writes Unix staging files so the test process holds no writable
descriptor to an executable. Windows uses `fs::copy`.
A private staging directory is atomically renamed into its content address;
concurrent requests reuse one published file. Digests are checked before use,
including reuse. Within a process, the source digest and successful published-copy
check are memoized by device, inode, length, and full-nanosecond modification time;
an identity change triggers a fresh hash. Sidecar timestamps record every use
without changing the binary.
A new build opportunistically prunes entries unused for three days, then the
least recently used entries until the cache is at most 10 GiB. The returned
entry and entries used within 30 minutes are kept even over that budget.
Pruning runs at most once per process and per hour across processes; errors
are logged without failing publication, including locked Windows executables.
Do not modify a publication. A source rebuild receives a different path.

On macOS, a Mach-O publication is not an exact copy: its debug map (the N_OSO
entries that point at object files in the build folder) is removed with
`/usr/bin/strip -S` and the result is ad hoc re-signed with
`/usr/bin/codesign -f -s -`. Symbolicating the running copy therefore never
opens files in the build folder, which on a removable volume triggers a macOS
privacy prompt. Function names stay in backtraces. A failing tool fails the
publication; nothing unstripped is published. These publications have their own
content addresses, and their sealed directory records the stripped file's digest
in `.published-digest` for the reuse check.

```no_run
use cortexkit_test_support::{ckdev_binary, dev_command, checked_output};
let placed = ckdev_binary("target/debug/ck-example");
let output = checked_output(dev_command(placed).arg("--version"))?;
# Ok::<(), std::io::Error>(())
```

`dev_command` refuses production names (`ck` and `ck-*`, case-insensitively),
except Cargo's hashed test harnesses. Its return type is a standard `Command`:
use `checked_output` rather than plain `.output()` when a failed child should
be an error naming its exit code or Unix signal number and name. Explicit
production-name exemptions take a caller-owned exact `(test, stem)` table and
verify the calling test thread as well.

Consumers should call `assert_test_binary_spawns(&[test_directory, ...])` from
one test. This recursive lexical scan ignores comments and catches direct
production artifact spawns, adjacent unwrapped spawns, and simple raw-path
bindings. It is not a Rust data-flow analyzer: also use the runtime name guard.
Missing directories and an empty Rust scan fail instead of silently passing.

On Unix, `stable_executable` and `stable_executable_dir` provide reusable
content-addressed fake executable files in the exempt stable-bin directory.

## Fenced daemon lifecycle

`TestDaemonCommand` refuses programs not named `ckdev-*` at spawn and refuses
`kill_on_drop(false)`. It clears inherited credentials and module identity,
inherits only allowlisted variables, and redirects HOME, all XDG roots, and
TMPDIR into scratch. Call `.fenced_root("EXAMPLE_STORAGE_ROOT", "storage")` to add a
caller-selected directory variable; fixed roots never name a consuming repository.
These roots, including caller additions and the shared executable cache, are
reapplied at spawn: `.env` and `.env_remove` cannot bypass the daemon fence.

Unix consumers require **`python3` on PATH** for lifecycle supervision, plus `ps`
and `cp`. If `python3` cannot be spawned, the error names that requirement.
A pipe watcher owns the daemon's process group, terminates descendants on EOF
(even when the harness is killed), and reaps the daemon on normal exit or
panic. Drop is synchronous and bounded. Windows uses Tokio child kill-on-drop;
it does not promise Unix process-group or orphan-descendant supervision.
`SubcDaemonBinary` specifically builds the platform daemon `ck-subc` from the
`subconscious` sibling checkout. Its `build` and `try_build` methods take the
caller-selected dependency checkout names to include in the cache key.
`SubcDaemonBinary::command` returns only the guarded builder; its path is private.
`fenced_command` provides the ambient environment fence for other tools, but
as a standard command its roots can subsequently be overridden by the caller.
`fenced_command_with_roots(program, scratch, &[("EXAMPLE_STORAGE_ROOT", "storage")])`
adds caller-selected roots to that standard command. Extra subdirectories must be
plain names, built-in variables cannot be replaced, and symlink roots are refused.

`sign_test_binary(path, identity)` signs best-effort on macOS. An explicit identity
wins over `CORTEXKIT_TEST_SIGNING_IDENTITY`; no configured identity means no
signing. Callers can explicitly request ad-hoc signing with `Some(OsStr::new("-"))`.
Ad-hoc signing uses no certificate or keychain signing identity. Already-valid
signatures are reused. Sign built binaries **before** staging,
not read-only publications. `warm_exec_fenced` runs `--version` through the fence
and reports failures without making warm-up mandatory.

## Sibling builds and privileged tests

Sibling cache helpers key builds by clean/dirty source content and caller-selected
dependency revisions. `sibling_build_revision(repo, revision, dependency_checkouts)`
and `build_sibling_binary(repo, sibling, bin, dependency_checkouts)` take the
adjacent dependency checkout names explicitly; pass `&[]` for no dependencies.
An OS file lock serializes building and publication across processes;
the four most recently used revisions are retained. `CachedSiblingBinary`
separately exposes the published build target and the staged executable path.
`sibling_cargo_build` always uses `--locked`, so a stale sibling lock fails
without rewriting it. The shared cache lives in the user's
`.cache/cortexkit-tests/sibling-target` directory, unless
`CORTEXKIT_TEST_SIBLING_CACHE_ROOT` names another absolute root, with one
directory per sibling beneath it. When each test gets a fresh home directory,
as on a remote runner, set it to the same user-owned path for every test so
they share one cache.

The Git queries that key a sibling build trust exactly that checkout, by its
canonical path, for each invocation, so they also work on a source snapshot
that another OS user owns. Trusting it lets Git read the checkout's config,
which is no wider than the build that follows, since building the checkout
runs its build scripts anyway. Pass only checkouts you would build. The
queries turn off `core.fsmonitor`, hash raw bytes without external diff or
text conversion, and never write the checkout's index.

`sibling_checkout` resolves an adjacent repository, including from linked
worktrees. Workspace resolution is runtime-based, not this dependency's source
location: `git rev-parse --show-toplevel` in the current directory, or explicit
`CORTEXKIT_TEST_WORKSPACE_ROOT`. `sibling_target_dir` uses that workspace's
`target/sibling-target`, not the sibling's active target directory.

`privileged_tests_enabled(test, needs)` opts in only when
`CORTEXKIT_PRIVILEGED_TESTS=1`, otherwise prints the skip reason. Callers return
early when it is false. No privileged operations are performed by this crate.
