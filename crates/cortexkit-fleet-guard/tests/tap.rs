//! Permissions that a person gave with a tap: signed with a device's second key, which nobody
//! was checked for.

mod common;

use common::*;
use cortexkit_fleet_guard::{Guard, State, Tap, MAX_UNVERIFIED};
use serde_json::{json, Value};

const SETTINGS: [Tap; 3] = [Tap::Unknown, Tap::NeedsCheck, Tap::Allowed];

/// An everyday permission.
fn hammer(number: u64) -> GrantSpec {
    GrantSpec::new(number, vec![tools(HAMMER, &["tool.look"])])
}

fn module(tap: Tap) -> Module {
    let mut module = Module::new();
    module.tap = tap;
    module
}

fn hammer_only() -> Guard<ToolShed> {
    Guard::new(ToolShed {
        installed: vec![HAMMER.into()],
        ..ToolShed::new()
    })
}

fn nothing_installed() -> Guard<ToolShed> {
    Guard::new(ToolShed {
        installed: Vec::new(),
        ..ToolShed::new()
    })
}

fn waits(reason: &str) -> Vec<(u64, String, bool)> {
    vec![(1, reason.into(), true)]
}

fn answer(reason: &str) -> Vec<Told> {
    vec![told(1, &format!("waiting: {reason}"))]
}

#[test]
fn an_everyday_grant_counts_only_where_a_tap_is_enough() {
    for (tap, reason) in [
        (Tap::Unknown, "guard_unavailable"),
        (Tap::NeedsCheck, "needs_check"),
    ] {
        let mut module = module(tap);
        assert_eq!(module.deliver(&hammer(1).tap()), answer(reason));
        assert_eq!(module.waiting(), waits(reason));
        assert_eq!(module.allowed(), [""; 0]);
        module.restart();
        assert_eq!(module.waiting(), waits(reason));
    }
    let mut module = module(Tap::Allowed);
    assert_eq!(module.deliver(&hammer(1).tap()), [told(1, "applied")]);
    assert_eq!(module.waiting(), []);
    assert_eq!(module.allowed().len(), 1);

    // Whoever doesn't say what the setting is gets no tapped grant.
    let env = cortexkit_fleet_guard::Env::new(None, HERE, None, NOW);
    assert_eq!(env.tap, Tap::Unknown);
}

#[test]
fn a_grant_that_is_not_everyday_never_asks_for_a_check() {
    let mut grouped = tools(HAMMER, &["tool.look"]);
    grouped.groups = vec![group()];
    let rows = [
        vec![folder("/work")],
        vec![tools(HAMMER, &["tool.look"]), folder("/work")],
        // Everyday, but this version can't tell what the group allows, so a check of the
        // person wouldn't make it count either.
        vec![grouped],
    ];
    for rows in rows {
        let grant = GrantSpec::new(1, rows);
        for tap in SETTINGS {
            let mut module = module(tap);
            assert_eq!(module.deliver(&grant.tap()), answer("guard_unavailable"));
            assert_eq!(module.waiting(), waits("guard_unavailable"));
            assert_eq!(module.allowed(), [""; 0]);
            for later in SETTINGS {
                module.set_tap(later);
                assert_eq!(module.waiting(), waits("guard_unavailable"));
                assert_eq!(module.allowed(), [""; 0]);
            }
        }
    }
}

#[test]
fn a_waiting_grant_counts_once_the_setting_allows_it_also_after_its_delivery_time() {
    for now in [NOW, NOW + 30 * DAY] {
        let mut module = module(Tap::Unknown);
        module.deliver(&hammer(1).tap());
        module.now = now;
        assert_eq!(module.set_tap(Tap::NeedsCheck), answer("needs_check"));
        assert_eq!(module.waiting(), waits("needs_check"));
        module.restart();
        // Also while the key book is away: the grant is proven.
        module.keys = None;
        assert_eq!(module.set_tap(Tap::Allowed), [told(1, "applied")]);
        assert_eq!(module.waiting(), []);
        assert_eq!(module.allowed().len(), 1);
    }
}

