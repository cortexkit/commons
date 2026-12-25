//! Who may use how much of the room for removals, and of the one for denies and lifts.

mod common;

use common::*;
use cortexkit_fleet_guard::{
    cortexkit_fleet_records::{encode_container, Computers, Record, Revoke, Signer},
    Env, State, DENIES_KEPT_FOR_OWN, DENY_BYTES_KEPT_FOR_OWN, MAX_DENIES, MAX_DENIES_PER_SIGNER,
    MAX_DENY_BYTES, MAX_DENY_BYTES_PER_SIGNER, MAX_REMOVALS, MAX_REMOVALS_PER_SIGNER,
    MAX_REMOVAL_BYTES, MAX_REMOVAL_BYTES_PER_SIGNER, REMOVALS_KEPT_FOR_OWN,
    REMOVAL_BYTES_KEPT_FOR_OWN,
};
use ed25519_dalek::Signer as _;
use p256::ecdsa::SigningKey;
use serde_json::json;

/// The most bytes of a removal or a deny in these tests, so that a part is full of bytes long
/// before it's full of records.
const LARGE: usize = 100_000;

fn phones() -> [SigningKey; 6] {
    [7, 21, 22, 23, 24, 25].map(|byte| SigningKey::from_slice(&[byte; 32]).unwrap())
}

/// Caught up, with every phone in the key book.
fn module() -> Module {
    let mut module = Module::new();
    for phone in phones() {
        module.keys.as_mut().unwrap().register(&phone);
    }
    module
}

fn computer(id: &str) -> Signer {
    Signer::Computer { box_id: id.into() }
}

/// The two parts that everybody shares.
#[derive(Clone, Copy, Debug)]
enum Part {
    Removals,
    Denies,
}
use Part::{Denies, Removals};

impl Part {
    fn record(self, number: u64) -> (Record, Option<Vec<u8>>) {
        match self {
            // A lift shares the part with the denies. Only small odd numbers are lifts: each
            // step checks their signatures again, so a full state holds none.
            Denies if number < FIRST && number % 2 == 1 => {
                (lift_record(number, vec![deny(2).named()], NOW), None)
            }
            Denies => {
                let (record, payload) = deny(number).parts();
                (record, Some(payload))
            }
            Removals => (removal_record(number, vec![whole_grant(1)], NOW), None),
        }
    }

    fn signed(self, number: u64, key: &SigningKey) -> Vec<u8> {
        let (record, payload) = self.record(number);
        by_device(&record, key, payload.as_deref())
    }

    /// Has the right shape, and a signature that no key made.
    fn unsigned(self, number: u64, signer: &Signer) -> Vec<u8> {
        let (record, payload) = self.record(number);
        encode_container(&record, signer, &[0], payload.as_deref()).unwrap()
    }

    /// What this part of the state holds: records and bytes.
    fn used(self, state: &State) -> (usize, usize) {
        let usage = state.usage();
        let part = match self {
            Removals => usage.removals,
            Denies => usage.denies,
        };
        (part.records, part.bytes)
    }

    fn own(self, module: &mut Module) {
        match self {
            Removals => drop(module.remove(vec![whole_grant(1)])),
            Denies => drop(module.forbid(vec![no_tools(SAW, None)])),
        }
    }
}

fn deny(number: u64) -> DenySpec {
    DenySpec::new(number, vec![no_tools(HAMMER, None)])
}

fn padded(mut container: Vec<u8>, bytes: usize) -> Vec<u8> {
    assert!(container.len() <= bytes);
    container.resize(bytes, b' ');
    container
}

fn accepted(containers: &[Vec<u8>]) -> State {
    let entries: Vec<_> = containers
        .iter()
        .map(|container| ("accepted", container.as_slice()))
        .collect();
    saved(&entries)
}

/// So many containers of one signer, with numbers from `first` on.
fn many(part: Part, first: u64, count: usize, signer: &Signer) -> Vec<Vec<u8>> {
    (first..first + count as u64)
        .map(|number| part.unsigned(number, signer))
        .collect()
}

