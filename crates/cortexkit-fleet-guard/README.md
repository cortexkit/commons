# cortexkit-fleet-guard

A guard is a module that enforces permissions which a person signed once for several
computers. This crate is the half that every guard has in common. It checks the signed
records of [`cortexkit-fleet-records`](https://crates.io/crates/cortexkit-fleet-records),
keeps them exactly as they came, answers them, and works out what is allowed on this computer
now. The module says whether it knows the actions, saves the state, asks the person, and acts.

It is only the deciding part: no store, no async, no clock, no network and no randomness.
Every call takes the old state and gives the new one with a list of what to do, so it works
the same for a module with a database and for one with a single JSON file.

[CONTRACT.md](CONTRACT.md) has the rules, every refusal, and the limits.

## The order: call, save, then answer

The module runs one step at a time, always like this:

1. **Call** a step with the saved state.
2. **Save** `state` and `in_effect` together, in one transaction or one file. `None` means that
   there is nothing new to save.
3. If the state's mark has changed, **write it to the mark file** (below).
4. **Only then** send the reply and the `answers`.

If saving fails, throw the step away: the old state still holds, and nothing was promised.

```rust
use cortexkit_fleet_guard::{Env, Grant, Guard, InEffect, Mark, Refusal, Review, Rules, State};

struct ToolShed;

impl Rules for ToolShed {
    const ISSUER: &'static str = "toolshed";

    fn review(&self, grant: &Grant) -> Review {
        for action in grant.payload().rows().iter().flat_map(|row| row.actions()) {
            if action.id != "tool.look" {
                return Review::NotYet("definition_unknown");
            }
            if action.label != "Look at the tool" {
                return Review::Never("display_mismatch");
            }
        }
        Review::Known
    }
}

/// Stands for the module's own store.
struct Store {
    state: State,
    allowed: InEffect,
    mark_file: Option<Mark>,
}

fn deliver(store: &mut Store, container: &[u8], env: &Env<'_>) -> Result<(), Refusal> {
    let step = Guard::new(ToolShed).record_deliver(&store.state, container, env)?;
    if let Some(state) = step.state {
        store.state = state;
    }
    if let Some(in_effect) = step.in_effect {
        store.allowed = in_effect;
    }
    store.mark_file = store.state.mark();
    for answer in step.answers {
        println!("report {}: {:?}", answer.record_id, answer.state);
    }
    Ok(())
}

let mut store = Store {
    state: State::default(),
    allowed: InEffect::default(),
    mark_file: None,
};
let computer = "0000000000000000000000000000000a";
let env = Env::new(Some("fleet-one"), computer, None, 1_800_000_000_000);
let refused = deliver(&mut store, b"{}", &env).unwrap_err();
assert_eq!(refused.code(), "record_undecodable");
```

## When to call what

| When | Call |
| --- | --- |
| The module starts, before anything else | `opened` |
| The carrier delivers a container, asks for the held ones, or says that all were delivered | `record_deliver`, `records_held`, `records_caught_up` |
| An installation, an update, new keys, another fleet, or the time from `next_expiry` | `recheck` |
| A card asks for a permission | `prepare`, then the person approves, and the signed grant is delivered |
| A person takes a permission away | `remove`, and send `removals_to_sign` until `signed` |
| The carrier has taken an answer over | `answered` |
| A device asks for one signed grant, for example to sign the same permission anew | `record` |
| A person wants to see what doesn't count yet, and why | `waiting` |

An answer is repeated in every step until `answered` is called. That's how a carrier that was
stopped gets it later.

`record` and `waiting` only read. Both say with `proven: false` that nobody has checked the
signature yet. **Never show such a grant as something that the person approved, and never offer
to confirm it:** what it says is only the claim of whoever sent it.

`State::default()` is the state of a guard that never ran. Random bytes come from the caller,
as a closure that fills a buffer. Give it a good source: ids must not repeat.

## Restores, and what stays out of backups

A state that comes back from a backup would bring back permissions that were removed since,
and nothing inside it can tell. So a small file lies **beside** the store, `fleet-guard.mark`
(`MARK_FILE`). It holds the state's mark, which changes with everything that takes a permission
away: with each removal, and with a grant that replaces others.

- Write it after each save that changes the mark: first the state, then the file.
- Read it at the start with `Mark::parse` and pass it to `opened`. If it's missing or differs,
  everything from records pauses until the guard has caught up with its fleet.
- **Keep it out of every backup**, also out of a product's own backup and restore. If it came
  back together with the old state, the two would match. `LEFT_OUT_OF_BACKUPS` names it. A
  module lists the names from there wherever it says what a backup leaves out.

A crash between the two writes pauses once without need. That's the safe side.

A paused row still stands in `in_effect`, with `paused: true`. The module decides whether that
means "ask the person" or "no". It must not mean "yes".