#[test]
fn a_stricter_setting_takes_nothing_away_that_counts() {
    for stricter in [Tap::NeedsCheck, Tap::Unknown] {
        let mut module = module(Tap::Allowed);
        module.deliver(&hammer(1).tap());
        assert_eq!(module.set_tap(stricter), [told(1, "applied")]);
        module.restart();
        assert_eq!(module.deliver(&hammer(1).tap()), [told(1, "applied")]);
        assert_eq!(module.allowed().len(), 1);

        // The module may lose the rows for a while. That doesn't ask for a tap anew.
        module.guard = nothing_installed();
        let reason = "refused: package_not_installed";
        assert_eq!(module.recheck(), [told(1, reason)]);
        module.guard = hammer_only();
        assert_eq!(module.recheck(), [told(1, "applied")]);

        // The next one has to be confirmed.
        module.deliver(&hammer(2).tap());
        assert_eq!(module.allowed().len(), 1);
        assert_eq!(module.waiting().len(), 1);
    }
}

#[test]
fn every_other_cause_is_answered_before_what_a_tapped_grant_waits_for() {
    let saw = GrantSpec::new(1, vec![tools(SAW, &["tool.look"])]);
    let mut module = module(Tap::NeedsCheck);
    module.guard = hammer_only();
    let not_installed = "refused: package_not_installed";
    assert_eq!(module.deliver(&saw.tap()), [told(1, not_installed)]);
    assert_eq!(module.waiting(), waits("package_not_installed"));
    module.guard = Guard::new(ToolShed::new());
    assert_eq!(module.recheck(), answer("needs_check"));

    let deliver = |others: &[Vec<u8>], grant: &GrantSpec| {
        let mut module = self::module(Tap::NeedsCheck);
        for other in others {
            module.deliver(other);
        }
        let answers = module.deliver(&grant.tap());
        assert_eq!(module.waiting(), []);
        answers[0].clone()
    };
    let mut wrong_word = hammer(1);
    wrong_word.rows[0].actions[0].label = "Use the tool".into();
    let gone = removal(8, vec![whole_grant(1)], NOW);
    let newer = hammer(9).replacing(&[1]).sign();
    let mut late = hammer(1).expiring(NOW + 1);
    late.issued_at_ms = NOW - 2;
    late.deliver_until_ms = NOW - 1;
    let mut too_long = hammer(1);
    too_long.deliver_until_ms = NOW + 8 * DAY;
    for (others, grant, expected) in [
        (vec![], &wrong_word, "refused: display_mismatch"),
        (vec![], &late, "refused: window_ended"),
        (vec![], &too_long, "refused: window_too_long"),
        (vec![gone.clone()], &hammer(1), "removed"),
        (vec![gone, newer], &hammer(1), "superseded by 9"),
    ] {
        assert_eq!(deliver(&others, grant), told(1, expected));
    }

    let mut module = self::module(Tap::NeedsCheck);
    module.deliver(&hammer(1).expiring(NOW + 1).tap());
    module.now = NOW + 1;
    assert_eq!(module.recheck(), [told(1, "expired")]);
    assert_eq!(module.waiting(), []);
}

#[test]
fn a_second_key_signs_no_removal_no_deny_no_lift_and_no_list() {
    let mut module = module(Tap::Allowed);
    let deny = DenySpec::new(2, vec![no_tools(SAW, None)]);
    module.deliver(&hammer(1).sign());
    module.deliver(&deny.sign());
    let before = module.in_effect.clone();

    let gone = removal_record(3, vec![whole_grant(1)], NOW);
    let lift = lift_record(5, vec![deny.named()], NOW);
    let mut others = vec![
        by_device(&gone, &tap_key(), None),
        DenySpec::new(4, vec![no_tools(HAMMER, None)]).sign_with(&tap_key()),
        by_device(&lift, &tap_key(), None),
    ];
    others.extend(sign_card_with(&[hammer(6), hammer(7)], &tap_key()));
    for (container, number) in others.iter().zip(3..) {
        let answers = module.deliver(container);
        assert!(answers.contains(&told(number, "waiting: signer_unknown")));
        module.recheck();
        module.restart();
        module.caught_up(Some(FLEET));
        assert_eq!(module.in_effect, before, "{number}");
    }
    assert_eq!(module.state.usage().unverified.records, others.len());
    assert!(module.waiting().iter().all(|(_, _, proven)| !proven));
}

