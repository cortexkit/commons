# `gemini-steps` tool-result pictures

Constructed samples for `functionResponse.parts` on a `gemini-steps` `tool` step
(CONTRACT.md §4.4 of `cortexkit-role-llm-runner`) and its display projection (§4.7). Names, ids and texts are
invented, not captured from a session. The two pictures are tiny valid files: a
68-byte 1x1 PNG (`image/png`) and a 42-byte 1x1 GIF89a (`image/gif`).

Only a runner declaring `tool_media_refs` serves `functionResponse.parts`. The
`parts` array is never empty and holds only `{inlineData: ...}` elements; the
containing `functionResponse` stays one top-level part, so `part_digests` has one
row per top-level part and `digest` and `part_digests` cover the media bytes and
match between inline and `media_refs` reads.

| File | What it holds | Checked |
| --- | --- | --- |
| `two-pictures-inline.json` | Inline `session.read` entry (`ReadMessage`) of a `tool` step whose `functionResponse` has `response.output` and two `inlineData` pictures, PNG then GIF | Decodes with `ReadMessage`; `digest` and `part_digests` match the stored body and `check_descriptor_rows("gemini-steps")` accepts one part row |
| `two-pictures-media-refs.json` | The same step read with `media: "media_refs"`: each `functionResponse.parts` element is `{inlineData: <media_ref>}` without `part` | Same `digest`, `part_digests` and envelope as the inline read; `check_descriptor_rows("gemini-steps")` accepts it |
| `two-pictures-display.json` | Display row (`DisplayRow`) of the step in either read | Equals `display::project("gemini-steps", ...)` of both bodies: one `tool_result` with unchanged `content`, `files` holding both `media` refs in stored order (`image/png` then `image/gif`), `mime` on each file and no `part` on nested files or refs |
| `error-with-picture.json` | Inline `session.read` entry of a `tool` step whose `functionResponse` has `response.error` and one PNG in `parts` | Decodes; its row keeps `content` as the error text, sets `is_error: true`, and carries the PNG in `files` |
| `without-parts.json` | Inline `session.read` entry of a `tool` step whose `functionResponse` has `response.output` and no `parts` member | Decodes; its row is exactly the row served before `parts` existed, with `files` and `unprojected` absent |

`SHA256SUMS` pins `README.md` and the five JSON files in the order listed here,
and `llm-runner-v1/SHA256SUMS` with `src/vectors.rs::FILES` lists the same files
in the same order. `tests/gemini_tool_media.rs` checks the checksums and the
read, descriptor and display rules above.
