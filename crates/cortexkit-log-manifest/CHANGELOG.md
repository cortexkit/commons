# Changelog

## 0.3.5

- Use `cortexkit-doctor` 0.7.0. Generated manifest bytes are unchanged.

## 0.3.4

- Use `cortexkit-doctor` 0.6.0. Generated manifest bytes are unchanged.

## 0.3.3

- Declare Rust 1.91 as the minimum supported Rust version.

## 0.3.2

- Accept repeated `--crate` flags and merge templates into one canonical
  manifest. Require `--out` for multiple crates. Single-crate bytes are unchanged.
- Add `generate_many` to the library and use `cortexkit-doctor` 0.5.0.

## 0.3.1

- Use `cortexkit-doctor` 0.4.0. Generated manifest bytes are unchanged.

## 0.3.0

- Use `cortexkit-doctor` 0.3.0 for the public manifest types. Generated
  manifest bytes are unchanged.

## 0.2.0

- Use `cortexkit-doctor` 0.2.0 for the public manifest types. Generated
  manifest bytes are unchanged.

## 0.1.0

- Generate and check canonical doctor log manifests from Cargo lib and bin
  targets, reporting skipped call sites and rejecting template id collisions.