#[test]
fn a_key_in_both_lists_signs_nothing() {
    let mut module = module(Tap::Allowed);
    module.keys.as_mut().unwrap().register(&tap_key());
    assert_eq!(module.deliver(&hammer(1).tap()), answer("signer_unknown"));
}

#[test]
fn the_old_grant_stays_until_the_step_that_accepts_its_replacement() {
    let mut module = module(Tap::NeedsCheck);
    module.deliver(&GrantSpec::new(1, vec![tools(SAW, &["tool.look"])]).sign());
    let mark = module.state.mark();
    let old = module.allowed();
    let answers = module.deliver(&hammer(2).replacing(&[1]).tap());
    assert_eq!(
        answers,
        [told(1, "applied"), told(2, "waiting: needs_check")]
    );
    assert_eq!(module.allowed(), old);
    assert_eq!(module.state.mark(), mark);

    let accepted = [told(1, "superseded by 2"), told(2, "applied")];
    assert_eq!(module.set_tap(Tap::Allowed), accepted);
    assert_ne!(module.allowed(), old);
    assert_ne!(module.state.mark(), mark);
    // From here on for good.
    assert_eq!(module.set_tap(Tap::NeedsCheck), accepted);
    module.deliver(&removal(3, vec![whole_grant(2)], NOW));
    assert_eq!(module.allowed(), [""; 0]);
}

/// What the key book is at the first arrival, at the second, and after both.
fn key_books() -> Vec<[Option<Book>; 3]> {
    let all = || Some(Book::new());
    let mut books = Vec::new();
    for first in [all(), None, Some(Book::default()), Some(Book::taps_only())] {
        for second in [all(), None, Some(Book::default()), Some(Book::taps_only())] {
            books.push([first.clone(), second, all()]);
        }
    }
    books
}

#[test]
fn a_first_key_takes_the_place_of_a_second_one_in_both_orders_and_whenever_the_keys_come() {
    let grant = hammer(1);
    let (tapped, checked) = (grant.tap(), grant.sign());
    for (index, [first, second, last]) in key_books().into_iter().enumerate() {
        for order in [[&tapped, &checked], [&checked, &tapped]] {
            for tap in SETTINGS {
                let mut module = module(tap);
                module.keys = first.clone();
                module.deliver(order[0]);
                module.keys = second.clone();
                module.recheck();
                module.deliver(order[1]);
                module.restart();
                module.keys = last.clone();
                assert_eq!(module.recheck(), [told(1, "applied")], "{index} {tap:?}");
                assert_eq!(module.waiting(), []);
                assert_eq!(module.held(), [checked.as_slice()], "{index} {tap:?}");
                let record = module.record(1).unwrap();
                assert!(record.proven && record.container == checked);
                assert_eq!(module.format(), 1);
                assert_eq!(module.state.usage().unverified.records, 0);
            }
        }
    }
}

#[test]
fn an_accepted_grant_stays_accepted_when_a_first_key_takes_over() {
    let grant = hammer(2).replacing(&[1]);
    for away in [false, true] {
        let mut module = module(Tap::Allowed);
        module.deliver(&hammer(1).sign());
        module.deliver(&grant.tap());
        // The new container doesn't have to be accepted anew, so what the module says now
        // can't bring the old grant back.
        module.guard = nothing_installed();
        if away {
            module.keys = None;
        }
        module.deliver(&grant.sign());
        module.keys = Some(Book::new());
        let answers = module.recheck();
        assert_eq!(answers[0], told(1, "superseded by 2"));
        assert_eq!(module.record(2).unwrap().container, grant.sign());
        assert_eq!(module.format(), 1);
    }
}

