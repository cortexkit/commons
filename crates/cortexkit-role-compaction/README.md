# cortexkit-role-compaction

> [!WARNING]
> **Alpha.** cortexkit-role-compaction is in early development and is not yet released for general use.
> Breaking changes will happen between versions, including changes to its settings,
> stored data and interfaces. Pin an exact version if you depend on it.

Public wire types for **compaction-provider/v2**, served by a compaction
provider, and **compaction-runner/v1**, served by a runner. Providers, runners,
and view libraries share this contract without depending on an implementation.

```toml
[dependencies]
cortexkit-role-compaction = "0.4.3"
```

`Delivered` adds optional `send_id`, ordered `forms` and ride-text `tokens`
without changing older omitted-field bytes. Counts follow the existing
tokenizer-family rules and remain outside checksums. Shared ride rendering
is available through `cortexkit_role_compaction::rides`; views suppress rides
when replacing output unless they explicitly choose `delivered` (CONTRACT W6).
Runners opt into checksummed view anchors through
Setup's `view_anchor`; without it providers preserve the pre-anchor view shape.

`Entry.host_parts` identifies host-written user or assistant parts by stable id,
separately from stored text and checksums. Capture `provides_host_parts` from the
provider's catalog at Setup and pass it to `Entry::with_host_parts`; only a
provider declaring `compaction-host-parts/v1` receives the facts. Host text is
neither the person's prompt nor the model's words, and a host-only entry is not
a user turn or summary boundary.

`Part.omitted` marks a stored part the host never sends to the model. Capture
`provides_omitted_parts` at Setup and send the fact only to a provider declaring
`compaction-omitted-parts/v1`. The [born-omitted example](test-vectors/compaction-v2/omitted-parts-born.json)
shows skipped numbers and a trailing all-omitted reply that leaves the previous
visible entry protected. The [settlement notice](test-vectors/compaction-v2/notice-omitted-settlement.json)
shows a host that otherwise sends ordinary entry updates resending entries
after an omitted settlement, and the [refusal](test-vectors/compaction-v2/view-omitted-part-refused.json)
shows what happens when a view names an omitted part.

See [CONTRACT.md](CONTRACT.md) for the protocol rules and
[`test-vectors/compaction-v2`](test-vectors/compaction-v2) for wire examples.
The earlier `compaction-provider/v1` protocol remains in
`cortexkit-role-compaction-provider` during migration.