/// Large containers of one signer with this many bytes together.
fn bytes(part: Part, first: u64, total: usize, signer: &Signer) -> Vec<Vec<u8>> {
    // The last two share what is left, so that neither is too small for its record.
    let whole = total / LARGE - 1;
    let rest = total - whole * LARGE;
    let sizes = std::iter::repeat_n(LARGE, whole).chain([rest / 2, rest - rest / 2]);
    (first..)
        .zip(sizes)
        .map(|(number, size)| padded(part.unsigned(number, signer), size))
        .collect()
}

const FIRST: u64 = 100_000;

#[test]
fn the_limits_are_a_quarter_for_one_signer_and_an_eighth_for_this_computer() {
    assert_eq!(MAX_REMOVALS_PER_SIGNER, 4_096);
    assert_eq!(MAX_REMOVAL_BYTES_PER_SIGNER, 4_194_304);
    assert_eq!(MAX_DENIES_PER_SIGNER, 1_024);
    assert_eq!(MAX_DENY_BYTES_PER_SIGNER, 2_097_152);
    assert_eq!(REMOVALS_KEPT_FOR_OWN, 2_048);
    assert_eq!(REMOVAL_BYTES_KEPT_FOR_OWN, 2_097_152);
    assert_eq!(DENIES_KEPT_FOR_OWN, 512);
    assert_eq!(DENY_BYTES_KEPT_FOR_OWN, 1_048_576);
}

#[test]
fn one_device_takes_a_quarter_of_the_records_and_leaves_the_rest_to_others() {
    let [phone, tablet, ..] = phones();
    for (part, quarter) in [
        (Removals, MAX_REMOVALS_PER_SIGNER),
        (Denies, MAX_DENIES_PER_SIGNER),
    ] {
        let mut module = module();
        module.state = accepted(&many(part, FIRST, quarter - 1, &device(&phone)));
        module.deliver(&part.signed(10, &phone));
        for number in [12, 13] {
            assert_eq!(module.refuses(&part.signed(number, &phone)), "state_full");
        }
        assert_eq!(part.used(&module.state).0, quarter);
        // What is here is answered as ever.
        module.deliver(&part.signed(10, &phone));
        // The other device and this computer have room of their own.
        module.deliver(&part.signed(12, &tablet));
        module.deliver(&part.signed(13, &tablet));
        part.own(&mut module);
        assert_eq!(part.used(&module.state).0, quarter + 3);
        // The two parts are separate.
        let other = if matches!(part, Removals) {
            Denies
        } else {
            Removals
        };
        module.deliver(&other.signed(20, &phone));
    }
}

#[test]
fn one_device_takes_a_quarter_of_the_bytes_and_leaves_the_rest_to_others() {
    let [phone, tablet, ..] = phones();
    for (part, quarter) in [
        (Removals, MAX_REMOVAL_BYTES_PER_SIGNER),
        (Denies, MAX_DENY_BYTES_PER_SIGNER),
    ] {
        let mut module = module();
        module.state = accepted(&bytes(part, FIRST, quarter - LARGE, &device(&phone)));
        let one_too_many = padded(part.signed(10, &phone), LARGE + 1);
        assert_eq!(module.refuses(&one_too_many), "state_full");
        module.deliver(&padded(part.signed(10, &phone), LARGE));
        assert_eq!(part.used(&module.state).1, quarter);
        assert_eq!(module.refuses(&part.signed(12, &phone)), "state_full");
        module.deliver(&padded(part.signed(12, &tablet), LARGE));
        part.own(&mut module);
    }
}

#[test]
fn a_second_key_gives_no_second_quarter() {
    // A computer keeps its id when it gets another key.
    let keys = [31, 32].map(|byte| ed25519_dalek::SigningKey::from_bytes(&[byte; 32]));
    let signer = computer(ELSEWHERE);
    let sign = |number, key: &ed25519_dalek::SigningKey| {
        let (record, _) = Removals.record(number);
        let input = cortexkit_fleet_guard::cortexkit_fleet_records::signing_input(&record, &signer);
        let signature = key.sign(&input).to_bytes();
        encode_container(&record, &signer, &signature, None).unwrap()
    };
    let mut module = module();
    let public = keys.iter().map(|key| key.verifying_key().to_bytes());
    let book = module.keys.as_mut().unwrap();
    book.computers.insert(ELSEWHERE.into(), public.collect());
    module.state = accepted(&many(Removals, FIRST, MAX_REMOVALS_PER_SIGNER - 1, &signer));
    module.deliver(&sign(10, &keys[0]));
    for key in &keys {
        assert_eq!(module.refuses(&sign(11, key)), "state_full");
    }

    // A phone's second key signs no removals, denies and lifts at all. They never leave the
    // room of the unchecked ones, however often somebody looks.
    for (part, first) in [(Removals, 20), (Denies, 30)] {
        let before = part.used(&module.state);
        let unverified = module.state.usage().unverified.records;
        module.deliver(&part.signed(first, &tap_key()));
        module.deliver(&part.signed(first + 1, &tap_key()));
        module.recheck();
        assert_eq!(part.used(&module.state), before);
        assert_eq!(module.state.usage().unverified.records, unverified + 2);
    }
}

