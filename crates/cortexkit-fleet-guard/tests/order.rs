//! The same records give the same permissions and answers, however they arrive.

mod common;

use std::collections::BTreeSet;

use common::*;
use cortexkit_fleet_guard::{
    cortexkit_fleet_records::{
        effective, Computers, GrantFacts, Record, RemovalFacts, Revoke, RowFacts,
    },
    Cancel, Mark,
};

#[derive(Clone)]
enum Event {
    Deliver(Vec<u8>),
    Recheck,
    Restart,
}

/// Everything that must not depend on the order. The order of arrival itself is kept on
/// purpose, for `records_held`, so the containers are compared as a set.
type End = (Vec<String>, Vec<Told>, BTreeSet<Vec<u8>>, Option<Mark>);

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

fn every_order(module: &Module, records: &[Vec<u8>], more: &[Event]) -> (usize, End) {
    let mut orders = Orders {
        events: records
            .iter()
            .map(|record| (Event::Deliver(record.clone()), 2))
            .chain(more.iter().map(|event| (event.clone(), 1)))
            .collect(),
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
