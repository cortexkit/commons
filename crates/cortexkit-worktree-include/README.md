# cortexkit-worktree-include

Select existing files listed in a repository's root `.worktreeinclude` that
Git reports as ignored. Patterns use `.gitignore` syntax, including negation,
anchoring and folder patterns. A folder pattern includes its regular files
unless another pattern excludes them. Git checks the result against the index
and the effective ignore rules, including nested `.gitignore` files,
`.git/info/exclude` and `core.excludesFile`, with
`git ls-files --others --ignored --exclude-standard --directory`.
Tracked files are never selected. Tracked submodules are separate repositories
and are not traversed.

```rust
use cortexkit_worktree_include::{select, Options};
use std::path::Path;

let result = select(Path::new("."), &Options::default()).expect("select ignored files");
```

`Options::default()` allows credential names and sets no file or byte cap.
Set `exclude_credentials`, `max_files` and `max_bytes` for destinations that
need those restrictions. `is_credential_name` exposes the same name check for
callers validating individual files. With `max_files` or `max_bytes`, the
selector considers eligible files in bytewise path order. Skipping a file that
exceeds the remaining byte budget does not stop a later, smaller file from
fitting. Results list selected paths and sizes, and skipped paths and reasons,
in bytewise path order.

For bounded cost, unlike Claude Code, the selector enters a folder Git ignores
as a whole only when a pattern matches the folder itself or a literal pattern
prefix reaches inside it. File patterns like `*.log` and `**/x.json` therefore
do not find files within wholly ignored folders like `target/` or `node_modules/`.
Name the folder or a path inside it to reach it. A last part with `*` or `?`
matches only directly in the named folder: `/cache/*.txt` doesn't enter
`cache/build`, but `/cache/**/*.txt` does.
The selector resolves the checkout root once, then never enters `.git` or
traverses symlinks or Windows reparse points (such as directory junctions)
within the checkout. A symlink entry is reported only if it matches the include
patterns as a non-directory and Git ignores the link itself. `max_entries`
bounds the combined number of entries Git lists and the selector walks
(default 100,000); exceeding it returns an error rather than a partial selection.

A missing list selects nothing. The list must be a regular, non-symlink UTF-8
file. If a line can't be parsed, the error includes its line number and text
and nothing is selected. Git must be available on `PATH`. Selection is a
snapshot: callers must reopen each file without following links in its path
and re-check that the opened file is regular.