#[test]
fn what_was_unchecked_at_arrival_gives_a_device_no_more_than_its_quarter() {
    let [phone, tablet, ..] = phones();
    for (part, records, size) in [
        (
            Removals,
            MAX_REMOVALS_PER_SIGNER,
            MAX_REMOVAL_BYTES_PER_SIGNER,
        ),
        (Denies, MAX_DENIES_PER_SIGNER, MAX_DENY_BYTES_PER_SIGNER),
    ] {
        let signer = device(&phone);
        let by_records = many(part, FIRST, records - 2, &signer);
        let by_bytes = bytes(part, FIRST, size - 2 * LARGE, &signer);
        for held in [by_records, by_bytes] {
            let mut module = module();
            module.state = accepted(&held);
            let new: Vec<_> = [10, 12, 14, 16, 18]
                .map(|number| padded(part.signed(number, &phone), LARGE))
                .into();
            let keys = module.keys.take();
            for container in &new {
                module.deliver(container);
            }
            // The first two fill the quarter, in one step or one by one, and the rest waits.
            module.keys = keys;
            let mut one_by_one = module.clone();
            module.recheck();
            for (index, container) in new.iter().enumerate() {
                let delivered = one_by_one.guard.record_deliver(
                    &one_by_one.state,
                    container,
                    &one_by_one.env(),
                );
                match delivered {
                    Ok(step) => drop(one_by_one.save(step)),
                    Err(refusal) => assert_eq!((refusal.code(), index >= 2), ("state_full", true)),
                }
            }
            one_by_one.recheck();
            assert_eq!(module.state, one_by_one.state);
            assert_eq!(part.used(&module.state).0, held.len() + 2);
            assert_eq!(module.state.usage().unverified.records, 3);
            let answers = module.all_answers();
            for number in [14, 16, 18] {
                assert!(answers.contains(&told(number, "waiting: guard_unavailable")));
            }
            let held_back = module.held();
            assert!(new.iter().all(|one| held_back.contains(one)));

            // Nothing changes by looking again, and the same container is refused for now.
            module.restart();
            assert_eq!(part.used(&module.state).0, held.len() + 2);
            assert_eq!(module.refuses(&new[4]), "state_full");
            // Another device that signs the same record has room for it.
            let same = part.signed(18, &tablet);
            module.deliver(&same);
            assert_eq!(part.used(&module.state).0, held.len() + 3);
            assert_eq!(module.state.usage().unverified.records, 2);
            assert!(module.held().contains(&same) && !module.held().contains(&new[4]));
        }
    }
}

#[test]
fn a_removal_a_deny_and_a_lift_that_wait_for_room_do_not_count_and_are_in_the_mark() {
    let [phone, tablet, ..] = phones();
    let denied = deny(5);
    for part in [Removals, Denies] {
        let quarter = match part {
            Removals => MAX_REMOVALS_PER_SIGNER,
            Denies => MAX_DENIES_PER_SIGNER,
        };
        let new = match part {
            Removals => vec![removal(10, vec![whole_subject(HAMMER)], NOW)],
            Denies => vec![deny(11).sign(), lift(12, &[&denied], NOW)],
        };
        for container in new {
            let mut module = module();
            module.state = accepted(&many(part, FIRST, quarter, &device(&phone)));
            module.mark_file = None;
            module.start();
            module.caught_up(Some(FLEET));
            module.deliver(&denied.sign_with(&tablet));
            module.deliver(&GrantSpec::new(6, vec![tools(HAMMER, &["tool.look"])]).sign());
            let backup = module.clone();
            let keys = module.keys.take();
            module.deliver(&container);
            module.keys = keys;
            module.recheck();
            assert_eq!(module.state.usage().unverified.records, 1);
            assert_eq!(module.in_effect, backup.in_effect);
            assert_ne!(module.state.mark(), backup.state.mark());

            // An ordinary start doesn't pause, and one with the state from before does.
            module.restart();
            assert!(!module.guard.paused(&module.state, &module.env()));
            module.state = backup.state;
            module.restart();
            assert!(module.guard.paused(&module.state, &module.env()));
        }
    }
}

