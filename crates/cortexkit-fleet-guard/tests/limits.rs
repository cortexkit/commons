//! How large one record and all of them together may be.

mod common;

use std::time::{Duration, Instant};

use common::*;
use cortexkit_fleet_guard::{
    cortexkit_fleet_records::{encode_container, MAX_CONTAINER_BYTES},
    Forbid, Refusal, Scope, State, MAX_DENIES, MAX_DENY_BYTES, MAX_GRANTS, MAX_GRANT_BYTES,
    MAX_REMOVALS, MAX_REMOVAL_BYTES, MAX_UNVERIFIED, MAX_UNVERIFIED_BYTES,
};

/// A grant with as many bytes in its payload as the format allows, roughly.
fn large(number: u64) -> GrantSpec {
    let rows = (0..60)
        .map(|row| folder(&format!("/{row:02}{}", "x".repeat(230))))
        .map(|mut row| {
            let first = row.actions[0].clone();
            row.actions.extend((0..1).map(|extra| {
                let mut action = first.clone();
                action.id = format!("folder.open.{extra}{}", "y".repeat(110));
                action
            }));
            row
        })
        .collect();
    GrantSpec::new(number, rows)
}

fn unsigned_removal(number: u64, words: usize) -> Vec<u8> {
    let cancel = cortexkit_fleet_guard::Cancel::Subject {
        subject: format!("package:{}", "z".repeat(words)),
        row_key: None,
        action_id: None,
    };
    encode_container(
        &removal_record(number, vec![cancel], NOW),
        &device(&phone()),
        &[0],
        None,
    )
    .unwrap()
}

fn full(phase: &str, containers: Vec<Vec<u8>>) -> State {
    let entries: Vec<_> = containers
        .iter()
        .map(|container| (phase, container.as_slice()))
        .collect();
    saved(&entries)
}

#[test]
fn a_container_of_the_largest_size_works() {
    let mut module = Module::new();
    let mut container = large(1).sign();
    assert!(container.len() > 50_000, "{}", container.len());
    // Whitespace counts for the size, and comes back like every other byte.
    container.resize(MAX_CONTAINER_BYTES, b' ');
    assert_eq!(
        module.deliver(&container),
        [told(1, "refused: definition_unknown")]
    );
    module.restart();
    assert_eq!(module.held(), std::slice::from_ref(&container));
    container.push(b' ');
    assert_eq!(module.refuses(&container), "record_undecodable");
}

#[test]
fn a_full_state_refuses_grants_and_still_takes_removals_and_denies() {
    let mut module = Module::new();
    let row = || vec![tools(HAMMER, &["tool.look"])];
    module.state = full(
        "accepted",
        (0..MAX_GRANTS as u64)
            .map(|number| GrantSpec::new(number, row()).unsigned())
            .collect(),
    );
    let one_more = GrantSpec::new(1_000_000, row()).sign();
    assert_eq!(module.refuses(&one_more), "state_full");
    // What is here already is answered as ever.
    assert!(module
        .deliver(&GrantSpec::new(3, row()).unsigned())
        .contains(&told(3, "applied")));
    module.deliver(&removal(
        2_000_000,
        vec![whole_subject(HAMMER)],
        NOW + 200_000,
    ));
    assert_eq!(module.allowed(), [""; 0]);
    module.deliver(&deny(2_000_001).sign());
    assert_eq!(module.denies(), [2_000_001]);
    let (_, own) = module.remove(vec![whole_grant(5)]);
    assert_eq!(
        module.guard.records_to_sign(&module.state, &module.env())[0].id,
        own
    );
}

