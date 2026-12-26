# Changelog

## 0.1.1

- The contract now lists doctor findings as a place for causes. The Rust API is unchanged.

## 0.1.0

- First release of the `cortexkit.causes/v1` crate: `Cause`, `Causes` (1 to 8
  entries) with lenient `from_detail` / `from_object` readers and non-losing
  `add_to_detail` / `add_to_object` writers, `passed_on` / `pass_on` for
  passed-on errors, and open `Group`, `Started` and `ThingOf` strings with
  constants and `known()`.
- `Value` wire forms with a builder for every value type of the contract,
  including `thing` (`{id, name?}`) and its open `of` set in lists.
- `CauseList` with Rust builders (`const` `StaticCauseList` or plain function),
  canonical sorted `to_json()`, `parse`, `check` and `allows`, and `compatible`
  between two releases' lists.
- Shared test vectors under `test-vectors/causes-v1` at the repository root.