/// Four devices have filled seven eighths together, and none has a quarter.
fn seven_eighths(containers: impl Fn(u64, usize, &Signer) -> Vec<Vec<u8>>, all: usize) -> State {
    let each = all / 8 * 7 / 4;
    let containers: Vec<_> = (1..)
        .zip(&phones()[..4])
        .flat_map(|(place, phone)| containers(place * FIRST, each, &device(phone)))
        .collect();
    accepted(&containers)
}

fn full_for_others() -> Vec<(Part, State)> {
    [
        (Removals, MAX_REMOVALS, MAX_REMOVAL_BYTES),
        (Denies, MAX_DENIES, MAX_DENY_BYTES),
    ]
    .into_iter()
    .flat_map(|(part, records, size)| {
        [
            (
                part,
                seven_eighths(
                    |first, count, signer| many(part, first, count, signer),
                    records,
                ),
            ),
            (
                part,
                seven_eighths(
                    |first, total, signer| bytes(part, first, total, signer),
                    size,
                ),
            ),
        ]
    })
    .collect()
}

#[test]
fn the_last_eighth_is_for_what_this_computer_made_or_signed() {
    let phones = phones();
    for (part, state) in full_for_others() {
        let mut module = module();
        module.state = state;
        let before = part.used(&module.state).0;
        // Neither a device with room in its quarter nor one that never signed gets in.
        for phone in [&phones[0], &phones[4]] {
            assert_eq!(module.refuses(&part.signed(10, phone)), "state_full");
        }
        // The way through the unchecked ones is closed as well.
        let keys = module.keys.take();
        module.deliver(&part.signed(10, &phones[4]));
        module.keys = keys;
        module.recheck();
        assert_eq!(part.used(&module.state).0, before);
        assert_eq!(module.state.usage().unverified.records, 1);

        // An own record still finds room, and so does its signed form.
        part.own(&mut module);
        assert_eq!(part.used(&module.state).0, before + 1);
        module.deliver(&by_computer(&module.to_sign()[0]));
        assert_eq!(part.used(&module.state).0, before + 1);
        assert_eq!(module.to_sign(), []);
        // One that comes back after a restore has no own record here any more.
        let back = signed_here(&part.record(30).0, part.record(30).1.as_deref());
        module.deliver(&back);
        // Also when it could be checked only later.
        let keys = module.keys.take();
        let later = signed_here(&part.record(32).0, part.record(32).1.as_deref());
        module.deliver(&later);
        module.keys = keys;
        module.recheck();
        assert_eq!(part.used(&module.state).0, before + 3);
        assert_eq!(module.state.usage().unverified.records, 1);
    }
}

#[test]
fn delivered_lifts_fill_seven_eighths_and_no_more_like_delivered_denies() {
    let [.., tablet, other] = phones();
    // By records and by bytes: a lift gets nothing of the last eighth.
    for (_, state) in full_for_others().split_off(2) {
        let mut module = module();
        module.state = state;
        let before = module.state.usage().denies;
        let new = lift_by(11, &tablet);
        assert_eq!(module.refuses(&new), "state_full");
        let keys = module.keys.take();
        module.deliver(&new);
        module.keys = keys;
        assert!(module
            .recheck()
            .contains(&told(11, "waiting: guard_unavailable")));
        assert_eq!(module.state.usage().denies, before);
    }

    // Four places are left below the last eighth, and lifts take them from the denies.
    let mut module = module();
    module.state = seven_eighths(
        |first, count, signer| many(Denies, first, count - 1, signer),
        MAX_DENIES,
    );
    for number in [11, 13, 15, 17] {
        module.deliver(&lift_by(number, &tablet));
    }
    assert_eq!(module.state.usage().denies.records, MAX_DENIES / 8 * 7);
    assert_eq!(module.refuses(&Denies.signed(20, &other)), "state_full");
    assert_eq!(module.refuses(&lift_by(21, &other)), "state_full");
}

