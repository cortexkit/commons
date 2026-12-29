# Changelog

## 0.1.1

- Says that it builds with Rust 1.85 and later.

## 0.1.0

- `outln!`, `out!` and `errln!` for reports, help and notes: a reader that stopped early ends nothing and causes no panic.
- `write_all` for a result that must arrive: a closed pipe is an error like any other.
- `Report` gives any writer the behaviour of `outln!`, and `is_closed` lets a command that follows something stop.
