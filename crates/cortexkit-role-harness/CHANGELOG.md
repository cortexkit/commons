# Changelog

## Unreleased

- When `Harness::kill_at` returns an error, `CrashDriver` no longer takes the module for killed:
  `restart` refuses that state root, and the same point can be cut on a fresh one.
