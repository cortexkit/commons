# cortexkit-role-tool-provider

> [!WARNING]
> **Alpha.** cortexkit-role-tool-provider is in early development and is not yet released for general use.
> Breaking changes will happen between versions, including changes to its settings,
> stored data and interfaces. Pin an exact version if you depend on it.

Wire types and vectors for `tool-provider/v1`: tool catalogs, calls, results, and withdrawal.

Add to `Cargo.toml`:

```toml
[dependencies]
cortexkit-role-tool-provider = "0.15.44"
```

To include the shared vector bytes in your build, enable `test-vectors`:

```toml
[dependencies]
cortexkit-role-tool-provider = { version = "0.15.44", features = ["test-vectors"] }
```

The feature exposes `cortexkit_role_tool_provider::vectors::FILES` and a
constant for each file, including `held-reply-v1.json` and `held-update-v1.json`. The vectors ship inside
the crate package, pinned by `SHA256SUMS`.

Any provider may publish a `tool_capabilities` tag index in `role.describe`
for discovery. Providers accepting `params.model` advertise `CATALOG_MODEL`
(`tool-catalog-model/v1`) in `role.describe`; consumers send it only to those
providers. `catalog::check_model_param` validates the selector's exact
`{provider, model}` shape.

The [contract](CONTRACT.md) is normative. See the [conformance runner](../cortexkit-role-tool-provider-conformance/README.md) and [role/conformance guide](../../docs/role-contracts.md) for implementation testing.

Providers can serve [notice views](CONTRACT.md#notice-views) beside tool views in
`tool.views` and their views bucket. As for tool views, each bucket value is a
one-pin `tool.views` reply, `{"views": {"nv1:…": <entry>}}`, keyed by the
lowercase hex of the pin's UTF-8 bytes. Notice views use `nv1:` pins qualified
by the writer's module id and draw attested notice data in the existing tool
row and page profiles.

Consumers opt into `tool-result/v1` on the route bind. Understanding held first
replies additionally requires `held-reply/v1`; providers use
`consumer_reads_held_reply_v1` to check both declarations. `ToolResult::held()`
exposes the interim marker: the answer arrives later through `late_results`.
`result::is_person_wait` says whether the held reason means a person must act.

For legacy results, `result::legacy_model_content` selects the decoded model
payload before measuring it. A tool envelope contributes only valid content
parts, never `structuredContent` or other siblings. A legacy adapter that
already selects an `output` string first passes that string instead. Its
choice never depends on size or a failed attempt to decode `content`.
Plain strings and standalone JSON keep their existing
representation. Selection is not negotiation; keep the original reply
separately for programs.
Use `result::legacy_envelope_model_content` when the adapter expects an
envelope: without valid `content` it reports missing or malformed, even for
`{}`. The generic helper retains standalone JSON for adapters that use it.

Consumers that understand non-terminal held-reason updates also declare
`HELD_UPDATE_CAPABILITY` (`held-update/v1`). Readers opt in first: a provider
must not send a `kind: "held"` late entry until the call's bind declared all
three capabilities, and only if the call's first reply was held.
`consumer_reads_held_update_v1` checks the bind declarations. Providers construct
updates with `LateEntry::new_held` and validate before sending; decoding validates
received held updates. `LateEntry::held()` returns the validated `HeldReply`
payload, leaving other kinds' extension members uninterpreted.

A held update is recorded and acked, but is not an answer. Consumers apply reasons
in cursor order, using `result::is_person_wait` on the latest reason: `running`
ends person-wait accounting from the update's `settled_at`. A later `result`,
`not_started` or `expired` ends the call whatever its latest reason was. Consumers
choose their own time budgets. A decoder using the 0.13.2 `LateEntry` shape keeps
the payload and classifies the kind as `Unknown("held")`. That says nothing about
whether its consumer handles a non-terminal entry correctly, which is why providers
must wait for the new declaration rather than relying on open decoding.

A provider lists the presets it serves in `CatalogAnswer.presets`
(`with_presets`), only in the answer to a catalog request without a preset;
`catalog::check_presets` validates the list. A caller sends a preset, on
`tool.catalog` or a tool call, only to a provider whose preset-less answer
lists it (`lists_preset`).

A system-text item's preset is optional (`SystemTextItem.preset` is an
`Option<String>`): without one, the provider answers with its default system
text. Since 0.13.0, `SYSTEM_TEXT_DEFAULT` names the manifest fact
`system-text-default/v1`. Declare it in `capabilities.provides` only when
serving that default. A composer omits a system-text preset only when both
the provider declares this fact (read from `catalog.list`) and the runner
declares `system_text_default`; otherwise it keeps naming the preset.
Crate versions are not evidence of either promise.

Providers can opt into `TOOL_VIEWS_CAPABILITY` (`tool-views/v1`) and serve
`ops::TOOL_VIEWS` using the new `views` types. Views describe immutable,
schema-pinned transcript rows; templates stay opaque. Display writes and the
shared record-schema validators are defined by
[`cortexkit-role-tool-display`](../cortexkit-role-tool-display/README.md).
Providers discover display storage by `tool-display/v1`, independently of the
`app-server/v1` reader capability, and write nothing unless exactly one live
module declares display storage. Display writes never fail the tool call.
