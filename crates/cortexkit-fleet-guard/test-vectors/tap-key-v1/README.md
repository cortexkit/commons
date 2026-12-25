# A second key that signs without asking, version 1

A device's first key (its approval key) asks the person at every signature. It
signs once for a second key, which asks nobody and counts for everyday lasting
permissions only (`docs/push-wire.md`, "A second key that signs without asking"). Both
files come from Callosum's production code.

`cases.json`:

- `statements` has the statement and its two signatures for a P-256 and for an RSA
  first key. `statement_text` is what `params.statement` decodes to: the exact
  bytes that both keys sign. `params.signature` is that of the first key, and
  `params.tap_key_signature` that of the second one, which shows that the device
  has it. `params` goes to `callosum.tap_key_register`
  and `callosum.local_tap_key_register` unchanged, on every computer.
- `paired` has the calls of paired devices. The cases of one `device` run one
  after the other. `phone` is an iPhone; it registers its first key after
  `no_approval_key`. `app` is a desktop app whose first key is an RSA key.
  `android` is a phone whose Android proof is accepted and whose first key was
  registered with certificates, so its second key needs a `chain`, too.
- `no_tap_key_signature` leaves the second key's signature out. In
  `tap_key_signature` (`paired` and `local`) another key made it, as if the
  device knew only the public half of the second key.
- In each `refused_...` case of `android` one thing is wrong with the
  certificates. `refused_asks_the_person` is a key that asks, and
  `refused_asks_nobody_only_in_software` one for which the hardware doesn't
  vouch. `refused_approval_keys_challenge` and `refused_chain_of_a_first_key`
  show that a chain made for a first key doesn't pass. `no_list` is a genuine key
  on a computer whose copy of Google's list of withdrawn keys is older than 7 days, and
  `status_after_the_refusals` shows that the key from `registered` is still there.
- `local` has the calls of the desktop app on this computer. A case with
  `on_the_apps_route: false` comes over a route without the daemon's
  `operator_app: alfonso-desktop` stamp. The first key is registered after
  `no_approval_key`.
- `challenge` is the attestation challenge of the phone's second key, computed
  from `phone_static_key_hex`. It is the same for every computer.

`key-book.json` has the replies of `callosum.fleet_keybook_read` to a guard and to
Approvals, without and with `fleet-guard-tap/v1` in the `capabilities.provides`
of the reader's manifest. The device has replaced its second key once, so
`tap_devices` has one key that counts and one that ended. `fleets` has the same
read in the three situations of `fleet_id`: missing while the vault hasn't
answered yet, `null` in no group, and the id of a group. `computers` has two
more reads on a computer that knows another one, first while the two are paired
and then after they were unpaired. The other computer's row stays, without
`paired`.

Everything is made up. Every P-256 private key is 32 equal bytes, and the RSA key is
test-only material from `crates/fed-module/tests/fixtures/approval-rsa/`, so
nobody may use them for anything else. The certificates are made like those of
[`android-approval-key-v1`](../android-approval-key-v1/): the app is
`io.example.phone`, the chains end in a root that was made for these tests, and a
released Callosum refuses them as `not_hardware`. They aren't valid today, which
doesn't matter for a second key. `registered_at_ms` is a fixed value here. The
order of members and the message of a refusal aren't part of the contract.

The tests that compare these files with production code are:

```sh
cargo test --locked -p fed-module --lib -- tap_key_vectors tap_key_book_vectors
```

To generate new ones outside this folder, set `WRITE_TAP_KEY_VECTORS` and
`WRITE_TAP_KEY_BOOK_VECTORS` to absolute paths. Published files never change; a
change is a new version of this folder. `SHA256SUMS` covers this README and both
files, and `test-vectors/scan-vendored-ids.py` pins all of them.
