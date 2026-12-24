# Facts on the entries of a move package

All ids and text are made up. The rule is `harness_move.entry_facts` in `CONTRACT.md`.

- `package.jsonl` is a whole package. Its entries together carry every member of `facts` once or more. Some members exclude each other or belong to one role, so no single entry can hold all of them.
  - Entry 5 only holds a result. The number in its notice names that result.
  - Entry 6 stores the result with the call. The number in its notice names the tool part.
  - Entry 8 has no `facts`, because `session.read` never listed that message.
  - Entry 3 holds two sends, each in a framed part of its own. Its `joined_sends` names both.
  - Entry 2 also carries `changed_by`, the module that changed the message before it was stored.
  - Entry 4 also carries `live_id`, the id under which the reply was streamed before it was stored.
  - Entry 4 also carries `reply_model` (`sample-provider` / `sample-model`), the model that answered after `model_fallback` replaced `sample-model-large`.
- `refusals.json` holds one fault per case. To build a case's package, write `header` with `entries` and `through` set from the case's entries, then the entries, one per line. A decoder refuses it at `line` with `reason`.
- `SHA256SUMS` pins these files and this README by SHA-256.
