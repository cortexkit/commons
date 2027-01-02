# `tool-provider/v1` test vectors

The shared bytes every `tool-provider/v1` implementation and consumer checks.
The role document is [`CONTRACT.md`](../../CONTRACT.md).

| File | What it pins | Checked by |
|---|---|---|
| `call-key.json` | the `call_key` bound (1 to 256 bytes, each 0x21–0x7E, no space): valid keys, and invalid keys with the validator's error | the wire crate's validator test; the conformance runner sends every key to a live provider, as a call key and as a withdraw target |
| `call-step.json` | `step` on a first and later call, and malformed positions refused as `invalid_request {field: "step"}` | the wire crate's `call_step` validator test |
| `call-image-types.json` | `image_types` on a call: what a provider reads and which picture types it may choose, malformed values read as absent | the wire crate's `call_image_types` test |
| `schema-digest.json` | the structural `schema_digest`: exact digests, schema pairs that differ only in description text or key order (same digest), and pairs that differ in structure (different digest) | the wire crate's digest tests; the runner recomputes every live tool's digest |
| `schema-pin.json` | the `tp1` schema-pin encoding (`tool`, `schema_digest`, `semantics`): canonical pins with their parts, and refused strings | the wire crate's pin test; the runner sends every refused pin to a live provider |
| `tool-versions.json` | a versioned catalog and view tool, examples of both pin forms and their admission outcomes, and invalid catalog versions | the wire crate's `tool_versions` tests |
| `reply-shape.json` | a reply body that is the bare answer object (a `tool.withdraw` `withdrawn` answer), never wrapped in `result`, and a refusal body whose other fields ride inside `detail` | `replies_are_bare_answers_and_refusals_keep_detail_inside` |
| `withdraw-answers.json` | `tool.withdraw` reply bodies (known, unclassified, malformed) and the caller policy for replies and route errors | the wire crate's decoder and policy tests |
| `withdraw-requests.json` | `tool.withdraw` requests with and without the reason `person_stopped` | the wire crate's request types |
| `role-describe.json` | `role.describe` answers a consumer accepts or refuses, including a valid `tool_capabilities` index and unsorted, repeated, malformed or empty indexes | the wire crate's `check_describe` test |
| `catalog-schemas.json` | flat and non-flat argument schemas | the wire crate's `check_flat_schema` test |
| `catalog-requests.json` | `tool.catalog` request bodies: without a `preset` (the encoding omits the member), with `preset: "default"` and params, with a system-text item that names a preset and with one that omits it (the provider's default text; the encoding omits `system_text.preset`), and an unknown preset with the `invalid_request {field: "preset"}` refusal body | the wire crate's request round-trip and refusal tests; the runner's `catalog_unknown_preset_refused` sends an undefined preset to a live provider, and `system_text_preset_optional_served` sends a system-text item without a preset |
| `catalog-answers.json` | a full and a `digest_only` catalog answer (same `catalog_digest`), and tool entries a decoder refuses | the wire crate's catalog test |
| `capability-info.json` | shared titles, summaries and kinds in defined-tag order, and capability grouping examples | the wire crate's `capability_info` tests |
| `capability-guides.json` | accepted catalog guide maps and named refusals; `whole_answer: true` means the guide map decodes but the catalog check refuses an uncarried tag | the wire crate's `capability_guides` tests; the kit checks served catalog answers |
| `tool-result-v1.json` | ordered text and image replies, tool errors with stable codes, structured program data, unknown parts, and malformed content/error/image/size cases | the wire crate's named decode-and-validate tests; `tool_result_v1_valid` checks live replies only for tools declaring the format |
| `held-reply-v1.json` | held replies for consent, login handoff, login capture and running work; open reasons and opaque detail; malformed held/error, reason, detail and content cases; the two-capability route-bind gating table; which reasons are person waits (unknown reasons are not) | the wire crate's named decode-and-validate, gating and `is_person_wait` tests; `tool_result_held_reply_route_gating` exercises a live provider declaring `late_results` |
| `held-update-v1.json` | non-terminal consent-to-running updates followed by a result for one call; held payloads with and without opaque detail, including an unknown reason; malformed reason/detail, forbidden result/outcome/reduction and missing-member cases; the three-capability bind gate and held-first-reply prerequisite | the wire crate's `held_update_v1` tests, including terminal-answer selection, cursor-order person waits and a frozen 0.13.2 decoder that preserves updates as unknown |
| `held-release.json` | releasing a held call (`held-release/v1`): the provider and four-capability consumer opt-in, the bind gate, the answer each yield reason gets for an eligible held call, the answers, an accepted release's terminal `result` entry without `held`, and the withdraw answer after a release | the wire crate's `held_release` tests; the runner's `held_release_*` cases check a live provider |
| `call-modes.json` | classic-only omission, pinned catalog-content digests for default and nondefault mode lists, and empty, duplicate and unknown declarations | the wire crate's mode tests; the runner's `catalog_modes_valid` checks every live tool with `check_modes` |
| `reply-deadline.json` | per-tool reply deadlines, integral and unusable hold arguments, fallback floors, saturating arithmetic, and valid, invalid and malformed declarations | the wire crate's reply tests; the runner's `catalog_reply_valid` checks every live tool with `check_reply` |
| `call-keepalive.json` | the exact keepalive PUSH body, keepalive recognition (including extra members and non-object bodies), and deadlines with and without keepalive for absent replies, `max_ms` and `hold_argument` | the wire crate's `call_keepalive` tests |
| `emits-events.json` | per-tool `emits_events`: `false`, `true` and absent entries that decode and round-trip, an explicit `null` that decodes as absent and encodes without the member, and non-boolean values a decoder refuses | the wire crate's `emits_events` tests, which also check that the existing catalog vectors, which never declare it, keep their bytes and digests; the runner's `catalog_emits_events_boolean` checks that every live declaration is a JSON boolean |
| `composition-digest.json` | the `composition_digest` rule: each composition with its exact JCS bytes and digest, and objects that differ only in key order (same digest) | the wire crate's `composition_digest` test |
| `late-results.json` | the `late_results` request, reply, ack, entry kinds (including an unknown one) and malformed entries | the wire crate's late-result tests |
| `rich-ui-stamp.json` | the optional `system_text.rich_ui` stamp (`RichUiStamp`): an unstamped system-text answer that carries no `rich_ui` member and a stamped one, both round-tripping; valid stamps (dialect of 1 to 32 printable ASCII characters, 64-lowercase-hex catalog digest, an unknown member ignored); and stamps a decoder refuses, each naming `rich_ui.dialect` or `rich_ui.catalog_digest` | the wire crate's `rich_ui_stamp` tests |
| `catalog-model.json` | optional and valid ordinary-request model selectors, and malformed selectors refused naming `params.model`: missing provider, empty model, extra variant member and non-object | the wire crate's model-shape test; the runner's `catalog_model_malformed_refused` sends malformed samples to advertising providers |
| `catalog-tools.json` | optional `params.tools`, selection in provider order, indexed refusals for malformed elements, and unserved names refused by default or reported in request order under `params.tools_missing: "omit"`, including an omitted `params.direct` name | the wire crate checks the vectors; the runner checks narrowing against the live catalog and reuses the default refusal samples for advertising providers |
| `catalog-removed.json` | opt-in and refusal forms, omission of empty lists, selection with `params.tools` and `tools_missing: "omit"`, message and count bounds, and tolerant reading without changing the catalog identity | the wire crate checks selection and reading; the runner reuses the refusal samples for advertising providers |
| `catalog-direct.json` | optional `params.direct`, including empty, partial and full selections in provider order, and named refusals | the wire crate checks the vectors; the runner checks direct selection and reuses the refusal samples for advertising providers |
| `catalog-text-override.json` | optional `params.text_override`, the applied override's name and digest, the digest-only reply, and the unknown-name refusal | the wire crate checks the vectors; the runner checks the same forms with names supplied by the advertising provider's adapter |
| `catalog-notice-templates.json` | opt-in preset-scoped template requests, two runner templates (including an enum slot), an empty list, and named refusals for provider bounds or unsupported requests | the wire crate and kit decode the shared vectors; the kit's `catalog_notice_templates` checks live opt-in/omission/refusal behavior and bounds, not slot rules or plan composition |
| `model-visible-size.json` | exact decoded byte and line counts (§4.5) for negotiated and legacy results. Legacy envelopes exclude program data and metadata, standalone JSON retains canonical accounting, and empty, malformed and media cases pin selection. Repeated text tests both inclusive limits for negotiated and legacy replies. Refusals and late-result selection aren't covered | the wire crate's `model_visible_size` tests |

`SHA256SUMS` pins every file in this directory, including this README. The
wire crate checks these sums when its `test-vectors` feature is enabled.

Changing a vector changes the contract: bump the role crate's version and say
why in the commit.

The oversize `tool-result-v1.json` case uses `expand_text` to repeat the text at
the `part` index `repeat` times before serializing and decoding. This pins
the 3 MiB refusal without checking in a multi-MiB string. The result-format
omission test also compares encoded catalog bytes and the existing
`call-modes.json` digest pins; the older vectors remain unchanged.

The conformance crate reads `call-key.json`, `schema-pin.json` and
`catalog-notice-templates.json` from the
wire crate's public `vectors` module. Its dependency enables the
`test-vectors` feature, so the published conformance package needs no vendored
copies or repository checkout.

`user-commands.json` pins separate command declarations, example-provider JCS
catalog bytes and digests with and without commands, request/reply bounds, the
route-scope admission table and late progress/result shapes. The absent catalog
is the existing call-modes baseline. Catalog digests remain provider-defined.

`presets.json` pins `CatalogAnswer.presets`, the list of presets a provider
serves. Its absent catalog is the `user-commands.json` absent catalog byte for
byte, so a provider listing no presets keeps its bytes and digest; the present
catalog adds a list, which changes the content digest. It also pins valid
lists (up to 16 names of up to 32 bytes) and lists `check_presets` refuses: a
bad name, a duplicate, 17 entries, and a list in the answer to a request that
named a preset. The conformance runner's `catalog_listed_presets_served`
requests every listed preset from a live provider.

`views.json` pins the optional `tool.views` request, a view and an
unknown pin, plus malformed requests and replies. Record field kinds are owned
by `tool-display/v1`; that package carries an identical copy of this vector.

`view-halves.json` pins the optional `half_of` marker on a per-pin manifest.
It covers pairings with a peer-message card, an ask-answer card and a notice,
forward-compatible reader behavior, and named refusals for invalid markers.

`view-tools.json` pins a matching `tool` definition, a definition with mismatched
semantics, and a legacy view without `tool`, including its exact serialized
bytes. It uses the digest of `{"type":"object"}` from `schema-digest.json`.
The provider owns these bytes; tool-display carries an identical copy.

`view-summary.json` gives a view with ordered summary cases and named reads.
Each refusal edits the view at a JSON pointer: replace the member when `replace`
is present, otherwise remove it. Unknown summary kinds survive display decoding
but fail the provider's writer check.

`notice-views.json` pins notice entries alongside tool views, plus their
views-bucket keys and a one-pin `tool.views` reply as a bucket value, version
boundaries and invalid entries. Its `notice_cases`
map refers to the finished, failed, still-running, watch and fold-pair cases in
tool-display's `notices.json`. The template values are opaque wire examples,
not renderable templates.

`view-revisions.json` pins how a refetched view compares with the view kept
for the same pin (`ViewManifest::compare_with_kept`): identical, a higher
template revision with a template change or appended read, a lower revision,
and conflicts for a changed template or record schema. Each case
compares its `fetched` view with the shared `kept` view; a case's optional
`kept_revision` (default 0) is the kept view's `template_revision` for that
case.

`reply-custody.json` pins the optional catalog `execution_mode` vocabulary
(including absent and unknown values), dependency refusals and pure decisions
for keyed custody, held results and ordinary route closure. The mode is always
read from the catalog frozen for the run. A Pure direct reply may omit its
entry, while a Pure held reply keeps its existing late-result obligation.
