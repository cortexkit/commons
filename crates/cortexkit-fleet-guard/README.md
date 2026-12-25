# cortexkit-fleet-guard

A guard is a module that enforces permissions which a person signed once for several
computers. This crate is the half that every guard has in common. It checks the signed
records of [`cortexkit-fleet-records`](https://crates.io/crates/cortexkit-fleet-records),
keeps them exactly as they came, answers them, and works out what is allowed and what is denied
on this computer now. The module says whether it knows the actions, saves the state, asks the person, and acts.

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
use cortexkit_fleet_guard::{
    CarrierBook, Env, Grant, Guard, InEffect, Mark, Refusal, Review, Rules, State,
};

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

// Connected Devices says which keys to trust and which fleet this computer belongs to.
let mut book = CarrierBook::new(None); // Later the fleet that the module stored.
let message = br#"{
    "box_id": "0000000000000000000000000000000a",
    "fleet_id": "fleet-one",
    "devices": [],
    "computers": []
}"#;
let taken = book.take(message).unwrap();
assert!(taken.changed()); // So store `book.fleet_id()` and call `recheck`.

let computer = "0000000000000000000000000000000a";
let env = book.env(computer, 1_800_000_000_000);
let refused = deliver(&mut store, b"{}", &env).unwrap_err();
assert_eq!(refused.code(), "record_undecodable");
```

## When to call what

| When | Call |
| --- | --- |
| The module starts, before anything else | `opened` |
| The module has started, and whenever the watch has ended | Open the watch `callosum.fleet_keybook_watch` of Connected Devices. It tells the module when its computer leaves the fleet. |
| The watch sends a message | `CarrierBook::take`, and `recheck` at once if something changed |
| The watch has ended | `CarrierBook::lost` |
| The carrier delivers a container, asks for the held ones, or says that all were delivered | `record_deliver`, `records_held`, `records_caught_up` |
| An installation, an update, new keys, another fleet, another setting for taps, or the time from `next_expiry` | `recheck` |
| A card asks for a permission | `prepare`, then the person approves, and the signed grant is delivered |
| An agent wants to do something | `InEffect::denied` first, for every target, and only then the permissions |
| A person takes a permission away | `remove`, and send `records_to_sign` until `signed` |
| A person says "Don't allow" | `forbid`, and send `records_to_sign` until `signed` |
| The carrier has taken an answer over | `answered` |
| A device asks for one signed grant or deny, for example to sign the same permission anew | `record` |
| A person wants to see what doesn't count yet, and why | `waiting` |

**Make the `Env` of every step with `CarrierBook::env`,** which gives the keys and the fleet of the
same message. A module that takes only the keys from Connected Devices doesn't notice that its
computer was removed from the account, and the shared permissions go on counting there. If
`take` names rows in `unread`, say in the module's health that a device can't be checked and that the
module needs a newer version.

An answer is repeated in every step until `answered` is called. That's how a carrier that was
stopped gets it later.

`record` and `waiting` only read. Both say with `proven: false` that nobody has checked the
signature yet. **Never show such a grant as something that the person approved, and never offer
to confirm it:** what it says is only the claim of whoever sent it. The same goes for a deny.

`State::default()` is the state of a guard that never ran. Random bytes come from the caller,
as a closure that fills a buffer. Give it a good source: ids must not repeat.

## Permissions given with a tap

A device can have two keys. The first signs only after the person was checked, the second after a
tap. A grant with the second key's signature counts only if the permission is an everyday one,
which `cingulate_grant::everyday` decides, and if this computer takes a tap. That's the person's
own setting on the computer, so read it for each step:

```rust
use cortexkit_fleet_guard::{CarrierBook, Tap};

