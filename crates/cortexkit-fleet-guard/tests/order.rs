//! The same records give the same permissions, denies and answers, however they arrive.

mod common;

use std::collections::BTreeSet;

use common::*;
use cortexkit_fleet_guard::{
    cortexkit_fleet_records::{
        effective, Computers, GrantFacts, LiftedDeny, Record, RemovalFacts, Revoke, RowFacts,
    },
    Cancel, DenyInForce, Mark, Tap,
};

#[derive(Clone)]
enum Event {
    Deliver(Vec<u8>),
    /// Delivers a container that is refused once the keys are there.
    Offer(Vec<u8>),
    /// From now on this is the key book. The module tells the guard with a recheck.
    Keys(Book),
    /// Delivers a container while the key book is away for a moment.
    WithoutKeys(Vec<u8>),
    /// The person changes the setting for permissions given with a tap.
    Tap(Tap),
    /// From now on it's this time. The module's timer calls recheck.
    Time(u64),
    Recheck,
    Restart,
}

/// Everything that must not depend on the order. The order of arrival itself is kept on
/// purpose, for `records_held`, so the containers are compared as a set.
type End = (
    Vec<String>,
    Vec<Told>,
    BTreeSet<Vec<u8>>,
    Option<Mark>,
    Denied,
);

/// The denies in force, and the numbers of the unread ones.
type Denied = (Vec<DenyInForce>, Vec<u64>);

struct Orders {
    events: Vec<(Event, usize)>,
    expected: Option<End>,
    seen: usize,
}

impl Orders {
    /// Tries every order of the events, sharing the steps that several orders begin with.
    fn run(&mut self, module: &Module) {
        if self.events.iter().all(|(_, left)| *left == 0) {
            let end = (
                module.allowed(),
                module.all_answers(),
                module.held().into_iter().collect(),
                module.state.mark(),
                (module.in_effect.denies.clone(), module.unread()),
            );
            let expected = self.expected.get_or_insert_with(|| end.clone());
            assert_eq!(*expected, end);
            self.seen += 1;
            return;
        }
        for index in 0..self.events.len() {
            if self.events[index].1 == 0 {
                continue;
            }
            self.events[index].1 -= 1;
            let mut next = module.clone();
            match self.events[index].0.clone() {
                Event::Deliver(container) => {
                    next.deliver(&container);
                }
                Event::Offer(container) => {
                    let step = next
                        .guard
                        .record_deliver(&next.state, &container, &next.env());
                    match step {
                        Ok(step) => drop(next.save(step)),
                        Err(refusal) => assert_eq!(refusal.code(), "signature_invalid"),
                    }
                }
                Event::Keys(book) => {
                    next.keys = Some(book);
                    next.recheck();
                }
                Event::WithoutKeys(container) => {
                    let keys = next.keys.take();
                    next.deliver(&container);
                    next.keys = keys;
                    next.recheck();
                }
                Event::Tap(tap) => {
                    next.set_tap(tap);
                }
                Event::Time(now) => {
                    next.now = now;
                    next.recheck();
                }
                Event::Recheck => {
                    next.recheck();
                }
                Event::Restart => {
                    next.restart();
                }
            }
            self.run(&next);
            self.events[index].1 += 1;
        }
    }
}

/// Each record arrives twice, and each other event happens once.
fn every_order(module: &Module, records: &[Vec<u8>], more: &[Event]) -> (usize, End) {
    let twice = records
        .iter()
        .map(|record| (Event::Deliver(record.clone()), 2));
    let once = more.iter().map(|event| (event.clone(), 1));
    every_order_of(module, twice.chain(once).collect())
}

fn every_order_of(module: &Module, events: Vec<(Event, usize)>) -> (usize, End) {
    let mut orders = Orders {
        events,
        expected: None,
        seen: 0,
    };
    orders.run(module);
    (orders.seen, orders.expected.unwrap())
}

fn old_and_new() -> [Vec<u8>; 2] {
    [
        GrantSpec::new(1, vec![tools(HAMMER, &["tool.look", "tool.use"])]).sign(),
        GrantSpec::new(2, vec![tools(HAMMER, &["tool.look"]), folder("/work")])
            .replacing(&[1])
            .sign(),
    ]
}

#[test]
fn a_grant_its_replacement_and_a_removal_in_every_order_with_restart_and_recheck() {
    let [old, new] = old_and_new();
    // The removal names the old grant, was made after both, and so takes the new one, too.
    let gone = removal(3, vec![whole_grant(1)], NOW);
    let (seen, end) = every_order(
        &Module::new(),
        &[old, new, gone],
        &[Event::Recheck, Event::Restart],
    );
    assert_eq!(seen, 5_040);
    assert_eq!(end.0, [""; 0]);
    assert_eq!(
        end.1,
        [
            told(1, "superseded by 2"),
            told(2, "removed"),
            told(3, "applied")
        ]
    );
}

