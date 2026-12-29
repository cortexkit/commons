//! Recovery reads exactly what `records_held` can hand back, and checks that every page
//! describes the same set of bytes.

mod common;

use common::*;
use cortexkit_fleet_guard::{
    cortexkit_fleet_records::Record, Class, Env, Forbid, PageLimit, Refusal, Scope,
};

const ONE: PageLimit = PageLimit {
    containers: 1,
    bytes: usize::MAX,
};

fn held_env(env: Env<'_>) -> Env<'_> {
    let mut env = env;
    env.hold = Some("recovery");
    env
}

#[test]
fn inventory_and_records_held_agree_on_bytes_order_and_limits() {
    let mut module = Module::new();
    let grant = GrantSpec::new(1, vec![tools(HAMMER, &["tool.look"])]).sign();
    let deny = DenySpec::new(2, vec![no_tools(SAW, None)]);
    let signed_deny = deny.sign();
    let lift = lift(3, &[&deny], NOW);
    let removal = removal(4, vec![whole_grant(9)], NOW);
    let another = GrantSpec::new(5, vec![tools(SAW, &["tool.look"])]).sign();
    for container in [&grant, &signed_deny, &lift, &removal, &another] {
        let step = module
            .guard
            .record_deliver(&module.state, container, &held_env(module.env()))
            .unwrap();
        module.save(step);
    }
    assert!(module.in_effect.rows.iter().all(|row| row.paused));
    let env = held_env(module.env());
    for limit in [
        ONE,
        PageLimit {
            containers: 3,
            bytes: removal.len() + signed_deny.len(),
        },
        PageLimit {
            containers: 9,
            bytes: 1,
        },
    ] {
        let mut held_cursor: Option<String> = None;
        let mut inventory_cursor: Option<String> = None;
        let mut snapshot: Option<String> = None;
        let mut all = Vec::new();
        loop {
            let held = module
                .guard
                .records_held(&module.state, held_cursor.as_deref(), limit, &env)
                .unwrap();
            let read = module
                .guard
                .inventory(
                    &module.state,
                    snapshot.as_deref(),
                    inventory_cursor.as_deref(),
                    limit,
                    &env,
                )
                .unwrap();
            assert!(!read.containers.is_empty());
            assert_eq!(held.containers, read.containers);
            assert_eq!(read.to_sign, 0);
            assert_eq!(read.snapshot.len(), 64);
            assert!(read
                .snapshot
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)));
            assert_eq!(
                snapshot.get_or_insert_with(|| read.snapshot.clone()),
                &read.snapshot
            );
            all.extend(read.containers);
            held_cursor = held.next_cursor;
            inventory_cursor = read.next_cursor;
            assert_eq!(inventory_cursor.is_none(), held_cursor.is_none());
            if inventory_cursor.is_none() {
                break;
            }
            assert_eq!(
                module.guard.inventory(
                    &module.state,
                    snapshot.as_deref(),
                    held_cursor.as_deref(),
                    limit,
                    &env
                ),
                Err(Refusal::CursorInvalid)
            );
            assert_eq!(
                module
                    .guard
                    .records_held(&module.state, inventory_cursor.as_deref(), limit, &env),
                Err(Refusal::CursorInvalid)
            );
        }
        assert_eq!(
            all,
            [&removal, &signed_deny, &lift, &grant, &another].map(Clone::clone)
        );
    }
}

#[test]
fn inventory_snapshot_ignores_answers_and_its_cursor_ignores_arrival_slots() {
    let grant = GrantSpec::new(1, vec![tools(HAMMER, &["tool.look"])]).sign();
    let another = GrantSpec::new(2, vec![tools(SAW, &["tool.look"])]).sign();
    let mut module = Module::new();
    let mut later = module.clone();
    let mut expires = GrantSpec::new(3, vec![tools(HAMMER, &["tool.use"])]);
    expires.deliver_until_ms = NOW;
    later.deliver(&expires.sign());
    later.now += 1;
    for computer in [&mut module, &mut later] {
        computer.deliver(&grant);
        computer.deliver(&another);
    }

    let first = module
        .guard
        .inventory(&module.state, None, None, ONE, &held_env(module.env()))
        .unwrap();
    for answer in module.guard.recheck(&module.state, &module.env()).answers {
        let step = module.guard.answered(&module.state, &answer);
        assert!(step.state.is_some());
        module.save(step);
    }
    for computer in [&module, &later] {
        let page = computer
            .guard
            .inventory(
                &computer.state,
                Some(&first.snapshot),
                first.next_cursor.as_deref(),
                ONE,
                &held_env(computer.env()),
            )
            .unwrap();
        assert_eq!(page.snapshot, first.snapshot);
        assert_eq!(page.containers, std::slice::from_ref(&another));
        assert_eq!(page.next_cursor, None);
    }
}

