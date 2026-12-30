# cortexkit-compaction-view

> [!WARNING]
> **Alpha.** cortexkit-compaction-view is in early development and is not yet released for general use.
> Breaking changes will happen between versions, including changes to its settings,
> stored data and interfaces. Pin an exact version if you depend on it.

The shared view library for the CortexKit compaction contract. A runner and a
compaction provider use the same implementation to compute render plans, apply
views, check provider rules, clean replies, and number tags.

```sh
cargo add cortexkit-compaction-view@0.2
```

The wire types come from
[`cortexkit-role-compaction`](https://crates.io/crates/cortexkit-role-compaction).
The crate ships JSON vectors in `vectors/cases.json`. `PLAN_VERSION` identifies
rendering semantics: supported rendering behavior changes require a version bump.
A regression test pins representative JSON outputs for selected rendering
operations and a sample tag prefix. It is not exhaustive and does not hash final
host requests; retaining historical pins and requiring version bumps are
release-review obligations. Runners requiring replay compatibility must persist
and check the version themselves.

The test vectors (`vectors/cases.json`) cover three rules of reply cleaning. `clean_reply` uses the current
one, plan version 6: copied message numbers go, and a section sign that belongs
to the text ("§ 433 BGB") stays. `clean_reply_for_plan` at 5 gives the rule of
versions 4 and 5, which removed every section sign, and at 3 the one before
that. The older ones exist only to reproduce bytes that were recorded before a
runner adopted a newer version: a resumed run's requests, and offline checks
that rebuild recorded requests. They are never for a new render or a served
read.

The companion
[`cortexkit-compaction-view-wasm`](https://crates.io/crates/cortexkit-compaction-view-wasm)
crate exposes the same implementation to JavaScript runners. On the JavaScript
side reply cleaning stays current-only: a JavaScript runner calls `clean_reply`,
because nothing on that side replays recorded requests. A
JavaScript implementation checked against `vectors/cases.json` implements
`clean_reply` and skips the `clean_reply_for_plan` cases.

Use `render::plan_view(entries, view, rules, floor)` (JSON `plan_view` in
WebAssembly) to check a whole view and honor `new_signed: "strip"`. It drops
invalidated bound parts only in entries strictly after the view's active-path
`built_through` message id. Recheck at every step boundary, because a revert
can remove the anchor. `plan_view_at` selects a supported plan version;
`apply_with_rules` produces neutral rendered messages with the same policy.
The edit-only APIs remain strict and cannot authorize stripping. From plan
version 5, `signed_parts: bound` binds encrypted reasoning too. Encrypted
reasoning remains unbound under `none`, and plan version 4 keeps the earlier
behavior for replay. The final protected tool part always stays.

Pass the session's signed floor (compaction contract rule W3.5) as
`rules::Floor::through(mid)`, or `Floor::none()` when it has none, to
`plan_view`, `plan_view_at`, `apply_with_rules`, `rules::check` and
`rules::invalid_signed_parts` (JSON: an optional `signed_floor` member holding
the `through` message id). Bound parts at or before it are treated as already
absent: never invalid and never one side of a gap. Other edits
before the floor still invalidate bound parts after it, and a floor naming no
message in the entries covers nothing. The floor only decides validity: covered
parts stay in the plan, and removing them from the request is the runner's
strip.
