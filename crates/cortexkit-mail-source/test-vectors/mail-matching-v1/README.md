# Mail matching v1 samples

`cases.json` is an array of cases. Each has a `name`, an `input` with an `operation`,
and an `expected` result. The input and result by operation are:

| Operation | Input | Result |
| --- | --- | --- |
| `address` | `address` is a string to parse. | `{ "key": ..., "spelling": ... }` on success. |
| `subject` | `filter` is a string; `subject` is a decoded string or null. | Whether the filter matches. |
| `rule` | `json` is **raw JSON text**, so duplicate names reach the parser. | The serialized rule as a JSON value. |
| `admit` | `history` is raw JSON text, `recipient` is the assignment address, `recipients` contains parsed To/Cc spellings, and `from` is a single parsed address or null (unusable). `subject` is decoded text or null. `received` is null, or has inclusive `earliest_ms`, `latest_ms`, and `precision` (`millisecond` or `second`). | Whether the history admits the message. |

Any of these operations may report `{ "error": "code" }` instead if parsing
fails. All addresses are invented, and all sample times are safe integers for
JavaScript. Read the history and rule text with a parser that checks for duplicate
JSON names before a map can overwrite them.

Run the recorder and refresh checksums from the workspace root:

```sh
cargo test -p cortexkit-mail-source --all-features record_mail_matching_vectors -- --ignored
(cd crates/cortexkit-mail-source/test-vectors/mail-matching-v1 && shasum -a 256 README.md cases.json > SHA256SUMS)
```

`SHA256SUMS` pins this README and the recorded JSON byte for byte.