fn assert_changed(module: &Module, snapshot: &str) {
    let refused = module
        .guard
        .inventory(
            &module.state,
            Some(snapshot),
            None,
            ONE,
            &held_env(module.env()),
        )
        .unwrap_err();
    assert_eq!(refused.code(), "snapshot_changed");
    assert_eq!(refused.class(), Class::Retry);
}

#[test]
fn inventory_changes_when_a_container_arrives() {
    let mut module = Module::new();
    let empty = module
        .guard
        .inventory(&module.state, None, None, ONE, &held_env(module.env()))
        .unwrap();
    assert!(empty.containers.is_empty());
    module.deliver(&GrantSpec::new(1, vec![tools(HAMMER, &["tool.look"])]).sign());
    assert_changed(&module, &empty.snapshot);
}

#[test]
fn inventory_changes_after_the_last_millisecond_of_grant_delivery() {
    let mut module = Module::new();
    let mut grant = GrantSpec::new(1, vec![tools(HAMMER, &["tool.look"])]);
    grant.deliver_until_ms = NOW + 1;
    module.deliver(&grant.sign());
    module.deliver(&removal(2, vec![whole_grant(9)], NOW));
    let first = module
        .guard
        .inventory(&module.state, None, None, ONE, &held_env(module.env()))
        .unwrap();
    module.now = NOW + 1;
    let next = module
        .guard
        .inventory(
            &module.state,
            Some(&first.snapshot),
            first.next_cursor.as_deref(),
            ONE,
            &held_env(module.env()),
        )
        .unwrap();
    assert_eq!(next.containers, [grant.sign()]);
    module.now += 1;
    let refusal = module
        .guard
        .inventory(
            &module.state,
            Some(&first.snapshot),
            first.next_cursor.as_deref(),
            ONE,
            &held_env(module.env()),
        )
        .unwrap_err();
    assert_eq!(refusal, Refusal::SnapshotChanged);
}

#[test]
fn inventory_counts_own_records_until_their_signed_containers_come_back() {
    let mut module = Module::new();
    let initial = module
        .guard
        .inventory(&module.state, None, None, ONE, &held_env(module.env()))
        .unwrap();
    let removal = module
        .guard
        .remove(
            &module.state,
            vec![whole_grant(9)],
            Scope::Fleet,
            &held_env(module.env()),
            &mut module.random(),
        )
        .unwrap();
    let (_, removal_id) = module.save(removal);
    assert_changed(&module, &initial.snapshot);

    let deny = Forbid {
        rows: vec![no_tools(SAW, None)],
        scope: Scope::Fleet,
    };
    let step = module
        .guard
        .forbid(
            &module.state,
            deny,
            &held_env(module.env()),
            &mut module.random(),
        )
        .unwrap();
    let (_, deny_id) = module.save(step);
    let first = module
        .guard
        .inventory(&module.state, None, None, ONE, &held_env(module.env()))
        .unwrap();
    assert!(first.containers.is_empty());
    assert_eq!(first.to_sign, 2);
    let to_sign = module.to_sign();
    assert_eq!(
        to_sign.iter().map(|own| &own.id).collect::<Vec<_>>(),
        [&removal_id, &deny_id]
    );
    for own in &to_sign {
        let step = module.guard.signed(&module.state, &own.id);
        module.save(step);
    }
    assert!(module.to_sign().is_empty());
    assert_eq!(
        module
            .guard
            .records_to_sign(&module.state, &held_env(module.env())),
        to_sign
    );
    assert_eq!(
        module
            .guard
            .inventory(
                &module.state,
                Some(&first.snapshot),
                None,
                ONE,
                &held_env(module.env())
            )
            .unwrap(),
        first
    );

    for (index, own) in to_sign.iter().enumerate() {
        let container = by_computer(own);
        let step = module
            .guard
            .record_deliver(&module.state, &container, &held_env(module.env()))
            .unwrap();
        module.save(step);
        let inventory = module
            .guard
            .inventory(&module.state, None, None, ONE, &held_env(module.env()))
            .unwrap();
        assert_eq!(inventory.to_sign, 1 - index);
        assert_changed(&module, &first.snapshot);

        // A different signature on the same record gives a different container but is not
        // another record. It doesn't displace the container already handed out.
        let second = by_device(
            &Record::decode(&own.record).unwrap(),
            &phone(),
            own.payload.as_deref(),
        );
        assert_ne!(second, container);
        let again = module
            .guard
            .record_deliver(&module.state, &second, &held_env(module.env()))
            .unwrap();
        assert!(again.state.is_none());
        assert_eq!(
            module
                .guard
                .inventory(
                    &module.state,
                    Some(&inventory.snapshot),
                    None,
                    ONE,
                    &held_env(module.env())
                )
                .unwrap(),
            inventory
        );
    }
    assert!(module
        .guard
        .records_to_sign(&module.state, &held_env(module.env()))
        .is_empty());
}