#[test]
fn other_removals_in_every_order() {
    let [old, new] = old_and_new();
    let folder_row = "agent:agent_example|ability:folders|folder:/work folder.open";
    let hammer_row = "agent:agent_example|package:@example/hammer|* tool.look";
    let one_action = Cancel::Subject {
        subject: format!("package:{HAMMER}"),
        row_key: Some(row_key(HAMMER)),
        action_id: Some("tool.look".into()),
    };
    let cases: [(Vec<u8>, &[&str], &str); 4] = [
        // The replacement goes, and what it replaced stays gone.
        (removal(3, vec![whole_grant(2)], 5), &[], "removed"),
        // Older than the new grant: whoever approved that one had seen the removal.
        (
            removal(3, vec![whole_grant(1)], NOW - 999),
            &[folder_row, hammer_row],
            "applied",
        ),
        (
            removal(3, vec![whole_subject(HAMMER)], NOW),
            &[folder_row],
            "applied",
        ),
        (removal(3, vec![one_action], NOW), &[folder_row], "applied"),
    ];
    for (gone, allowed, answer) in cases {
        let (seen, end) = every_order(&Module::new(), &[old.clone(), new.clone(), gone], &[]);
        assert_eq!(seen, 90);
        assert_eq!(end.0, allowed);
        assert_eq!(
            end.1,
            [
                told(1, "superseded by 2"),
                told(2, answer),
                told(3, "applied")
            ]
        );
    }
}

#[test]
fn records_that_do_not_count_in_every_order() {
    let [old, new] = old_and_new();
    let mut late = GrantSpec::new(3, vec![folder("/late")]).replacing(&[1]);
    late.deliver_until_ms = NOW - 1;
    late.issued_at_ms = NOW - 2;
    let records = [old, new, late.sign()];

    let mut without_keys = Module::new();
    without_keys.keys = None;
    let (_, end) = every_order(&without_keys, &records, &[Event::Restart]);
    assert_eq!(end.0, [""; 0]);

    let mut without_packages = Module::new();
    without_packages.guard = cortexkit_fleet_guard::Guard::new(ToolShed {
        installed: Vec::new(),
        ..ToolShed::new()
    });
    let (_, end) = every_order(&without_packages, &records, &[Event::Restart]);
    assert_eq!(
        end.1,
        [
            told(1, "refused: package_not_installed"),
            told(2, "refused: package_not_installed"),
            told(3, "refused: window_ended")
        ]
    );
}

fn deny_hammer(number: u64) -> DenySpec {
    DenySpec::new(number, vec![no_tools(HAMMER, Some(&["tool.use"]))])
}

/// The numbers of the denies in force, and of the unread ones.
fn denied(end: &End) -> (Vec<u64>, Vec<u64>) {
    let (denies, unread) = &end.4;
    let denies = denies.iter().map(|deny| number(&deny.id)).collect();
    (denies, unread.clone())
}

#[test]
fn all_four_kinds_in_every_order() {
    let [old, new] = old_and_new();
    let (lifted, stays) = (deny_hammer(3), deny_hammer(4));
    let records = [
        old,
        new,
        lifted.sign(),
        stays.sign_here(),
        lift(5, &[&lifted], NOW),
        removal(6, vec![whole_grant(2)], NOW),
    ];
    let once = records.map(|record| (Event::Deliver(record), 1));
    let (seen, end) = every_order_of(&Module::new(), once.to_vec());
    assert_eq!(seen, 720);
    assert_eq!(denied(&end), (vec![4], vec![]));
    assert_eq!(
        end.1,
        [
            told(1, "superseded by 2"),
            told(2, "removed"),
            told(3, "removed"),
            told(4, "applied"),
            told(5, "applied"),
            told(6, "applied"),
        ]
    );
}

