# cortexkit-causes

> [!WARNING]
> **Alpha.** cortexkit-causes is in early development and is not yet released for general use.
> Breaking changes will happen between versions, including changes to its settings,
> stored data and interfaces. Pin an exact version if you depend on it.

Programs send what went wrong as facts — a code, a group, and named values — not as a sentence.
Apps and readers turn those facts into the person's language with their own library of words.
This crate is the one shared type and check set for those facts and for the `cortexkit.causes/v1`
list a program publishes. [CONTRACT.md](CONTRACT.md) is normative.

It is pure: only `serde` and `serde_json`, no connection, clock, threads or file access, and no
panic on any input. It builds for `wasm32-unknown-unknown`, iOS and Android.

## How a module uses it

Build the list once (in a plain function as below, or as a `const StaticCauseList` converted with
`.to_list()`). `check()` and `allows()` hold what the module really sends against its list.
`to_json()` gives the exact bytes for `--causes` and `causes-<owner>.json` (`list.file_name()`).

```rust
use cortexkit_causes::{Cause, Causes, CauseDefinition, CauseList, Group, Value, ValueSpec};
let list = CauseList::new("quota-reader").with_cause(
    CauseDefinition::new("five_hours_used_up", Group::LIMIT, "The plan's five hours are over. Wait for the reset or change plan.")
        .with_value(ValueSpec::thing("provider", "provider")),
);
let cause = Cause::new("five_hours_used_up", Group::LIMIT).with_value("provider", Value::thing("p-one"));
assert!(list.check().is_ok() && cause.check().is_ok() && list.allows(&cause).is_ok());
let detail = Causes::from(cause).add_to_detail(None); // writes detail.causes
assert!(Causes::from_detail(&detail).is_some());
// On --causes: print!("{}", list.to_json()) and exit 0 without a connection.
```

When passing on another module's or program's error, put one's own entry first and fill in
`module` on origin entries where it was absent, without touching entries that already name one:

```rust
use cortexkit_causes::{Cause, Causes, Group};
let origin = Causes::from(Cause::new("two_keys_stored", Group::SIGN_IN));
let combined = origin.passed_on(Cause::new("upstream_refused", Group::CONNECTION), "quota-reader");
let error_detail = combined.add_to_detail(Some(serde_json::json!({"request_id": "r-1"})));
assert_eq!(error_detail["request_id"], "r-1"); // other members of detail survive
assert_eq!(error_detail["causes"][1]["module"], "quota-reader");
```

## How a reader uses it

`Causes::from_detail(&detail)` reads `detail.causes` leniently: entries without a valid `code` or
`group` are skipped, the rest stay in order, unknown members are ignored, and an unknown `group`
is kept as it came while `group.for_reader()` (or `cause.group_for_reader()`) reports `other`.
It returns `None` when fewer than one valid entry remains. For a `causes` array beside `state`,
`summary` or text (a failed row, a health report, a stored notice), use `Causes::from_object`
and `Causes::add_to_object`.

Types stand in your `CauseList`, not on the wire. A string can be a `name` or a `choice` and an
integer a `count`, `size`, `time` or `duration`; `list.allows(&cause)` checks an entry's group,
required values, wire forms and `choice` options against the list. If an entry's value has
another form than your list says — including malformed values kept in `Value::Other` — treat
the entry as an unknown code and fall back to the group's general sentence.

Two kinds of text never come from causes: `message` stays in English for whoever repairs
something, and is never shown to a person as the explanation (offer it only as "details to copy",
with the code). A reader offers "Try again" as a harmless button only with `started: "no"` or
where the code's own words say that repeating changes nothing.

## Phrases and other texts

Use a `Text` in `words` beside complete English wording, where the enclosing contract permits
it. Unlike causes, an invalid part makes the entire `Text::from_json` or serde read fail. A reader
uses English for the whole item if it cannot render all of its texts in the person's language.

```rust
use cortexkit_causes::{As, Join, Phrase, StaticCauseList, StaticPhraseDefinition, Text};

const LIST: StaticCauseList = StaticCauseList { owner: "parcel-desk", causes: &[] };
const PHRASES: &[StaticPhraseDefinition] = &[
    StaticPhraseDefinition::new("delivery_requested", As::SENTENCE, "A delivery awaits approval."),
];
let list = LIST.to_list_with_phrases(PHRASES);
let prompt = Text::joined(Join::SENTENCES, vec![
    Text::Phrase(Phrase::new("delivery_requested")),
    Text::written("Pine Lane"),
]);
assert!(list.check().is_ok() && prompt.check().is_ok());
assert_eq!(list.allows_text(&prompt), Ok(0)); // no phrases from another owner
```

`to_list_with_phrases` takes a separate slice, so existing `StaticCauseList` literals and
`.to_list()` calls are unchanged. `allows_text` checks phrases belonging to this list and reports
how many phrases belong to other owners; check those against their own lists before rendering.

## Compatibility between releases

`compatible(&old, &new)` returns a list of `Problem`s for breaking changes: removing a code
(even a retired one), un-retiring a code, changing a code's group, removing or changing a value
(type, `of`, `optional` flag or `choice` options), or adding a required value to an existing code.
Adding codes, adding optional values and retiring a code in place are allowed.
The same rules apply to phrases. Changing a phrase's `as` or moving a code between causes and
phrases is breaking.

## Test vectors

`test-vectors/causes-v1` and `test-vectors/phrases-v1` hold the shared samples and their `SHA256SUMS`.
Integration tests that read them run with `cargo test -p cortexkit-causes --features test-vectors`.
