# Changelog

## 0.3.11

- Add `render_line`, which returns one finished line of the shared format with
  recognised secrets taken out, for a program that has a writer of its own.

## 0.3.10

- A very large `max_age_days` (for example 4294967295) keeps every day's log
  file. Before, it deleted all but today's.
- `LineSink` can open a bare file name such as `capture.log` on Unix. It keeps
  the working directory's mode.
- `LineSink` stays with its file when it was opened by a relative path and the
  process then changes its working directory. Before, rotation renamed and
  removed files of the same names in the new directory.
- `LineSink` removes only old generations that it can have written itself: the
  log's name followed by a number from 1 to 255. A file such as
  `capture.log.20261225` or `capture.log.0003` beside the log is left alone.
- Recording a span field again replaces its value instead of keeping every
  earlier one, so events under a long-lived span stay cheap. The rendered lines
  are unchanged.
- The documentation of `LineSink` says that a path may have only one sink.

## 0.3.9

- On Unix, every missing folder above the log folder is now created with mode
  0700 instead of inheriting the umask (for example 0755 or 0775), so a module's
  data folder stays private even when logging opens it first. A folder that
  already exists keeps its mode, except the log folder itself, which module
  segment logs still narrow to 0700 as before (`LineSink` still leaves an
  existing log folder unchanged). Windows is unchanged.

## 0.3.8

- Hide async-nats connector events by default because the bus client reports
  connectivity. Set `CK_LOG=<module_id>.dep.async-nats=error` to see connector
  errors, even without a `Crates` policy. Explicit ceilings still apply.

## 0.3.7

- Support module-path level ceilings, with the most specific ceiling applied
  after `CK_LOG` without changing logger names. Use this to suppress async-nats
  reconnect logs without dropping its other warnings and errors.

## 0.3.6

- Label dependency events as `<module_id>.dep.<crate>` and add dependency
  filtering with a default WARN cap and per-crate level ceilings.
- Recheck event levels and ceilings while writing so an outer `filter_fn`
  cannot bypass `CK_LOG`.

## 0.3.5

- On Windows, log files and newly created log directories are now owner-only:
  only the user running the program can open them, as with mode 0600 and 0700
  on Unix.
- When a log directory is narrowed on Windows, files already inside it,
  including nested ones, lose broader access too.

## 0.3.4

- Stop credential query redaction at `)` and `]` so URL wrappers and following diagnostic text survive.
