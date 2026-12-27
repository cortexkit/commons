# Changelog

## 0.1.3

- Add `Text`, `Phrase`, `Join` and `As` for other texts sent alongside their English wording, with a strict, all-or-nothing reader.
- Lists can publish and validate phrase definitions, check compatibility between releases, and include static phrase definitions alongside existing static cause lists.
- Add the `test-vectors/phrases-v1` samples.

## 0.1.2

- The contract says where a list lies (beside the archives of a release, never inside one) and that causes which many programs share belong to the library that finds them: `cortexkit-store` for databases, `cortexkit-doctor` for its checks. A caller asks for causes in a strictly read detail with `causes/v1` in its route's `consumer_capabilities`.
- A value of the new type `choices` holds several words of a fixed set (`Value::choices`, `ValueType::Choices`, `ValueSpec::choices`), and a `thing` can be a `plugin` (`ThingOf::PLUGIN`).
- Health with the status `ok` may have an entry that is only information; the contract says how readers show it.
- An app is released only when its shared words know every published code. A module isn't held back by missing translations.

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