#[test]
fn a_state_full_of_removals_refuses_the_next_one_and_keeps_all() {
    let mut module = Module::new();
    module.deliver(&GrantSpec::new(9_000_000, vec![folder("/work")]).sign());
    let grant = module.held().remove(0);
    let containers: Vec<_> = (0..MAX_REMOVALS as u64 - 1)
        .map(|number| unsigned_removal(number, 1))
        .chain([grant])
        .collect();
    module.state = full("accepted", containers.clone());
    // One place is left, and an own removal takes it.
    let (_, own) = module.remove(vec![whole_grant(9_000_000)]);
    assert_eq!(
        module.refuses(&removal(3_000_000, vec![whole_grant(1)], NOW)),
        "state_full"
    );
    let refused = module.guard.remove(
        &module.state,
        vec![whole_grant(1)],
        Scope::Fleet,
        &module.env(),
        &mut module.random(),
    );
    assert_eq!(refused.unwrap_err(), Refusal::StateFull);
    // The signed form of a removal that already counts needs no place of its own.
    let signed = by_computer(&module.to_sign()[0]);
    let number = u64::from_str_radix(&own, 16).unwrap();
    assert!(module.deliver(&signed).contains(&told(number, "applied")));
    let all = serde_json::to_value(&module.state).unwrap();
    assert_eq!(
        all["records"].as_array().unwrap().len(),
        containers.len() + 1
    );
}

fn deny(number: u64) -> DenySpec {
    DenySpec::new(number, vec![no_tools(HAMMER, None)])
}

fn many_denies(count: usize) -> State {
    let denies = (0..count as u64).map(|number| deny(number).unsigned());
    full("accepted", denies.collect())
}

#[test]
fn a_state_full_of_denies_refuses_the_next_one_and_keeps_all() {
    let mut module = Module::new();
    module.state = many_denies(MAX_DENIES - 1);
    // One place is left, and an own deny takes it.
    let (_, own) = module.forbid(vec![no_tools(SAW, None)]);
    let no = Forbid {
        rows: vec![no_tools(SAW, None)],
        scope: Scope::Fleet,
    };
    let refused = module
        .guard
        .forbid(&module.state, no, &module.env(), &mut module.random());
    assert_eq!(refused.unwrap_err(), Refusal::StateFull);
    // A lift needs a place in the same part.
    for container in [deny(5_000_001).sign(), lift(5_000_002, &[&deny(1)], NOW)] {
        assert_eq!(module.refuses(&container), "state_full");
    }
    assert_eq!(module.denies().len(), MAX_DENIES);

    // The other parts have room of their own.
    module.remove(vec![whole_grant(1)]);
    module.deliver(&removal(5_000_003, vec![whole_grant(1)], NOW));
    module.deliver(&GrantSpec::new(5_000_004, vec![folder("/work")]).sign());

    // The signed form of a deny that already counts needs no place of its own.
    let signed = by_computer(module.to_sign().last().unwrap());
    let answers = module.deliver(&signed);
    assert!(answers.contains(&told(number(&own), "applied")));
    assert_eq!(module.state.usage().denies.records, MAX_DENIES);
}

#[test]
fn a_deny_that_turns_out_to_be_good_finds_no_room_in_a_full_part() {
    let mut module = Module::new();
    module.state = many_denies(MAX_DENIES);
    let keys = module.keys.take();
    module.deliver(&deny(5_000_001).sign());
    assert_eq!(module.state.usage().unverified.records, 1);
    module.keys = keys;
    let answers = module.recheck();
    assert!(answers.contains(&told(5_000_001, "waiting: guard_unavailable")));
    assert!(!module.denies().contains(&5_000_001));
    assert_eq!(module.state.usage().denies.records, MAX_DENIES);
    assert_eq!(module.state.usage().unverified.records, 1);
}

#[test]
fn unverified_records_have_their_own_room_and_make_way_when_they_are_late() {
    let mut module = Module::new();
    let stranger = |number| {
        let (record, payload) = GrantSpec::new(number, vec![folder("/work")]).parts();
        encode_container(&record, &device(&lost_phone()), &[0], Some(&payload)).unwrap()
    };
    module.state = full(
        "signer_unknown",
        (0..MAX_UNVERIFIED as u64).map(stranger).collect(),
    );
    assert_eq!(module.refuses(&stranger(1_000_000)), "state_full");
    let known = GrantSpec::new(1_000_001, vec![folder("/work")]);
    assert!(module
        .deliver(&known.sign())
        .contains(&told(1_000_001, "applied")));
    module.deliver(&deny(1_000_003).sign());
    assert_eq!(module.denies(), [1_000_003]);

    // Whatever comes under the id of an own record needs room as well, until it's proven.
    let (_, own) = module.forbid(vec![no_folder("/private")]);
    let signed = by_computer(&module.to_sign()[0]);
    let keys = module.keys.take();
    assert_eq!(module.refuses(&signed), "state_full");
    assert_eq!(module.denies(), [number(&own), 1_000_003]);
    module.keys = keys;
    module.deliver(&signed);
    assert_eq!(module.denies(), [number(&own), 1_000_003]);
    assert!(module.held().contains(&signed));

    module.now = NOW + DAY + 1;
    let mut fresh = GrantSpec::new(1_000_002, vec![folder("/work")]);
    fresh.deliver_until_ms = NOW + 2 * DAY;
    let answers = module.deliver(&fresh.sign_with(&lost_phone()));
    assert!(answers.contains(&told(1_000_002, "waiting: signer_unknown")));
    assert_eq!(module.all_answers().len(), 4);
}

