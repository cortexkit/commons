# Sealed history wire samples

All ids and text are made up.

- `describe-member.json` advertises one writer and two readable stores.
- `parts.json` names three contiguous ranges across two stores.
- `parts-grown.json` grows the last saved part and appends a part from the other store.
- `bad-removed.json` removes a saved part (`Removed` at index 2).
- `bad-incarnation.json` changes the last incarnation (`ChangedLastIdentity` at index 2).
- `bad-border-back.json` moves the last ordinal back (`OrdinalWentBack` at index 2).
- `bad-gap.json` skips an ordinal (`New(First)` at index 2).
- `bad-earlier-position.json` mutates a formerly last part (`ChangedEarlierPart` at index 0).
- `bad-tag-back.json` moves the tag checkpoint back (`TagCheckpointWentBack` at index 2).
- `bad-border-mid.json` changes the last mid without advancing its ordinal (`ChangedMidAtSameOrdinal` at index 2).
- `freeze-request.json` asks to freeze for a model whose input limit is known.
- `freeze-draining.json` reports work still running after the freeze took hold.
- `freeze-sealing.json` reports progress before the freeze takes hold.
- `freeze-fits.json` reports a known estimate that fits the requested input limit.
- `freeze-does-not-fit.json` makes no promise that the last request fits the destination.
- `freeze-no-seal.json` reports an idle freeze without sealed history.
- `export-package.jsonl` contains a sealed header and one unsealed entry after its border.
- `export-empty-package.jsonl` contains no entries and repeats the border as its newest message.
- `export-request.json` requests a package containing only the unsealed tail.
- `export-answer.json` describes the exact bytes of `export-package.jsonl`.
- `import-request.json` passes the coordinator's part list and names the exact package bytes.
- `import-answer.json` describes a staged session and the bytes of the compaction sample `move-single.json`.
- `leave-request.json` asks the source session frozen by this move to leave permanently.
- `leave-answer.json` acknowledges leaving or replaying the same leave.
- `release-part-request.json` names the whole part, not a particular frozen position.
- `release-part-answer.json` acknowledges deleting the named part.
- `release-part-replay.json` reports that the part was already gone.
- `read-request.json` opts in to a page that may contain closed rows.
- `history-request.json` opts in to closed rows on a raw history page.
- `history-display-request.json` opts in on display history, where the answer uses the ordinary display form.
- `read-closed.json` serves a closed user row in the common shape.
- `read-at-border.json` ends at the border with a reply finish time and a provider-run call naming its carrier.
- `history-closed.json` serves a raw closed row with a cursor into live history.
- `read-live.json` serves the live row in the runner's usual shape.
- `refusals.json` lists every refusal once, with its exact wire detail when there is one.
- `SHA256SUMS` pins these files and this README by SHA-256.