#[test]
fn inventory_snapshot_names_the_exact_container_and_the_computer() {
    let mut first = Module::new();
    let mut second = first.clone();
    let no = removal(1, vec![whole_grant(9)], NOW);
    first.deliver(&no);
    second.deliver(&[no.as_slice(), b"\n"].concat());
    let snapshot = first
        .guard
        .inventory(&first.state, None, None, ONE, &held_env(first.env()))
        .unwrap()
        .snapshot;
    assert_changed(&second, &snapshot);
    let mut elsewhere = held_env(first.env());
    elsewhere.machine_id = ELSEWHERE;
    assert_eq!(
        first
            .guard
            .inventory(&first.state, Some(&snapshot), None, ONE, &elsewhere),
        Err(Refusal::SnapshotChanged)
    );
}

/// A state that was copied to another computer has removals of the old one. They never count
/// there, but a recovery has to end all the same.
#[test]
fn an_own_removal_for_another_computer_leaves_once_its_signature_is_seen() {
    let mut module = Module::new();
    let mut hold = held_env(module.env());
    hold.machine_id = ELSEWHERE;
    let removal = module
        .guard
        .remove(
            &module.state,
            vec![whole_grant(9)],
            Scope::ThisComputer,
            &hold,
            &mut module.random(),
        )
        .unwrap();
    module.save(removal);
    let to_sign = module
        .guard
        .records_to_sign(&module.state, &held_env(module.env()));
    assert_eq!(to_sign.len(), 1);
    let container = by_computer(&to_sign[0]);
    let to_sign_here = |module: &Module| {
        module
            .guard
            .inventory(&module.state, None, None, ONE, &held_env(module.env()))
            .unwrap()
            .to_sign
    };
    assert_eq!(to_sign_here(&module), 1);

    // Without the keys nobody can tell, and the carrier has to bring it again.
    let mut no_keys = held_env(module.env());
    no_keys.keys = None;
    let early = module
        .guard
        .record_deliver(&module.state, &container, &no_keys);
    assert!(matches!(early, Err(Refusal::RecordUnsettled)));
    // A record with another signature is somebody's invention.
    let mut broken = String::from_utf8(container.clone()).unwrap();
    let at = broken.find("\"signature\"").unwrap() + 14;
    let other = if &broken[at..=at] == "A" { "B" } else { "A" };
    broken.replace_range(at..=at, other);
    let refused =
        module
            .guard
            .record_deliver(&module.state, broken.as_bytes(), &held_env(module.env()));
    assert!(refused.is_err());
    assert_eq!(to_sign_here(&module), 1);

    let step = module
        .guard
        .record_deliver(&module.state, &container, &held_env(module.env()))
        .unwrap();
    module.save(step);
    assert_eq!(to_sign_here(&module), 0);
    let left = module
        .guard
        .inventory(&module.state, None, None, ONE, &held_env(module.env()))
        .unwrap();
    assert!(left.containers.is_empty());
    // Once it's gone, the same container is only another computer's.
    let again = module
        .guard
        .record_deliver(&module.state, &container, &held_env(module.env()));
    assert!(matches!(again, Err(Refusal::WrongComputer)));
}