#[test]
fn bytes_are_counted_too() {
    let padded = |container: Vec<u8>, bytes: usize| {
        let mut container = container;
        container.resize(bytes, b' ');
        container
    };
    let grant = |number| GrantSpec::new(number, vec![folder("/work")]);
    let some = |count: usize, make: &dyn Fn(u64) -> Vec<u8>| (0..count as u64).map(make).collect();

    let mut module = Module::new();
    module.state = full(
        "accepted",
        some(MAX_GRANT_BYTES / 100_000, &|n| {
            padded(grant(n).unsigned(), 100_000)
        }),
    );
    assert_eq!(
        module.refuses(&padded(grant(9_999).sign(), 100_000)),
        "state_full"
    );
    // A small one still finds room.
    module.deliver(&grant(9_998).sign());

    module.state = full(
        "accepted",
        some(MAX_REMOVAL_BYTES / 100_000, &|n| {
            padded(unsigned_removal(n, 1), 100_000)
        }),
    );
    let next = padded(removal(9_999, vec![whole_grant(1)], NOW), 100_000);
    assert_eq!(module.refuses(&next), "state_full");

    module.state = full(
        "accepted",
        some(MAX_DENY_BYTES / 100_000, &|n| {
            padded(deny(n).unsigned(), 100_000)
        }),
    );
    let next = padded(deny(9_999).sign(), 100_000);
    assert_eq!(module.refuses(&next), "state_full");
    // The phone's share is used up, but a small one of this computer still finds room.
    module.deliver(&deny(9_998).sign_here());

    module.state = full(
        "signer_unknown",
        some(MAX_UNVERIFIED_BYTES / 100_000, &|n| {
            padded(grant(n).unsigned(), 100_000)
        }),
    );
    let next = padded(grant(9_999).sign_with(&lost_phone()), 100_000);
    assert_eq!(module.refuses(&next), "state_full");
}

/// A set of the kinds that could cost more with every record: many grants and many removals of
/// one subject, removals of single grants, and one long line of replacements.
fn mixed(count: u64) -> State {
    let mut containers = Vec::new();
    for number in 0..count / 4 {
        let row = || vec![tools(HAMMER, &["tool.look", "tool.use"])];
        let mut link = GrantSpec::new(10_000 + number, row());
        if number > 0 {
            link = link.replacing(&[10_000 + number - 1]);
        }
        let by_id = removal_record(30_000 + number, vec![whole_grant(10_000 + number)], 5);
        let mut by_subject = unsigned_removal(40_000 + number, 1);
        if number % 2 == 0 {
            let record = removal_record(40_000 + number, vec![whole_subject(HAMMER)], 5 + number);
            by_subject = encode_container(&record, &device(&phone()), &[0], None).unwrap();
        }
        containers.push(GrantSpec::new(20_000 + number, row()).unsigned());
        containers.push(link.unsigned());
        containers.push(encode_container(&by_id, &device(&phone()), &[0], None).unwrap());
        containers.push(by_subject);
    }
    full("accepted", containers)
}