#[test]
fn denies_and_their_lift_in_every_order_with_restart_and_recheck() {
    let (read, unread) = (deny_hammer(1), DenySpec::unread(2));
    // Another unread one that nobody lifts, and a lift that waits for a deny that never comes.
    let records = [read.sign(), unread.sign(), lift(3, &[&read, &unread], NOW)];
    let more = [
        Event::Recheck,
        Event::Restart,
        Event::Deliver(DenySpec::unread(4).sign()),
    ];
    let (_, end) = every_order(&Module::new(), &records[1..], &more);
    assert_eq!(denied(&end), (vec![], vec![4]));
    assert_eq!(
        end.1,
        [
            told(2, "removed"),
            told(3, "waiting: deny_unknown"),
            told(4, "waiting: guard_unavailable"),
        ]
    );
    let (seen, end) = every_order(&Module::new(), &records, &more[..1]);
    assert_eq!(seen, 630);
    assert_eq!(denied(&end), (vec![], vec![]));
    assert!(end.1.iter().all(|told| told.0 < 3 || told.1 == "applied"));
}

#[test]
fn keys_that_come_late_and_forged_copies_in_every_order() {
    // The deny is from this computer and the lift from a phone that is registered late.
    let (lifted, stays) = (deny_hammer(1), deny_hammer(2));
    let lift = by_device(
        &lift_record(3, vec![lifted.named()], NOW),
        &lost_phone(),
        None,
    );
    let mut complete = Book::new();
    complete.register(&lost_phone());
    let once = |event| (event, 1);
    let events = vec![
        once(Event::Deliver(lifted.sign_here())),
        once(Event::Offer(forged(&lift))),
        once(Event::Deliver(lift)),
        once(Event::Offer(forged(&stays.sign()))),
        once(Event::Deliver(stays.sign())),
        once(Event::Keys(complete)),
    ];
    let mut module = Module::new();
    let mut ends = Vec::new();
    // Either there's no key book at all, or one that knows nobody.
    for keys in [None, Some(Book::default())] {
        module.keys = keys;
        let (seen, end) = every_order_of(&module, events.clone());
        assert_eq!(seen, 720);
        assert_eq!(denied(&end), (vec![2], vec![]));
        assert_eq!(end.2.len(), 3);
        ends.push(end);
    }
    assert_eq!(ends[0], ends[1]);
}

#[test]
fn an_own_deny_its_container_and_its_lift_in_every_order() {
    let mut module = Module::new();
    let (_, lifted) = module.forbid(vec![no_tools(HAMMER, None)]);
    let (_, stays) = module.forbid(vec![no_tools(SAW, None)]);
    let to_sign = module.to_sign();
    let digest = Record::decode(&to_sign[0].record)
        .unwrap()
        .canonical_digest()
        .unwrap();
    let named = LiftedDeny {
        deny_id: lifted.clone(),
        deny_digest: digest,
    };
    let lift = by_device(&lift_record(1, vec![named], NOW), &phone(), None);
    let [first, second] = [&to_sign[0], &to_sign[1]].map(by_computer);
    module.keys = None;
    let events = [
        Event::Deliver(first),
        Event::Deliver(second.clone()),
        Event::Offer(forged(&second)),
        Event::Deliver(lift),
        Event::Keys(Book::new()),
        Event::Restart,
    ];
    let (seen, end) = every_order_of(&module, events.map(|event| (event, 1)).to_vec());
    assert_eq!(seen, 720);
    assert_eq!(denied(&end), (vec![number(&stays)], vec![]));
    assert_eq!(
        end.1,
        [
            told(1, "applied"),
            told(number(&lifted), "removed"),
            told(number(&stays), "applied"),
        ]
    );
}

#[test]
fn a_lift_whose_device_turns_out_to_be_removed_in_every_order() {
    let deny = deny_hammer(1);
    let mut module = Module::new();
    module.lose_phone(NOW);
    let removed = module.keys.clone().unwrap();
    // This one was signed before the removal, so it goes on.
    let earlier = DenySpec::new(2, vec![no_tools(SAW, None)]);
    let records = [
        deny.sign_here(),
        lift(3, &[&deny], NOW),
        earlier.sign_here(),
        lift(4, &[&earlier], NOW - 1),
    ];
    let mut events: Vec<_> = records.map(|record| (Event::Deliver(record), 1)).to_vec();
    events.push((Event::Keys(removed), 1));
    events.push((Event::Restart, 1));
    let (seen, end) = every_order_of(&Module::new(), events);
    assert_eq!(seen, 720);
    assert_eq!(denied(&end), (vec![1], vec![]));
    assert_eq!(
        end.1,
        [
            told(1, "applied"),
            told(2, "removed"),
            told(3, "waiting: signer_unknown"),
            told(4, "applied"),
        ]
    );
}