fn lift_by(number: u64, key: &SigningKey) -> Vec<u8> {
    let record = lift_record(number, vec![deny(2).named()], NOW);
    by_device(&record, key, None)
}

/// Delivers these containers without keys, and then looks at all of them in one step, in the
/// order of their ids.
fn checked_later(module: &mut Module, containers: &[Vec<u8>]) {
    let keys = module.keys.take();
    for container in containers {
        module.deliver(container);
    }
    module.keys = keys;
    module.recheck();
}

#[test]
fn a_lift_that_is_looked_at_again_takes_its_room_only_once() {
    // Each step checks a lift again. The first deny of the step makes the guard count the room,
    // then comes the lift, and the denies after it need all the places that are left.
    let phone = phone();
    let mut module = module();
    let quarter = MAX_DENIES_PER_SIGNER;
    module.state = accepted(&many(Denies, FIRST, quarter - 4, &device(&phone)));
    module.deliver(&lift_by(11, &phone));
    checked_later(
        &mut module,
        &[10, 12, 14, 16].map(|number| Denies.signed(number, &phone)),
    );
    let answers = module.all_answers();
    for number in [10, 12, 14] {
        assert!(answers.contains(&told(number, "applied")), "{number}");
    }
    assert!(answers.contains(&told(16, "waiting: guard_unavailable")));
    assert_eq!(module.state.usage().denies.records, quarter);
}

#[test]
fn an_own_record_gives_its_room_to_its_signed_form_within_the_same_step() {
    // Four places are left below the last eighth, and the own removal takes one of them.
    let tablet = &phones()[4];
    let mut module = module();
    module.state = seven_eighths(
        |first, count, signer| many(Removals, first, count - 1, signer),
        MAX_REMOVALS,
    );
    let (_, own) = module.remove(vec![whole_grant(1)]);
    let own_number = number(&own);
    assert!((11..70_000).contains(&own_number), "{own_number}");
    let signed = by_computer(&module.to_sign()[0]);
    // The guard counts the room at the first one, and the own removal comes before the others.
    let [first, second, third, fourth] =
        [10, 70_000, 70_001, 70_002].map(|number| Removals.signed(number, tablet));
    checked_later(&mut module, &[first, signed, second, third, fourth]);
    let answers = module.all_answers();
    for number in [10, own_number, 70_000, 70_001] {
        assert!(answers.contains(&told(number, "applied")), "{number}");
    }
    assert!(answers.contains(&told(70_002, "waiting: guard_unavailable")));
    assert_eq!(module.to_sign(), []);
    assert_eq!(module.state.usage().removals.records, MAX_REMOVALS / 8 * 7);
}

#[test]
fn an_own_record_counts_like_any_other_while_nobody_knows_this_computer() {
    let (_, state) = full_for_others().remove(0);
    let module = module();
    let container = signed_here(&Removals.record(30).0, None);
    let deliver = |machine_id| {
        let env = Env::new(Some(FLEET), machine_id, module.env().keys, NOW);
        let step = module.guard.record_deliver(&state, &container, &env);
        step.map(|_| ()).map_err(|refusal| refusal.code())
    };
    assert_eq!(deliver(HERE), Ok(()));
    assert_eq!(deliver(""), Err("state_full"));
}

/// The same state with so many removals that this computer made.
fn with_own_removals(state: &State, count: usize) -> State {
    let own: Vec<_> = (0..count as u64)
        .map(|number| {
            let record = removal_record(9_000_000 + number, vec![whole_grant(1)], NOW);
            let record = String::from_utf8(record.canonical_bytes().unwrap()).unwrap();
            json!({"record": record, "signed": false})
        })
        .collect();
    let mut value = serde_json::to_value(state).unwrap();
    value["own_removals"] = own.into();
    serde_json::from_value(value).unwrap()
}