#[test]
fn a_thousand_records_do_not_cost_the_square_of_their_number() {
    let module = Module::new();
    let time = |state: &State| {
        // The fastest of several runs: other work on the machine only ever adds time.
        (0..7)
            .map(|_| {
                let start = Instant::now();
                let step = module.guard.recheck(state, &module.env());
                assert!(!step.answers.is_empty());
                start.elapsed()
            })
            .min()
            .unwrap()
            .max(Duration::from_micros(1))
    };
    let (small, large) = (mixed(1_000), mixed(8_000));
    let mut seen = Vec::new();
    // Eight times the records take about eight times as long; the square would be 64 times.
    // A machine that is busy during one of the two measurements can spoil a comparison, but
    // no luck brings the square below 28 times.
    let linear = (0..5).any(|_| {
        let (few, many) = (time(&small), time(&large));
        seen.push((few, many));
        many < few * 28
    });
    assert!(linear, "times for 1,000 and 8,000 records: {seen:?}");
}

#[test]
fn a_thousand_records_arrive_one_after_the_other() {
    let mut module = Module::new();
    for number in 0..500 {
        let folder = folder(&format!("/{number}"));
        module.deliver(&GrantSpec::new(number, vec![folder]).sign());
        module.deliver(&removal(1_000 + number, vec![whole_grant(number / 2)], NOW));
    }
    module.restart();
    assert_eq!(module.held().len(), 1_000);
    assert_eq!(module.allowed().len(), 250);
}

#[test]
fn the_usage_tells_how_full_each_part_is_before_a_record_is_refused() {
    let mut module = Module::new();
    let part = |value: cortexkit_fleet_guard::PartUsage| (value.records, value.bytes);
    let usage = module.state.usage();
    assert_eq!(part(usage.grants), (0, 0));
    assert_eq!(usage.grants.max_records, 16_384);
    assert_eq!(usage.grants.max_bytes, 33_554_432);
    assert_eq!(usage.removals.max_records, 16_384);
    assert_eq!(usage.removals.max_bytes, 16_777_216);
    assert_eq!(part(usage.denies), (0, 0));
    assert_eq!(usage.denies.max_records, 4_096);
    assert_eq!(usage.denies.max_bytes, 8_388_608);
    assert_eq!(usage.unverified.max_records, 1_024);
    assert_eq!(usage.unverified.max_bytes, 8_388_608);

    let grant = GrantSpec::new(1, vec![folder("/work")]).sign();
    let signed = removal(2, vec![whole_grant(7)], NOW);
    let waiting = GrantSpec::new(3, vec![folder("/work")]).sign_with(&lost_phone());
    // Another copy of a record that waits takes room, too.
    let mut copy = waiting.clone();
    copy.push(b' ');
    for container in [&grant, &signed, &waiting, &copy] {
        module.deliver(container);
    }
    module.remove(vec![whole_grant(1)]);
    let own = module.guard.records_to_sign(&module.state, &module.env());
    let usage = module.state.usage();
    assert_eq!(part(usage.grants), (1, grant.len()));
    assert_eq!(
        part(usage.removals),
        (2, signed.len() + own[0].record.len())
    );
    assert_eq!(part(usage.unverified), (2, waiting.len() + copy.len()));

    // A deny and a lift share a part, and an own deny counts with its payload.
    let (denied, lifting) = (deny(4).sign(), lift(5, &[&deny(4)], NOW));
    module.deliver(&denied);
    module.deliver(&lifting);
    module.deliver(&deny(6).sign_with(&lost_phone()));
    module.forbid(vec![no_tools(SAW, None)]);
    let own = module.to_sign().pop().unwrap();
    let after = module.state.usage();
    let own_bytes = own.record.len() + own.payload.unwrap().len();
    assert_eq!(
        part(after.denies),
        (3, denied.len() + lifting.len() + own_bytes)
    );
    assert_eq!(after.unverified.records, 3);
    assert_eq!(after.removals, usage.removals);
    assert_eq!(after.grants, usage.grants);

    // The last place is still free at one record below the limit, and gone at the limit.
    let row = || vec![tools(HAMMER, &["tool.look"])];
    module.state = full(
        "accepted",
        (0..MAX_GRANTS as u64 - 1)
            .map(|number| GrantSpec::new(number, row()).unsigned())
            .collect(),
    );
    let next = |number| GrantSpec::new(number, row()).sign();
    assert_eq!(module.state.usage().grants.records, MAX_GRANTS - 1);
    module.deliver(&next(1_000_000));
    assert_eq!(module.state.usage().grants.records, MAX_GRANTS);
    assert_eq!(module.refuses(&next(1_000_001)), "state_full");
}
