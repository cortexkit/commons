# Worktree include vectors (v1)

Directory listing behavior was checked with Git 2.54.0 (Apple Git-157).

Each directory defines an independent Git repository fixture. Copy the fixture's
`.gitignore`, nested `config/.gitignore` if present, and `.worktreeinclude` if
present, to the same paths in the repository. Create the UTF-8 `files` from
`fixture.json` without adding a newline. Stage `tracked` paths, even if ignored.
Create `links` as directory symlinks (junctions on Windows). Initialize and
commit each `submodules` directory as its own repository, then stage it as a
submodule entry in the fixture repository.

`expected.json` is a list of invocations. Options omitted from `options` use
`Options::default()`. The expected result is either `selected` and `skipped`
arrays in bytewise path order or a named error with its details. Skipped reasons
and error names are the Rust variant names. `SHA256SUMS` contains checksums
for the vector files.