let book = CarrierBook::new(Some("fleet-one".into()));
let computer = "0000000000000000000000000000000a";
let mut env = book.env(computer, 1_800_000_000_000);
assert_eq!(env.tap, Tap::Unknown); // Without the next line no tapped grant ever counts.
env.tap = Tap::Allowed;
```

- `Allowed`: a tap is enough for an everyday permission. `NeedsCheck`: such a grant waits with the
  reason `needs_check`. `Unknown`: the setting can't be read, and it waits as `guard_unavailable`.
- Call `recheck` when the setting changes. What waited can count then, also after its delivery
  time. A stricter setting takes nothing away that counts already.
- **Offer the person to confirm a waiting grant only if its reason is `needs_check`.** The guard
  says so only for an everyday permission. Otherwise somebody with nothing but the second key could
  put any permission in front of the person.
- `CarrierBook` takes the second keys from `tap_devices`. In a message without that list no second
  key is known, and then a tapped grant waits as `signer_unknown`.

## "Don't allow"

A person can say "Don't allow" once, and it counts on all of their computers. Such a **deny** is
a signed record like a permission, and it arrives the same way. `InEffect` holds every deny that
counts now, and `denied` tells whether one of them stands against a request.

**Ask it before anything else, once for every target of the request.** A deny wins over every
permission: over one from a record, over one that your module keeps for itself, and over what a
person has just allowed once. If one target is denied, refuse the whole request, and don't show a
card for it. A module that never asks doesn't notice a shared "Don't allow" at all.

```rust
use cortexkit_fleet_guard::cingulate_grant::{
    AccessRequest, DenyHolder, DenyRowInput, DenySubject, RequestedResource, RequestedSubject,
    Resource, ResourceKind, SubjectKind,
};
use cortexkit_fleet_guard::{
    CarrierBook, Forbid, Grant, Guard, InEffect, Refusal, Review, Rules, Scope, State,
};

struct Mailbox;

impl Rules for Mailbox {
    const ISSUER: &'static str = "mailbox";

    fn review(&self, _: &Grant) -> Review {
        Review::Known
    }
}

/// Whether an agent may send this email. `allowed` stands for the module's look at `rows`, at
/// its own permissions, and for a card.
fn may_send(in_effect: &InEffect, to: &[&str], allowed: impl Fn(&str) -> bool) -> bool {
    let denied = to.iter().any(|key| {
        let request = AccessRequest {
            agent_id: "agent_example",
            project_root: Some("/work"),
            subject: RequestedSubject { kind: SubjectKind::Ability, id: "mail" },
            resource: Some(RequestedResource { kind: ResourceKind::Email, key }),
            action_id: "mail.send",
        };
        in_effect.denied(&request).is_some()
    });
    !denied && to.iter().all(|key| allowed(key))
}

# fn main() -> Result<(), Refusal> {
// A person says: no agent may send email to anyone at example.com.
let no = Forbid {
    rows: vec![DenyRowInput {
        holder: DenyHolder::EveryAgent,
        subject: DenySubject { kind: SubjectKind::Ability, id: "mail".into() },
        resource: Some(Resource {
            kind: ResourceKind::Email,
            key: "domain:example.com".into(),
            label: "anyone at example.com".into(),
        }),
        actions: None,
    }],
    scope: Scope::Fleet,
};
let book = CarrierBook::new(Some("fleet-one".into()));
let computer = "0000000000000000000000000000000a";
let env = book.env(computer, 1_800_000_000_000);
let mut random = |bytes: &mut [u8]| bytes.fill(7); // A real module draws them.
let step = Guard::new(Mailbox).forbid(&State::default(), no, &env, &mut random)?;
let in_effect = step.in_effect.unwrap_or_default();

let anyone = |_: &str| true;
assert!(may_send(&in_effect, &["exact:ben@example.org"], anyone));
assert!(!may_send(&in_effect, &["exact:ben@example.org", "exact:anna@example.com"], anyone));
# Ok(())
# }
```

- **It counts while the guard is paused, too.** A pause stops permissions, never a no.
- **Only a lift ends it.** A person signs the lift on a device, and it arrives like any other
  record. It ends a deny whole. So use one `forbid` for each choice that a person could want back
  by itself.
- **A deny that your version can't read** stays in the state until a later version reads it.
  Until then it forbids nothing here. `unread_denies` names it: say so in your module's health,
  for example "One 'Don't allow' needs a newer version."

## Restores, and what stays out of backups

A state that comes back from a backup would bring back permissions that were removed since, and
lack the denies that came since, and nothing inside it can tell. So a small file lies **beside** the store, `fleet-guard.mark`
(`MARK_FILE`). It holds the state's mark, which changes with everything that takes a permission
away: with each removal, each deny, and with a grant that replaces others. It changes with each
lift, too, and with a removal, deny or lift whose signature couldn't be checked yet.

- Write it after each save that changes the mark: first the state, then the file.
- Read it at the start with `Mark::parse` and pass it to `opened`. If it's missing or differs,
  everything from records pauses until the guard has caught up with its fleet.
- **Keep it out of every backup**, also out of a product's own backup and restore. If it came
  back together with the old state, the two would match. `LEFT_OUT_OF_BACKUPS` names it. A
  module lists the names from there wherever it says what a backup leaves out.

A crash between the two writes pauses once without need. That's the safe side.

A paused row still stands in `in_effect`, with `paused: true`. The module decides whether that
means "ask the person" or "no". It must not mean "yes".
