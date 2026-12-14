# Changelog

## 0.3.0

- Add optional `card_id` to `awaited_work.open` and `awaited_work.progress`
  params and to the item they answer, with the same bounds as `key` and an
  `invalid_params` refusal naming `card_id`. An implementer that accepts it
  lists `awaited-work-card/v1` (`AWAITED_WORK_CARD`). Omission keeps the old
  request and reply bytes.
- Mark every closed params struct `#[non_exhaustive]` and add `new`
  constructors (plus `with_*` builders for the optional members), so later
  optional members stay additive. Struct literals outside the crate no longer
  compile.

## 0.2.0

- Add optional `notice_record: {writer, id}` display-record references to
  `awaited_work.finish` and `awaited_work.progress`, including bounds checks,
  wire vectors and the caller-writer refusal rule. Omission preserves the old
  request bytes. The added public fields break struct-literal construction of
  `FinishParams` and `ProgressParams`.

## 0.1.0

- First release: the `awaited-work/v1` operation family (`awaited_work.open`,
  `finish`, `progress`, `cancel`, `sync`, `list`), its item and refusal
  shapes, bounds checks and test vectors.
