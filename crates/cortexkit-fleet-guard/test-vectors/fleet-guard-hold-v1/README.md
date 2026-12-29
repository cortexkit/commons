# Fleet guard hold cases

`cases.json` records how a module uses the first key book, saves a hold and pages through its
recovery inventory. The keys, records and names are only for these cases. No private keys are
needed to play them. See [the fleet guard contract](../../CONTRACT.md#the-hold).

Run each case from an empty state and a fresh carrier book, using the file's fleet as the last
known fleet. The file gives the issuer, computer, time and the module's vocabulary. Each case
starts uncaught up. Play its steps in order, and keep the new state whenever a step gives one.

- `opened` creates a fresh carrier book with the last known fleet and calls `opened` with the
  saved mark, or none at the first start. The random source gives sixteen bytes of `07`.
- `key_book` is the JSON message to pass to `CarrierBook::take` and then call `recheck`. Use the
  resulting `CarrierBook::env` for guard operations. `expected.book` gives the book's hold,
  whether the hold changed, and whether the fleet answer of the first book is still awaited.
- `deliver` is the exact container text. `caught_up` passes the named fleet to the guard with
  position `1`. These cases exercise the guard operation, not the module's question routing.
- `inventory` uses the listed container and byte limits. If `after_previous_page` is true, use
  the last inventory answer's `snapshot` and `next_cursor`; both are absent otherwise. Compare
  the full reply (containers encoded as unpadded base64url), or the refusal's code and class.

For steps, compare the rows, denies, answers, saved state's mark, and the separate
`expected_waiting`. An inventory read changes no state and has no `expected_waiting`.