#[test]
fn own_records_use_the_whole_part_and_have_no_quarter() {
    // Half of all are own removals.
    let mut module = module();
    module.state = with_own_removals(&State::default(), MAX_REMOVALS / 2);
    module.remove(vec![whole_grant(1)]);
    module.deliver(&by_computer(&module.to_sign()[0]));
    assert_eq!(module.state.usage().removals.records, MAX_REMOVALS / 2 + 1);

    // The same with containers that this computer signed.
    module.state = accepted(&many(Removals, FIRST, MAX_REMOVALS / 2, &computer(HERE)));
    module.remove(vec![whole_grant(1)]);
    module.deliver(&signed_here(&Removals.record(30).0, None));
    assert_eq!(module.state.usage().removals.records, MAX_REMOVALS / 2 + 2);

    // Together with those of others they reach the very end of the part.
    let (_, others) = full_for_others().remove(0);
    module.state = with_own_removals(&others, MAX_REMOVALS / 8 - 1);
    module.remove(vec![whole_grant(1)]);
    assert_eq!(module.state.usage().removals.records, MAX_REMOVALS);
    assert_eq!(
        module.refuses(&signed_here(&Removals.record(30).0, None)),
        "state_full"
    );
    // For the others the own ones fill the part, too.
    module.state = with_own_removals(&State::default(), MAX_REMOVALS / 8 * 7);
    assert_eq!(module.refuses(&Removals.signed(10, &phone())), "state_full");
}

#[test]
fn another_device_that_signs_an_own_record_needs_room_for_it() {
    let mut module = module();
    module.state = accepted(&many(
        Removals,
        FIRST,
        MAX_REMOVALS_PER_SIGNER,
        &device(&phone()),
    ));
    module.deliver(&GrantSpec::new(1, vec![tools(HAMMER, &["tool.look"])]).sign());
    module.remove(vec![whole_grant(1)]);
    let own = module.to_sign().remove(0);
    let record = Record::decode(&own.record).unwrap();
    let by_phone = padded(by_device(&record, &phone(), None), LARGE);
    assert_eq!(module.refuses(&by_phone), "state_full");

    let keys = module.keys.take();
    module.deliver(&by_phone);
    module.keys = keys;
    module.recheck();
    // The own record goes on counting until its own signature comes.
    assert_eq!(module.to_sign(), std::slice::from_ref(&own));
    assert_eq!(module.allowed(), [""; 0]);
    module.deliver(&by_computer(&own));
    assert_eq!(module.to_sign(), []);
    assert_eq!(module.state.usage().unverified.records, 0);
    assert_eq!(
        module.state.usage().removals.records,
        MAX_REMOVALS_PER_SIGNER + 1
    );
}

#[test]
fn a_state_over_its_limits_still_loads_and_is_written_and_marked() {
    let phone = device(&phone());
    for state in [
        // One device has more than a quarter, and then more than the whole part.
        accepted(&many(Removals, FIRST, MAX_REMOVALS_PER_SIGNER + 1, &phone)),
        accepted(&many(Removals, FIRST, MAX_REMOVALS + 1, &phone)),
        accepted(&many(Denies, FIRST, MAX_DENIES + 1, &phone)),
        accepted(&bytes(Denies, FIRST, MAX_DENY_BYTES + LARGE, &phone)),
    ] {
        let mut module = module();
        module.state = state;
        let before = module.held().len();
        module.start();
        module.caught_up(Some(FLEET));
        let mark = module.state.mark();
        assert!(mark.is_some());
        module.restart();
        assert!(!module.guard.paused(&module.state, &module.env()));
        assert_eq!(module.state.mark(), mark);
        assert_eq!(module.held().len(), before);
        // A full part of one kind leaves everything else as it is.
        module.deliver(&GrantSpec::new(1, vec![folder("/work")]).sign());
    }
}

// --- the mark ---