#[test]
fn records_that_are_dated_ahead_in_every_order_and_while_their_time_comes() {
    let look = |number| GrantSpec::new(number, vec![tools(HAMMER, &["tool.look"])]);
    let date = NOW + 600_000;
    // The new grant is signed at the right time, and even so before the date of the removal.
    let (old, new) = (look(1), look(2).replacing(&[1]));
    let deny = deny_hammer(4).dated(date);
    let records = [
        old.sign(),
        new.sign(),
        removal(3, vec![whole_grant(1)], date),
        deny.sign(),
        lift(5, &[&deny], date),
    ];
    for (now, denies, answers) in [
        (NOW, vec![4], ["applied", "refused: issued_in_future"]),
        (date - 300_000, vec![], ["removed", "applied"]),
    ] {
        let mut module = Module::new();
        module.now = now;
        let mut events: Vec<_> = records.clone().map(|r| (Event::Deliver(r), 1)).to_vec();
        events.push((Event::Restart, 1));
        let (seen, end) = every_order_of(&module, events);
        assert_eq!(seen, 720);
        assert_eq!(end.0, [""; 0]);
        assert_eq!(denied(&end), (denies, vec![]));
        assert_eq!(
            end.1,
            [
                told(1, "superseded by 2"),
                told(2, "removed"),
                told(3, "applied"),
                told(4, answers[0]),
                told(5, answers[1]),
            ]
        );
    }

    // The time comes at some point between the deliveries.
    let mut events: Vec<_> = records.map(|r| (Event::Deliver(r), 1)).to_vec();
    events.push((Event::Time(date - 300_000), 1));
    let (_, end) = every_order_of(&Module::new(), events);
    assert_eq!(end.0, [""; 0]);
    assert_eq!(denied(&end), (vec![], vec![]));
}

#[test]
fn tapped_grants_their_removal_and_a_change_of_the_setting_in_every_order() {
    let old = GrantSpec::new(1, vec![tools(HAMMER, &["tool.look", "tool.use"])]).tap();
    let new = GrantSpec::new(
        2,
        vec![tools(HAMMER, &["tool.look"]), tools(SAW, &["tool.use"])],
    )
    .replacing(&[1])
    .tap();
    // Not everyday, so it never counts and never takes the place of the new one.
    let other = GrantSpec::new(3, vec![folder("/work")])
        .replacing(&[2])
        .tap();
    let gone = removal(4, vec![whole_subject(HAMMER)], NOW);
    for before in [Tap::Unknown, Tap::NeedsCheck, Tap::Allowed] {
        let mut module = Module::new();
        module.tap = before;
        let events = [
            (Event::Deliver(old.clone()), 1),
            (Event::Deliver(new.clone()), 1),
            (Event::Deliver(other.clone()), 1),
            (Event::Deliver(gone.clone()), 1),
            (Event::Tap(Tap::Allowed), 1),
            (Event::Restart, 1),
        ];
        let (seen, end) = every_order_of(&module, events.to_vec());
        assert_eq!(seen, 720);
        assert_eq!(end.0, [format!("{} tool.use", row_key(SAW))]);
        assert_eq!(
            end.1,
            [
                told(1, "superseded by 2"),
                told(2, "applied"),
                told(3, "waiting: guard_unavailable"),
                told(4, "applied"),
            ]
        );
    }
}

#[test]
fn one_grant_signed_with_both_keys_in_every_order() {
    let grant = GrantSpec::new(2, vec![tools(HAMMER, &["tool.look"])]).replacing(&[1]);
    let (tapped, checked) = (grant.tap(), grant.sign());
    let once = |event| (event, 1);
    let events = vec![
        once(Event::Deliver(tapped.clone())),
        once(Event::Offer(forged(&tapped))),
        once(Event::WithoutKeys(checked.clone())),
        once(Event::Offer(forged(&checked))),
        once(Event::Keys(Book::new())),
        // Where the person has to be checked, only the first key's container counts. Where a
        // tap is enough, the tapped one may count before the other one takes its place.
        once(Event::Tap(Tap::NeedsCheck)),
    ];
    let books = [
        None,
        Some(Book::default()),
        Some(Book::taps_only()),
        Some(Book::new()),
    ];
    let mut ends = Vec::new();
    for keys in books {
        for tap in [Tap::Unknown, Tap::Allowed] {
            let mut module = Module::new();
            module.deliver(&GrantSpec::new(1, vec![folder("/work")]).sign());
            module.keys = keys.clone();
            module.tap = tap;
            let (seen, end) = every_order_of(&module, events.clone());
            assert_eq!(seen, 720);
            assert_eq!(end.1, [told(1, "superseded by 2"), told(2, "applied")]);
            assert_eq!(end.2.len(), 2);
            assert!(end.2.contains(&checked) && !end.2.contains(&tapped));
            ends.push(end);
        }
    }
    assert!(ends.iter().all(|end| *end == ends[0]));
}

