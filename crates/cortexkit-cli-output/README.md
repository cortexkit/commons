# cortexkit-cli-output

> [!WARNING]
> **Alpha.** cortexkit-cli-output is in early development and is not yet released for general use.
> Breaking changes will happen between versions, including changes to its settings,
> stored data and interfaces. Pin an exact version if you depend on it.

`println!` panics when nobody reads its output any more, as in `ck module list | head -1`: the
person sees a Rust error and an exit code of 101 for a command that did nothing wrong. This
crate prints without that, and keeps the opposite case apart: a result that somebody waits for
must not disappear quietly.

```rust
use cortexkit_cli_output::{errln, is_closed, outln, write_all};

// Reports, lists, help and `--version`: when the reader is gone, the rest is dropped.
outln!("{:<12} running", "aft");
errln!("One module has a problem.");

// A command that follows something ends when nobody follows it any more.
while !is_closed() {
    outln!("the next line");
#   break;
}

// A document for another program, or a list that is marked as read afterwards:
// only `Ok` means that all of it has left this program.
write_all(b"{\"unread\":[]}\n")?;
# Ok::<(), std::io::Error>(())
```

| The output | Use | The reader is gone | The disk is full |
| --- | --- | --- | --- |
| A report, a list for a person, help, `--version` | `outln!`, `out!`, `Report` | dropped quietly; the command goes on and keeps its own exit code | a sentence on stderr, exit code 1 |
| A document that another program needs, or anything the command acts on once it was read | `write_all` | an error for the caller | an error for the caller |
| A question to the person, or a secret | neither: use a terminal | | |