#[test]
fn a_container_that_nobody_can_check_yet_stays_beside_a_tapped_grant() {
    let grant = hammer(1);
    let stranger = grant.sign_with(&lost_phone());
    let forged = forged(&grant.sign());
    let mut second_tap = Book::new();
    second_tap.register_tap(&lost_phone());

    let mut module = module(Tap::NeedsCheck);
    module.deliver(&grant.tap());
    module.keys = None;
    for container in [&stranger, &forged, &stranger] {
        assert_eq!(module.deliver(container), answer("needs_check"));
    }
    // The proven one is the grant; the others only wait beside it.
    assert_eq!(module.waiting(), waits("needs_check"));
    assert_eq!(module.record(1).unwrap().container, grant.tap());
    assert!(module.record(1).unwrap().proven);
    let kept = [grant.tap(), stranger.clone(), forged.clone()];
    assert_eq!(module.held(), kept);
    let usage = module.state.usage();
    assert_eq!((usage.grants.records, usage.unverified.records), (1, 2));
    module.restart();
    assert_eq!(module.held(), kept);

    // With the keys, the one with a bad signature goes and the unknown one stays.
    module.keys = Some(Book::new());
    assert_eq!(module.recheck(), answer("needs_check"));
    assert_eq!(module.held(), kept[..2]);
    // A forged one is no reason to refuse a record that is proven.
    assert_eq!(module.deliver(&forged), answer("needs_check"));
    assert_eq!(module.held(), kept[..2]);

    // Only another tap, or a device that was removed: neither can help.
    let mut removed = Book::new();
    removed.register(&lost_phone());
    for key in removed.devices.values_mut() {
        key.removed_after = Some(NOW + 1);
    }
    for book in [second_tap, removed] {
        let mut module = module.clone();
        module.keys = Some(book);
        assert_eq!(module.recheck(), answer("needs_check"));
        assert_eq!(module.held(), kept[..1]);
        module.deliver(&stranger);
        assert_eq!(module.held(), kept[..1]);
    }

    // The same when the unknown one came first: a tap that is proven doesn't push it out.
    let mut other = self::module(Tap::NeedsCheck);
    other.deliver(&stranger);
    other.deliver(&grant.tap());
    assert_eq!(other.waiting(), waits("needs_check"));
    assert_eq!(other.record(1).unwrap().container, grant.tap());
    assert_eq!(other.held().len(), 2);
}

#[test]
fn a_first_key_that_comes_after_the_delivery_time_changes_nothing() {
    let grant = hammer(1);
    let mut module = module(Tap::NeedsCheck);
    module.deliver(&grant.tap());
    module.now = grant.deliver_until_ms;
    let mut in_time = module.clone();
    assert_eq!(in_time.deliver(&grant.sign()), [told(1, "applied")]);

    module.now += 1;
    assert_eq!(module.deliver(&grant.sign()), answer("needs_check"));
    assert_eq!(module.record(1).unwrap().container, grant.tap());
    // Nor does one that was here in time and could be checked only now.
    module.now -= 1;
    module.keys = None;
    module.deliver(&grant.sign());
    module.now += 1;
    module.keys = Some(Book::new());
    assert_eq!(module.recheck(), answer("needs_check"));
    assert_eq!(module.record(1).unwrap().container, grant.tap());
    assert_eq!(module.state.usage().unverified.records, 0);
}

#[test]
fn unchecked_containers_beside_a_tapped_grant_have_no_room_of_their_own() {
    let grant = hammer(1);
    let mut module = module(Tap::NeedsCheck);
    module.deliver(&grant.tap());
    // White space around a container is allowed, so each of these is another one.
    let copy = |count: usize| {
        let mut container = grant.sign();
        container.extend(vec![b' '; count]);
        container
    };
    let mut value = serde_json::to_value(&module.state).unwrap();
    let containers = value["records"][0]["containers"].as_array_mut().unwrap();
    for arrival in 1..=MAX_UNVERIFIED {
        let container = String::from_utf8(copy(arrival)).unwrap();
        containers.push(json!({"arrival": arrival, "container": container}));
    }
    value["next_arrival"] = json!(MAX_UNVERIFIED + 1);
    module.state = serde_json::from_value(value).unwrap();
    module.keys = None;
    assert_eq!(module.refuses(&copy(0)), "state_full");

    // The one that can be checked takes the place of the tapped one and needs no room.
    let mut checked = module.clone();
    checked.keys = Some(Book::new());
    assert_eq!(checked.deliver(&copy(0)), [told(1, "applied")]);
    assert_eq!(checked.held().len(), 1);

    // After the delivery time they make way for others, and the tapped one stays.
    module.now = grant.deliver_until_ms + 1;
    module.deliver(&removal(2, vec![whole_grant(9)], NOW));
    assert_eq!(module.state.usage().unverified.records, 1);
    assert_eq!(module.record(1).unwrap().container, grant.tap());
    assert_eq!(module.waiting(), waits("needs_check"));
}