/// `cortexkit-fleet-records` defines what removals and replacements mean. The guard works it
/// out in another way, to stay fast with many records, so the two are compared on many small,
/// arbitrary sets. Their numbers come from a fixed sequence, so a failure can be repeated.
#[test]
fn the_same_result_as_the_contract_of_the_records() {
    let mut seed = 1_u64;
    let mut pick = move |below: u64| {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) % below
    };
    let packages = [HAMMER, SAW];
    let actions = ["tool.look", "tool.use"];
    let module = Module::new();
    let mut allowed_something = 0;
    for round in 0..400 {
        let mut containers = Vec::new();
        let mut grants = Vec::new();
        let mut removals = Vec::new();
        for number in 1..=1 + pick(6) {
            let mut rows = vec![tools(
                packages[pick(2) as usize],
                &actions[..1 + pick(2) as usize],
            )];
            if pick(3) == 0 {
                rows = packages
                    .map(|package| tools(package, &actions[pick(2) as usize..]))
                    .into();
            }
            let mut spec = GrantSpec::new(number, rows);
            spec.issued_at_ms = NOW - pick(5);
            spec.replaces = (1..=6)
                .filter(|other| *other != number && pick(5) == 0)
                .map(id)
                .collect();
            if pick(4) == 0 {
                spec.expires_at_ms = Some(NOW + pick(2));
            }
            if spec.expires_at_ms == Some(spec.issued_at_ms) {
                spec.expires_at_ms = None;
            }
            containers.push(spec.unsigned());
            grants.push(GrantFacts {
                grant_id: spec.id.clone(),
                issued_at_ms: spec.issued_at_ms,
                expires_at_ms: spec.expires_at_ms,
                replaces: spec.replaces.clone(),
                rows: spec
                    .rows
                    .iter()
                    .map(|row| RowFacts {
                        row_key: row_key(&row.subject.id),
                        subject: format!("package:{}", row.subject.id),
                        actions: row.actions.iter().map(|action| action.id.clone()).collect(),
                    })
                    .collect(),
            });
        }
        for number in 100..100 + pick(5) {
            let package = packages[pick(2) as usize];
            let row = (pick(3) == 0).then(|| row_key(packages[pick(2) as usize]));
            let action = (pick(3) == 0).then(|| actions[pick(2) as usize].to_owned());
            let cancel = if pick(3) == 0 {
                Cancel::Subject {
                    subject: format!("package:{package}"),
                    row_key: row,
                    action_id: action,
                }
            } else {
                Cancel::Grant {
                    grant_id: id(1 + pick(6)),
                    row_key: row,
                    action_id: action,
                }
            };
            let record = Record::Revoke(Revoke {
                id: id(number),
                fleet_id: FLEET.into(),
                issuer: "toolshed".into(),
                computers: Computers::Fleet,
                cancels: vec![cancel.clone()],
                issued_at_ms: NOW - pick(5),
            });
            let Record::Revoke(revoke) = &record else {
                unreachable!()
            };
            containers.push(
                cortexkit_fleet_guard::cortexkit_fleet_records::encode_container(
                    &record,
                    &device(&phone()),
                    &[0],
                    None,
                )
                .unwrap(),
            );
            removals.push(RemovalFacts {
                id: id(number),
                issued_at_ms: revoke.issued_at_ms,
                cancels: vec![cancel],
            });
        }
        let entries: Vec<_> = containers
            .iter()
            .map(|container| ("accepted", container.as_slice()))
            .collect();
        let step = module.guard.recheck(&saved(&entries), &module.env());
        let ours: BTreeSet<_> = step
            .in_effect
            .unwrap()
            .rows
            .iter()
            .flat_map(|row| {
                row.actions.iter().flat_map(|action| {
                    row.grants
                        .iter()
                        .map(|grant| (row.row_key.clone(), action.id.clone(), grant.id.clone()))
                })
            })
            .collect();
        let theirs: BTreeSet<_> = effective(&grants, &removals, NOW)
            .0
            .into_iter()
            .flat_map(|(row, actions)| {
                actions.into_iter().flat_map(move |(action, grants)| {
                    let row = row.clone();
                    grants
                        .into_iter()
                        .map(move |grant| (row.clone(), action.clone(), grant))
                })
            })
            .collect();
        assert_eq!(ours, theirs, "round {round}: {grants:?} {removals:?}");
        allowed_something += usize::from(!ours.is_empty());
    }
    assert!(
        (100..400).contains(&allowed_something),
        "{allowed_something}"
    );
}
