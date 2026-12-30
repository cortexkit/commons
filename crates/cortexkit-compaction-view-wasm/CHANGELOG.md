# Changelog

## 0.4.0

- Use compaction-view 0.8 and `PLAN_VERSION` 6. `clean_reply` keeps section
  signs that belong to a reply's text, such as "§ 433 BGB". The WebAssembly
  exports, the JavaScript loader and the JSON operation names are unchanged.

## 0.3.0

- Use compaction-view 0.7 and `PLAN_VERSION` 5. Bound encrypted reasoning can
  now cause a plan to refuse a view or strip invalidated parts. Use
  `plan_view_at` at version 4 to replay the prior behaviour.
- `rules_for_model` takes `{model, preserved_reasoning?}` through the existing
  JSON dispatcher. The WebAssembly exports and JavaScript loader are unchanged.

## 0.2.2

- Use compaction-view 0.6 to read and plan over host-omitted parts. The Wasm
  exports, JavaScript loader, and JSON operation names are unchanged.
  `clean_reply`, `plan_at` and `cleared_ride` keep their reply shapes.

## 0.2.1

- Use compaction-view 0.5 without changing the WebAssembly interface.

## 0.2.0

- Take compaction-view 0.4. `clean_reply` follows `PLAN_VERSION` 4: it no
  longer leaves a doubled space, or a space before closing punctuation, where it
  removes a well-formed tag from the middle of a reply. The JavaScript side is
  current-only: it never reproduces version 3, which exists only to rebuild bytes
  a runner recorded before adopting version 4.

## 0.1.2

- Take compaction-view 0.3. `plan_view`, `plan_view_at`, `apply_with_rules` and
  `check_rules` accept an optional `signed_floor` member: the id of the newest
  message whose signed reasoning the runner leaves out of every request after
  a change to the session's tools. Signed parts at or before it no longer make
  a view invalid, because the runner strips them itself. Without the member,
  every function behaves as before.

## 0.1.1

- Take compaction-view 0.2. Its new `cleared_ride` function is callable
  through the shared JSON dispatcher; every existing function behaves the same.

## 0.1.0

- First release of the WebAssembly compaction view library and its JavaScript
  loader, using the shared Rust implementation and JSON vectors.