#[test]
fn the_removal_of_the_device_ends_both_keys() {
    // Signed before the removal, and after it.
    for (removed_at, answer) in [
        (NOW + 1, "refused: signer_removed"),
        (NOW - 5_000, "waiting: signer_unknown"),
    ] {
        for container in [hammer(1).tap(), hammer(1).sign()] {
            let mut module = module(Tap::Allowed);
            module.lose_phone(removed_at);
            assert_eq!(module.deliver(&container), [told(1, answer)]);
            assert_eq!(module.allowed(), [""; 0]);
            assert_eq!(module.format(), 1);

            // What was proven before stays, like with a first key.
            let mut module = self::module(Tap::Allowed);
            module.deliver(&container);
            module.lose_phone(removed_at);
            assert_eq!(module.recheck(), [told(1, "applied")]);
        }
    }
}

#[test]
fn a_tapped_grant_that_is_dated_ahead_waits_for_its_time_and_then_for_the_setting() {
    let mut ahead = hammer(1);
    ahead.issued_at_ms = NOW + 400_000;
    let mut module = module(Tap::NeedsCheck);
    let too_early = [told(1, "refused: issued_in_future")];
    assert_eq!(module.deliver(&ahead.tap()), too_early);
    assert_eq!(module.format(), 3);
    module.now = NOW + 100_000;
    module.keys = None;
    assert_eq!(module.recheck(), too_early);
    module.keys = Some(Book::new());
    assert_eq!(module.recheck(), answer("needs_check"));
    assert_eq!(module.set_tap(Tap::Allowed), [told(1, "applied")]);

    // When the device was removed meanwhile, nothing is proven any more.
    let mut module = self::module(Tap::Allowed);
    module.deliver(&ahead.tap());
    module.lose_phone(NOW + 500_000);
    module.now = NOW + 100_000;
    assert_eq!(module.recheck(), [told(1, "refused: signer_removed")]);
    assert_eq!(module.format(), 1);
}

#[test]
fn a_state_has_format_3_only_while_it_holds_a_proven_tapped_grant() {
    for tap in SETTINGS {
        let mut module = module(tap);
        module.keys = None;
        module.deliver(&hammer(1).tap());
        assert_eq!(module.format(), 1, "nobody has checked it");
        module.keys = Some(Book::new());
        module.recheck();
        assert_eq!(module.format(), 3);
        // With a deny the state would have format 2 otherwise.
        module.deliver(&DenySpec::new(2, vec![no_tools(SAW, None)]).sign());
        assert_eq!(module.format(), 3);
        reload(&module.state);
        module.deliver(&hammer(1).sign());
        assert_eq!(module.format(), 2);
        reload(&module.state);
    }
}

#[test]
fn a_damaged_state_with_a_tapped_grant_is_not_read() {
    let mut module = module(Tap::Allowed);
    module.deliver(&hammer(1).tap());
    module.deliver(&removal(2, vec![whole_grant(9)], NOW));
    let good = serde_json::to_value(&module.state).unwrap();
    assert_eq!(good["records"][0]["tapped"], json!(true));
    let damages: [&dyn Fn(&mut Value); 5] = [
        // The older versions never wrote such a grant.
        &|v| v["format"] = json!(1),
        &|v| v["format"] = json!(2),
        &|v| v["records"][1]["tapped"] = json!(true),
        &|v| v["records"][0]["phase"] = json!({"unsettled": "signer_unknown"}),
        &|v| v["records"][0]["tapped"] = json!("yes"),
    ];
    for damage in damages {
        let mut value = good.clone();
        damage(&mut value);
        let error = serde_json::from_value::<State>(value).unwrap_err();
        assert!(error.to_string().contains("is damaged"), "{error}");
    }
}
