# Fleet guard vectors v1

`cases.json` shows what a guard does with signed containers: which answers it reports, and
which rows are in effect afterwards. All keys, ids and names are made up.

At the top stand the guard's own values: its `issuer`, this computer (`machine_id`), the
current fleet, the time, the trusted keys, and the `rules` of a small example module.

**The example module** guards two kinds of rows:

- a `package` subject without a resource. It counts when the package is in `rules.installed`,
  otherwise the module says "not yet" with `package_not_installed`.
- an `ability` subject with a `folder` resource.

Any other row is refused for good with `row_unknown`. Each action has to be in `rules.actions`
with the same definition digest ("not yet", `definition_unknown`) and the same label (for good,
`display_mismatch`).

**A case** begins with an empty state. With `caught_up: true` the guard has caught up with the
fleet before. Then its steps follow each other. A step has one `call`:

| Call | Meaning |
| --- | --- |
| `{"deliver": "…"}` | Deliver this container. The string's UTF-8 bytes are the exact bytes. |
| `"recheck"` | Look at everything again. |
| `{"caught_up": {"fleet_id": …}}` | The carrier says that everything was delivered. |

`now_ms`, `key_book` (whether the keys can be read) and `installed` change the guard's
surroundings from that step on.

`expected` holds either `refused` with its code and class, where nothing changes, or the
`answers` of this step and all `rows` in effect after it. Answers come in the order of their
record ids. No answer is ever taken over in these cases, so each step repeats all of them.

`expected_waiting` stands beside `expected` in each step that isn't refused. It lists the grants
that don't count after this step and still can, sorted by id: `id`, `digest`, the `reason` from
the answer, and `proven`, which is `false` while nobody has checked the signature. The payload of
such a grant is the one in its container. A reader that only checks answers and rows can leave
this member out.
