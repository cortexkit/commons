# Fleet guard deny vectors v1

`cases.json` shows what a guard does with a shared "Don't allow": with signed denies, with the
lifts that end them, and with a deny that a person says on this computer. All keys, ids and names
are made up. Grants and removals without denies have cases of their own in `../fleet-guard-v1`.

At the top stand the guard's own values: its `issuer`, this computer (`machine_id`), the
current fleet, the time, the trusted keys, and the `rules` of a small example module.

**The example module** guards two kinds of rows:

- a `package` subject without a resource. It counts when the package is in `rules.installed`,
  otherwise the module says "not yet" with `package_not_installed`.
- an `ability` subject with a `folder` resource.

Any other row is refused for good with `row_unknown`. Each action has to be in `rules.actions`
with the same definition digest ("not yet", `definition_unknown`) and the same label (for good,
`display_mismatch`). A deny isn't asked about: the module has no say in it.

**`requests`** are things that an agent is about to do, each with a name. After every step the
guard is asked whether a deny stands against them. How a deny is compared with a request is
defined by `cingulate-grant`, not here.

**A case** begins with an empty state. With `caught_up: true` the guard has caught up with the
fleet before. Then its steps follow each other. A step has one `call`:

| Call | Meaning |
| --- | --- |
| `{"deliver": "…"}` | Deliver this container. The string's UTF-8 bytes are the exact bytes. |
| `"recheck"` | Look at everything again. |
| `{"caught_up": {"fleet_id": …}}` | The carrier says that everything was delivered. |
| `{"forbid": {"rows": …, "scope": …, "random_hex": …}}` | A person says "Don't allow" here. The rows have the form of the payload, `scope` is `fleet` or `this_computer`, and the random source gives these 16 bytes for the id. |

These members change the guard's surroundings from that step on:

- `now_ms`: the time.
- `key_book`: whether the keys can be read.
- `installed`: the packages that the example module has.
- `removed`: the fingerprint of a device, and the time at which the key book says that the
  device was removed. Its key stays in the book.

`expected` holds either `refused` with its code and class, where nothing changes, or what holds
after the step:

| Member | Meaning |
| --- | --- |
| `answers` | The answers of this step, in the order of their record ids. No answer is ever taken over in these cases, so each step repeats all of them. |
| `rows` | Everything that is allowed. A deny leaves it alone, so a row can stand here while a deny forbids the same. |
| `denies` | Every deny in force, sorted by id, with the digest of its record and its payload. |
| `unread_denies` | The ids of the denies that would be in force, but that this version can't read. |
| `denied` | For each of the `requests` the id of the deny that decides, or `null` when none stands against it. |
| `to_sign` | The own records that nobody has signed yet: `kind`, `id`, and the exact text of `record` and `payload`. |

`expected_waiting` stands beside `expected` in each step that isn't refused. It lists the grants
that don't count after this step and still can. Denies and lifts are never in it.
