# Fleet guard tap vectors v1

`cases.json` shows what a guard does with a permission that a person gave with a tap: with a grant
that a device signed with its second key, the one that signs without checking the person. All
keys, ids and names are made up. Grants and removals without taps have cases of their own in
`../fleet-guard-v1`, denies and lifts in `../fleet-guard-deny-v1`.

At the top stand the guard's own values: its `issuer`, this computer (`machine_id`), the
current fleet, the time, the trusted keys, and the `rules` of a small example module. Among the
keys, `devices` are the first keys, which sign only after the person was checked, and
`tap_devices` the second ones. The two keys here belong to the same device.

**The example module** guards two kinds of rows:

- a `package` subject without a resource. It counts when the package is in `rules.installed`,
  otherwise the module says "not yet" with `package_not_installed`.
- an `ability` subject with a `folder` resource.

Any other row is refused for good with `row_unknown`. Each action has to be in `rules.actions`
with the same definition digest ("not yet", `definition_unknown`) and the same label (for good,
`display_mismatch`).

**Which permissions are everyday** is defined by `everyday` of `cingulate-grant`, not here. In
these cases an agent's row with a package is everyday, and one with a folder isn't. A grant is
everyday only if all its rows are.

**A case** begins with an empty state. With `caught_up: true` the guard has caught up with the
fleet before. Then its steps follow each other. A step has one `call`:

| Call | Meaning |
| --- | --- |
| `{"deliver": "…"}` | Deliver this container. The string's UTF-8 bytes are the exact bytes. |
| `"recheck"` | Look at everything again. |

These members change the guard's surroundings from that step on:

- `tap`: the computer's setting. `allowed`: a tap is enough for an everyday permission.
  `needs_check`: the person has to be checked. `unknown`: the setting can't be read. Each case
  begins with `unknown`.
- `now_ms`: the time.
- `key_book`: whether the keys can be read.
- `installed`: the packages that the example module has.
- `removed`: the fingerprint of a key, and the time at which the key book says that it was
  removed. The key stays in the book.

`expected` holds what is true after the step:

| Member | Meaning |
| --- | --- |
| `answers` | The answers of this step, in the order of their record ids. No answer is ever taken over in these cases, so each step repeats all of them. |
| `rows` | Everything that is allowed. |
| `held` | The exact text of each container that `records_held` hands back, all in one page. It shows which container of a grant is kept: once a first key's signature is proven, only that one, and until then also those beside a tapped one that nobody could check yet. After the delivery time a grant isn't handed back any more. |

`expected_waiting` stands beside `expected` in each step. It lists the grants that don't count
after this step and still can, sorted by id: `id`, `digest`, the `reason` from the answer, and
`proven`, which is `false` while nobody has checked the signature. A person may be asked to
confirm a grant only if its reason is `needs_check`.