#[test]
fn a_restored_state_from_before_an_unchecked_record_pauses() {
    let denied = deny(2);
    let containers = [
        removal(10, vec![whole_grant(1)], NOW),
        denied.sign(),
        DenySpec::unread(11).sign(),
        lift(12, &[&denied], NOW),
    ];
    for container in &containers {
        // Either there's no key book, or it doesn't know the device.
        for keys in [None, Some(Book::default())] {
            let mut module = Module::new();
            module.deliver(&GrantSpec::new(1, vec![folder("/work")]).sign());
            module.keys = keys;
            let backup = module.state.clone();
            module.deliver(container);
            assert_eq!(module.state.usage().unverified.records, 1);
            module.restart();
            assert!(!module.guard.paused(&module.state, &module.env()));

            module.state = backup;
            module.restart();
            assert!(module.guard.paused(&module.state, &module.env()));
        }
    }

    // An unchecked grant takes nothing away, so it isn't in the mark.
    let mut module = Module::new();
    let mark = module.state.mark();
    module.deliver(&GrantSpec::new(3, vec![folder("/work")]).sign_with(&lost_phone()));
    assert_eq!(module.state.mark(), mark);
}

#[test]
fn a_restored_state_without_the_genuine_container_of_an_unchecked_record_pauses() {
    let genuine = removal(10, vec![whole_grant(1)], NOW);
    let mut module = Module::new();
    module.deliver(&GrantSpec::new(1, vec![folder("/work")]).sign());
    let keys = module.keys.take();
    // The same record, so the same id and digest, and a signature that isn't good.
    module.deliver(&forged(&genuine));
    let backup = module.clone();
    module.deliver(&genuine);
    assert_eq!(module.state.usage().unverified.records, 2);
    let both = module.mark_file.clone();
    module.state = backup.state.clone();
    module.restart();
    assert!(module.guard.paused(&module.state, &module.env()));

    // The same once the genuine one was checked: with the forged one alone, the removal would
    // be gone after the next look at it.
    let mut checked = backup.clone();
    checked.deliver(&genuine);
    checked.keys = keys;
    checked.recheck();
    assert_eq!(checked.allowed(), [""; 0]);
    checked.state = backup.state.clone();
    checked.restart();
    assert!(checked.guard.paused(&checked.state, &checked.env()));

    // The order of the two makes no difference.
    let mut backwards = Module::new();
    backwards.deliver(&GrantSpec::new(1, vec![folder("/work")]).sign());
    backwards.keys = None;
    backwards.deliver(&genuine);
    backwards.deliver(&forged(&genuine));
    assert_eq!(backwards.state.mark(), both);
}

#[test]
fn a_restored_state_with_a_forged_container_in_place_of_the_genuine_one_pauses() {
    let genuine = removal(10, vec![whole_grant(1)], NOW);
    let mut module = Module::new();
    module.deliver(&GrantSpec::new(1, vec![folder("/work")]).sign());
    let keys = module.keys.take();
    module.deliver(&forged(&genuine));
    let backup = module.state.clone();
    // The forged one goes when the keys are there, and the genuine one comes without them.
    module.keys = keys.clone();
    module.recheck();
    assert_eq!(module.state.usage().unverified.records, 0);
    module.keys = None;
    module.deliver(&genuine);
    module.restart();
    assert!(!module.guard.paused(&module.state, &module.env()));

    // Both states hold one unchecked container of the same record. Only its bytes differ, and
    // only one of the two takes the permission away once the keys are back.
    assert_eq!(module.state.usage().unverified, backup.usage().unverified);
    module.state = backup;
    module.restart();
    assert!(module.guard.paused(&module.state, &module.env()));
    module.keys = keys;
    module.recheck();
    assert!(module.allowed()[0].ends_with(" (paused)"));
}

#[test]
fn a_device_has_one_quarter_for_all_fleets_together() {
    // Records of all fleets take room, so a device can't have a quarter for each fleet.
    let phone = phone();
    let elsewhere: Vec<_> = (FIRST..FIRST + MAX_REMOVALS_PER_SIGNER as u64)
        .map(|number| {
            let record = Record::Revoke(Revoke {
                id: id(number),
                fleet_id: OTHER_FLEET.into(),
                issuer: "toolshed".into(),
                computers: Computers::Fleet,
                cancels: vec![whole_grant(1)],
                issued_at_ms: NOW,
            });
            encode_container(&record, &device(&phone), &[0], None).unwrap()
        })
        .collect();
    let mut module = module();
    module.state = accepted(&elsewhere);
    assert_eq!(module.refuses(&Removals.signed(10, &phone)), "state_full");
}
