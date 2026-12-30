//! What a shared "Don't allow" does, and what ends it. One test for each rule of the contract.

mod common;

use common::*;
use cortexkit_fleet_guard::{
    cingulate_grant::{
        resource_label, AccessRequest, DenyHolder, DenyRowInput, RequestedResource, Resource,
        ResourceKind,
    },
    cortexkit_fleet_records::{fingerprint, Computers, DeviceKey, Record},
    Class, Env, Forbid, InEffect, OwnKind, Refusal, Scope, State,
};
use serde_json::{json, Value};

fn hammer(number: u64) -> GrantSpec {
    GrantSpec::new(number, vec![tools(HAMMER, &["tool.look", "tool.use"])])
}

/// No agent may use the hammer. Looking at it stays allowed.
fn no_hammer(number: u64) -> DenySpec {
    DenySpec::new(number, vec![no_tools(HAMMER, Some(&["tool.use"]))])
}

const USE: AccessRequest<'static> = AccessRequest {
    agent_id: "agent_example",
    project_root: Some("/work"),
    subject: cortexkit_fleet_guard::cingulate_grant::RequestedSubject {
        kind: cortexkit_fleet_guard::cingulate_grant::SubjectKind::Package,
        id: HAMMER,
    },
    resource: None,
    action_id: "tool.use",
};

#[test]
fn a_deny_counts_leaves_grants_alone_and_ends_with_its_lift() {
    let mut module = Module::new();
    module.deliver(&hammer(1).sign());
    let rows = module.in_effect.rows.clone();
    assert_eq!(module.denied(&USE), None);

    let deny = no_hammer(2);
    let answers = module.deliver(&deny.sign());
    assert_eq!(answers, [told(1, "applied"), told(2, "applied")]);
    assert_eq!(module.denied(&USE), Some(2));
    assert_eq!(module.denied(&using(HAMMER, "tool.look")), None);
    let held = &module.in_effect.denies[0];
    assert_eq!(held.id, id(2));
    assert_eq!(held.digest, deny.parts().0.canonical_digest().unwrap());
    assert_eq!(held.payload.canonical_bytes(), deny.payload());
    // The permission is still there, with the same answer. A later one changes nothing either.
    assert_eq!(module.in_effect.rows, rows);
    module.deliver(&hammer(3).sign());
    assert_eq!(module.denied(&USE), Some(2));
    module.restart();
    assert_eq!(module.denied(&USE), Some(2));

    let answers = module.deliver(&lift(4, &[&deny], NOW));
    assert_eq!(
        answers,
        [
            told(1, "applied"),
            told(2, "removed"),
            told(3, "applied"),
            told(4, "applied")
        ]
    );
    assert_eq!(module.denied(&USE), None);
    assert_eq!(module.denies(), [0; 0]);
    assert_eq!(module.allowed().len(), 2);

    // Nothing brings the lifted one back. A new deny is a record of its own.
    module.deliver(&deny.sign());
    assert_eq!(module.denies(), [0; 0]);
    module.deliver(&no_hammer(5).sign());
    assert_eq!(module.denies(), [5]);
}

#[test]
fn a_lift_ends_exactly_the_denies_that_it_names() {
    let (first, second, other) = (no_hammer(1), no_hammer(2), no_hammer(3));
    let mut module = Module::new();
    for deny in [&first, &second, &other] {
        module.deliver(&deny.sign());
    }
    module.deliver(&lift(4, &[&first, &second], NOW));
    assert_eq!(module.denies(), [3]);

    // The digest has to be right, and the lift must not be older than the deny.
    let mut lookalike = other.clone();
    lookalike.rows = vec![no_tools(SAW, None)];
    module.deliver(&lift(5, &[&lookalike], NOW));
    module.deliver(&lift(6, &[&other], other.issued_at_ms - 1));
    assert_eq!(module.denies(), [3]);
    let answers = module.all_answers();
    assert!(answers.contains(&told(3, "applied")));
    assert!(answers.contains(&told(5, "waiting: deny_unknown")));
    assert!(answers.contains(&told(6, "applied")));
    module.deliver(&lift(7, &[&other], other.issued_at_ms));
    assert_eq!(module.denies(), [0; 0]);
}

#[test]
fn a_lift_waits_until_every_deny_that_it_names_is_here() {
    let (first, second) = (no_hammer(1), DenySpec::unread(2));
    let waits = told(9, "waiting: deny_unknown");
    let mut module = Module::new();
    module.keys.as_mut().unwrap().register(&lost_phone());
    let complete = module.keys.clone();
    assert_eq!(
        module.deliver(&lift(9, &[&first, &second], NOW)),
        std::slice::from_ref(&waits)
    );
    // It ends the first one at once, and goes on waiting for the second one.
    let answers = module.deliver(&first.sign());
    assert_eq!(answers, [told(1, "removed"), waits.clone()]);
    assert_eq!(module.denies(), [0; 0]);

    // A container that nobody could check yet isn't the deny. It could be anybody's.
    module.keys = Some(Book::new());
    let answers = module.deliver(&second.sign_with(&lost_phone()));
    assert!(answers.contains(&waits));
    module.keys = complete;
    let answers = module.recheck();
    assert!(answers.contains(&told(9, "applied")));
    assert!(answers.contains(&told(2, "removed")));
    // An unread deny that was lifted needs no newer version any more.
    assert_eq!(module.unread(), [0; 0]);
}

#[test]
fn a_lift_waits_for_a_deny_that_only_another_fleet_or_computer_has() {
    let mut there = no_hammer(1);
    there.fleet_id = OTHER_FLEET.into();
    let mut module = Module::new();
    module.fleet = Some(OTHER_FLEET.into());
    module.deliver(&there.sign());
    module.fleet = Some(FLEET.into());
    let answers = module.deliver(&lift(2, &[&there], NOW));
    assert_eq!(answers, [told(2, "waiting: deny_unknown")]);
    // And it ends nothing there.
    module.fleet = Some(OTHER_FLEET.into());
    module.recheck();
    assert_eq!(module.denies(), [1]);
}

#[test]
fn denies_and_lifts_pass_the_checks_of_the_other_records() {
    let module = Module::new();
    let change = |edit: &dyn Fn(&mut DenySpec)| {
        let mut spec = no_hammer(1);
        edit(&mut spec);
        spec.sign()
    };
    let lift_here = signed_here(&lift_record(2, vec![no_hammer(1).named()], NOW), None);
    let cases = [
        ("signer_kind_invalid", lift_here),
        (
            "issuer_invalid",
            change(&|spec| spec.issuer = "greenhouse".into()),
        ),
        (
            "wrong_computer",
            change(&|spec| spec.computers = Computers::Listed(vec![ELSEWHERE.into()])),
        ),
        (
            "fleet_mismatch",
            change(&|spec| spec.fleet_id = OTHER_FLEET.into()),
        ),
        ("signature_invalid", forged(&no_hammer(1).sign())),
        ("signature_invalid", forged(&lift(2, &[&no_hammer(1)], NOW))),
    ];
    for (code, container) in cases {
        assert_eq!(module.refuses(&container), code);
    }

    // A computer can deny, and a deny can name its computers.
    let mut listed = no_hammer(1);
    listed.computers = Computers::Listed(vec![HERE.into(), ELSEWHERE.into()]);
    for container in [no_hammer(1).sign_here(), listed.sign()] {
        assert_eq!(module.clone().deliver(&container), [told(1, "applied")]);
    }
    // On another computer that has the same state, it doesn't count.
    let mut module = module.clone();
    module.deliver(&listed.sign());
    let env = Env::new(Some(FLEET), "0000000000000000000000000000000c", None, NOW);
    let step = module.guard.recheck(&module.state, &env);
    assert_eq!(step.in_effect.unwrap(), InEffect::default());
}

#[test]
fn a_payload_that_is_not_the_records_own_is_refused() {
    // Without keys the signature can't be checked, and it doesn't have to be: such a container
    // must not stay as an unread deny until the keys are there.
    let mut module = Module::new();
    module.keys = None;
    let deny = no_hammer(1);
    let deliver = |payload: Option<&[u8]>, digest_of: &[u8]| {
        let container = by_device(&deny.record_for(digest_of), &phone(), payload);
        let refused = module.refuses(&container);
        assert_eq!(Module::new().refuses(&container), refused);
        refused
    };
    let own = deny.payload();
    let foreign = |edit: fn(&mut DenySpec)| {
        let mut other = deny.clone();
        edit(&mut other);
        other.payload()
    };
    let spaced = [&own[..], b" "].concat();
    let cases = [
        ("invalid_json", b"{".to_vec()),
        ("payload_not_canonical", spaced),
        ("deny_id_mismatch", foreign(|deny| deny.id = id(2))),
        (
            "issuer_mismatch",
            foreign(|deny| deny.issuer = "greenhouse".into()),
        ),
        (
            "computers_mismatch",
            foreign(|deny| deny.computers = Computers::Listed(vec![HERE.into()])),
        ),
    ];
    for (why, payload) in cases {
        assert_eq!(
            deliver(Some(&payload), &payload),
            "payload_mismatch",
            "{why}"
        );
    }
    assert_eq!(deliver(Some(&own), b"other"), "payload_mismatch");
    assert_eq!(deliver(None, &own), "payload_mismatch");

    // The same when the payload can't be read either.
    let mut unread = DenySpec::unread(2);
    let payload = unread.payload();
    unread.id = id(1);
    let container = by_device(&unread.record_for(&payload), &phone(), Some(&payload));
    assert_eq!(module.refuses(&container), "payload_mismatch");
}

#[test]
fn a_deny_that_this_version_cannot_read_is_kept_and_counts_for_nothing_yet() {
    let edits: [fn(&mut Value); 5] = [
        |payload| payload["rows"][0]["resource"]["kind"] = "calendar".into(),
        |payload| payload["rows"][0]["more"] = 1.into(),
        |payload| payload["more"] = 1.into(),
        |payload| payload["kind"] = "deny-payload/v2".into(),
        |payload| payload["rows"] = "everything".into(),
    ];
    for edit in edits {
        let deny = DenySpec::new(2, vec![no_folder("/work")]).edited(edit);
        let mut module = Module::new();
        module.deliver(&hammer(1).sign());
        let answers = module.deliver(&deny.sign());
        assert!(answers.contains(&told(2, "waiting: guard_unavailable")));
        assert_eq!(module.unread(), [2]);
        assert_eq!(module.denies(), [0; 0]);
        assert_eq!(module.denied(&USE), None);
        assert_eq!(module.allowed().len(), 2);
        module.restart();
        assert_eq!(module.unread(), [2]);
        assert_eq!(module.record(2).unwrap().container, deny.sign());
        assert_eq!(module.held(), [deny.sign(), hammer(1).sign()]);

        module.deliver(&lift(3, &[&deny], NOW));
        assert_eq!(module.unread(), [0; 0]);
        let answers = module.all_answers();
        assert!(answers.contains(&told(2, "removed")));
        assert!(answers.contains(&told(3, "applied")));
    }

    // Until its signature is good, it isn't known to be a deny at all.
    let mut module = Module::new();
    let stranger = DenySpec::unread(1).sign_with(&lost_phone());
    assert_eq!(
        module.deliver(&stranger),
        [told(1, "waiting: signer_unknown")]
    );
    assert_eq!(module.unread(), [0; 0]);
}

/// An older version answered this deny as unread and saved its state. This version can read it.
/// So nothing in the state may say that the deny is unread: each start reads it anew.
#[test]
fn a_deny_that_an_older_version_could_not_read_counts_after_the_update() {
    let mut module = Module::new();
    module.deliver(&no_hammer(1).sign());
    let mut saved = serde_json::to_value(&module.state).unwrap();
    let members: Vec<_> = saved["records"][0].as_object().unwrap().keys().collect();
    assert_eq!(members, ["containers", "phase"]);
    assert_eq!(saved["records"][0]["phase"], "accepted");
    saved["records"][0]["answered"] = json!({"state": "waiting", "reason": "guard_unavailable"});
    module.state = serde_json::from_value(saved).unwrap();
    assert_eq!(module.start(), [told(1, "applied")]);
    assert_eq!(module.denies(), [1]);
    assert_eq!(module.unread(), [0; 0]);
}

#[test]
fn denied_treats_cannot_tell_as_a_no_and_names_the_deny_that_decided() {
    let by_project = |number| {
        let row = DenyRowInput {
            holder: DenyHolder::Project {
                project_root: "/work".into(),
            },
            ..no_tools(HAMMER, None)
        };
        DenySpec::new(number, vec![row])
    };
    let nowhere = AccessRequest {
        project_root: None,
        ..USE
    };
    let elsewhere = AccessRequest {
        project_root: Some("/other"),
        ..USE
    };
    let mut module = Module::new();
    // Not in the order of their ids.
    module.deliver(&by_project(2).sign());
    module.deliver(&by_project(1).sign());
    // Nobody says in which project the agent works, so it could be the forbidden one.
    assert_eq!(module.denied(&nowhere), Some(1));
    assert_eq!(module.denied(&USE), Some(1));
    assert_eq!(module.denied(&elsewhere), None);

    // A deny that surely covers the request goes first, although its id is greater.
    module.deliver(&no_hammer(4).sign());
    module.deliver(&no_hammer(3).sign());
    assert_eq!(module.denied(&nowhere), Some(3));
    assert_eq!(module.denied(&USE), Some(1));
    assert_eq!(module.denied(&elsewhere), Some(3));
    assert_eq!(module.denies(), [1, 2, 3, 4]);
}

#[test]
fn one_denied_target_is_found_among_several() {
    let resource = |key: &str| Resource {
        kind: ResourceKind::Email,
        key: key.into(),
        label: resource_label(ResourceKind::Email, key).unwrap(),
    };
    let row = DenyRowInput {
        resource: Some(resource("domain:example.com")),
        ..no_folder("/work")
    };
    let mut module = Module::new();
    module.deliver(&DenySpec::new(1, vec![row]).sign());
    let to = |key| AccessRequest {
        subject: cortexkit_fleet_guard::cingulate_grant::RequestedSubject {
            kind: cortexkit_fleet_guard::cingulate_grant::SubjectKind::Ability,
            id: "folders",
        },
        resource: Some(RequestedResource {
            kind: ResourceKind::Email,
            key,
        }),
        ..USE
    };
    assert_eq!(module.denied(&to("exact:ben@example.org")), None);
    assert_eq!(module.denied(&to("exact:anna@example.com")), Some(1));
}

#[test]
fn a_deny_counts_while_the_guard_is_paused() {
    let mut module = Module::new();
    module.deliver(&hammer(1).sign());
    module.deliver(&no_hammer(2).sign());
    module.deliver(&DenySpec::unread(3).sign());
    let before = module.in_effect.clone();
    module.mark_file = None;
    module.restart();
    assert!(module.in_effect.rows.iter().all(|row| row.paused));
    assert_eq!(module.in_effect.denies, before.denies);
    assert_eq!(module.in_effect.unread_denies, before.unread_denies);
    assert_eq!(module.denied(&USE), Some(2));
    // Also one that is said during the pause.
    let (_, own) = module.forbid(vec![no_tools(SAW, None)]);
    assert_eq!(module.denied(&using(SAW, "tool.look")), Some(number(&own)));
}

#[test]
fn denies_belong_to_their_fleet() {
    let mut module = Module::new();
    module.deliver(&no_hammer(1).sign());
    module.deliver(&DenySpec::unread(2).sign());
    let (_, own) = module.forbid(vec![no_tools(SAW, None)]);
    for fleet in [Some(OTHER_FLEET.to_owned()), None] {
        module.fleet = fleet;
        module.recheck();
        assert_eq!(module.in_effect, InEffect::default());
        assert_eq!(module.held(), Vec::<Vec<u8>>::new());
        assert_eq!(module.to_sign(), []);
        assert_eq!(module.record(1), None);
    }
    module.fleet = Some(FLEET.into());
    module.recheck();
    assert_eq!(module.denies(), [1, number(&own)]);
    assert_eq!(module.unread(), [2]);
}

// --- lifts are checked again ---

/// The phone lifted a deny that this computer has, and gave a permission.
fn lifted() -> (Module, DenySpec) {
    let deny = no_hammer(1);
    let mut module = Module::new();
    module.deliver(&deny.sign_here());
    module.deliver(&hammer(2).sign());
    module.deliver(&lift(3, &[&deny], NOW));
    assert_eq!(module.denies(), [0; 0]);
    (module, deny)
}

#[test]
fn the_denies_count_again_in_the_step_that_learns_of_the_removed_device() {
    type Step<'a> = &'a dyn Fn(&mut Module) -> Vec<Told>;
    let steps: [(&str, Step<'_>); 6] = [
        ("recheck", &|module| module.recheck()),
        ("opened", &|module| module.start()),
        ("deliver", &|module| {
            module.keys.as_mut().unwrap().register(&lost_phone());
            module.deliver(&GrantSpec::new(9, vec![folder("/a")]).sign_with(&lost_phone()))
        }),
        ("caught up", &|module| {
            let step = module
                .guard
                .records_caught_up(&module.state, 2, Some(FLEET), &module.env());
            module.save(step.unwrap()).0
        }),
        ("remove", &|module| module.remove(vec![whole_grant(8)]).0),
        ("forbid", &|module| {
            module.forbid(vec![no_tools(SAW, None)]).0
        }),
    ];
    for (name, step) in steps {
        let (mut module, _) = lifted();
        let mark = module.state.mark();
        // The lift's date is NOW, so the device had no right to sign it.
        module.lose_phone(NOW);
        let answers = step(&mut module);
        assert!(module.denies().contains(&1), "{name}");
        assert_eq!(module.denied(&USE), Some(1), "{name}");
        assert!(answers.contains(&told(1, "applied")), "{name}");
        assert!(
            answers.contains(&told(3, "waiting: signer_unknown")),
            "{name}"
        );
        assert_ne!(module.state.mark(), mark);
        // Nothing else that was proven is checked again.
        assert!(answers.contains(&told(2, "applied")), "{name}");

        // The device is registered again after its removal, and the lift is good again.
        let phone = fingerprint(&public_key(&phone()));
        let book = module.keys.as_mut().unwrap();
        book.devices.insert(
            phone,
            DeviceKey {
                public_key: public_key(&common::phone()),
                registered_at_ms: NOW + 1,
                removed_after: Some(NOW),
            },
        );
        module.recheck();
        assert!(!module.denies().contains(&1), "{name}");
        assert!(module.all_answers().contains(&told(3, "applied")), "{name}");
    }
}

#[test]
fn a_lift_from_before_the_removal_of_its_device_goes_on() {
    let (mut module, deny) = lifted();
    module.lose_phone(NOW + 1);
    module.recheck();
    assert_eq!(module.denies(), [0; 0]);
    // Also on a computer that gets both only now.
    let mut fresh = Module::new();
    fresh.lose_phone(NOW + 1);
    fresh.deliver(&deny.sign());
    fresh.deliver(&lift(3, &[&deny], NOW));
    assert_eq!(fresh.denies(), [0; 0]);
}

#[test]
fn without_keys_the_last_result_about_a_lift_stays() {
    let (mut module, _) = lifted();
    let keys = module.keys.take();
    assert_eq!(module.restart().len(), 3);
    assert_eq!(module.denies(), [0; 0]);

    module.keys = keys;
    module.lose_phone(NOW);
    module.recheck();
    module.keys = None;
    module.restart();
    module.recheck();
    assert_eq!(module.denies(), [1]);
}

#[test]
fn the_denies_of_a_fleet_can_be_read_after_the_computer_left_it() {
    let (first, lifted, unread) = (no_hammer(1), no_hammer(2), DenySpec::unread(3));
    let mut module = Module::new();
    for deny in [&first, &lifted, &unread] {
        module.deliver(&deny.sign());
    }
    module.deliver(&lift(4, &[&lifted], NOW));
    let before = module.in_effect.clone();

    for fleet in [Some(FLEET), Some(OTHER_FLEET), None] {
        module.fleet = fleet.map(Into::into);
        module.recheck();
        module.restart();
        let kept = module.denies_kept(FLEET);
        assert_eq!(kept.denies, before.denies, "{fleet:?}");
        assert_eq!(kept.unread, [id(3)], "{fleet:?}");
        assert_eq!(module.denies_kept(OTHER_FLEET), Default::default());
    }
    assert_eq!(module.denies(), [0; 0]);
}

#[test]
fn a_lift_rests_while_another_fleet_is_the_current_one() {
    let (mut module, _) = lifted();
    module.fleet = Some(OTHER_FLEET.into());
    module.recheck();
    module.restart();
    module.fleet = Some(FLEET.into());
    module.recheck();
    assert_eq!(module.denies(), [0; 0]);
    assert!(module.all_answers().contains(&told(3, "applied")));
}

#[test]
fn a_removed_device_and_a_removed_computer_still_deny() {
    let mut module = Module::new();
    module.lose_phone(NOW - 10_000);
    module.deliver(&no_hammer(1).sign());
    assert_eq!(module.denies(), [1]);
    // What was proven stays, also when the key is gone from the book.
    module.keys = Some(Book::default());
    module.recheck();
    assert_eq!(module.denies(), [1]);
}

/// A lift that two devices signed: its record, and the container of each.
fn signed_twice(deny: &DenySpec) -> [Vec<u8>; 2] {
    let record = lift_record(3, vec![deny.named()], NOW);
    [phone(), lost_phone()].map(|key| by_device(&record, &key, None))
}

#[test]
fn of_a_lift_with_two_signers_the_first_stays_and_the_other_one_can_come_again() {
    let deny = no_hammer(1);
    let [first, second] = signed_twice(&deny);
    let mut module = Module::new();
    module.keys.as_mut().unwrap().register(&lost_phone());
    for container in [&deny.sign(), &first, &second] {
        module.deliver(container);
    }
    assert_eq!(module.held(), [deny.sign(), first.clone()]);
    assert_eq!(module.denies(), [0; 0]);

    module.lose_phone(NOW);
    module.recheck();
    assert_eq!(module.denies(), [1]);
    module.deliver(&second);
    assert_eq!(module.denies(), [0; 0]);
    assert_eq!(module.held(), [deny.sign(), second]);
}

#[test]
fn a_good_container_of_a_lift_is_not_thrown_away_for_one_that_has_just_become_bad() {
    let deny = no_hammer(1);
    let [first, second] = signed_twice(&deny);
    let mut module = Module::new();
    module.keys.as_mut().unwrap().register(&lost_phone());
    module.deliver(&deny.sign());
    module.deliver(&first);
    // The same step learns of the removal and brings the other container.
    module.lose_phone(NOW);
    module.deliver(&second);
    assert_eq!(module.denies(), [0; 0]);
}

// --- waiting for keys and time ---

#[test]
fn a_false_record_cannot_push_a_genuine_deny_or_lift_aside_before_the_keys_are_there() {
    let deny = no_hammer(2);
    let false_deny = forged(&DenySpec::new(2, vec![no_tools(SAW, None)]).sign());
    let false_lift = forged(&lift(3, &[&no_hammer(8)], NOW));
    let genuine = [deny.sign(), lift(3, &[&deny], NOW)];
    let cases = [
        (&genuine[..1], &false_deny, vec![2]),
        (&genuine[..], &false_lift, vec![]),
    ];
    for (records, false_one, denies) in cases {
        for genuine_first in [false, true] {
            let mut module = Module::new();
            module.keys = None;
            if !genuine_first {
                module.deliver(false_one);
            }
            let mut again = Vec::new();
            for record in records {
                let step = module
                    .guard
                    .record_deliver(&module.state, record, &module.env());
                match step {
                    Ok(step) => drop(module.save(step)),
                    Err(refusal) => {
                        assert_eq!(refusal, Refusal::RecordUnsettled);
                        assert_eq!(refusal.class(), Class::Retry);
                        again.push(record);
                    }
                }
            }
            if genuine_first {
                assert_eq!(module.refuses(false_one), "record_unsettled");
            }
            assert_eq!(module.denies(), [0; 0]);
            module.keys = Some(Book::new());
            module.recheck();
            for record in again {
                module.deliver(record);
            }
            assert_eq!(module.denies(), denies);
            assert_eq!(module.refuses(false_one), "record_conflict");
        }
    }
}

#[test]
fn an_unchecked_lift_ends_nothing() {
    let deny = no_hammer(1);
    let record = lift_record(2, vec![deny.named()], NOW);
    let mut module = Module::new();
    module.deliver(&deny.sign());
    let answers = module.deliver(&by_device(&record, &lost_phone(), None));
    assert_eq!(
        answers,
        [told(1, "applied"), told(2, "waiting: signer_unknown")]
    );
    assert_eq!(module.denies(), [1]);
    module.keys.as_mut().unwrap().register(&lost_phone());
    module.recheck();
    assert_eq!(module.denies(), [0; 0]);

    let mut module = Module::new();
    module.deliver(&deny.sign());
    module.keys = None;
    let answers = module.deliver(&lift(2, &[&deny], NOW));
    assert!(answers.contains(&told(2, "waiting: guard_unavailable")));
    assert_eq!(module.denies(), [1]);
}

#[test]
fn a_deny_or_a_lift_that_is_dated_ahead_counts_when_its_time_comes() {
    let deny = no_hammer(1).dated(NOW + 2 * DAY + 100_000);
    let mut module = Module::new();
    let answers = module.deliver(&deny.sign());
    assert_eq!(answers, [told(1, "refused: issued_in_future")]);
    assert_eq!(module.denies(), [0; 0]);
    let next = |module: &Module| module.guard.next_expiry(&module.state, &module.env());
    assert_eq!(next(&module), Some(NOW + 100_000));
    module.now = NOW + 100_000;
    module.recheck();
    assert_eq!(module.denies(), [1]);
    assert_eq!(next(&module), None);

    module.deliver(&lift(2, &[&deny], NOW + 2 * DAY + 500_000));
    assert_eq!(module.denies(), [1]);
    assert_eq!(next(&module), Some(NOW + 2 * DAY + 200_000));
    module.now = NOW + 2 * DAY + 200_000;
    module.recheck();
    assert_eq!(module.denies(), [0; 0]);
}

// --- denies that are said here ---

#[test]
fn a_deny_made_here_counts_at_once_and_stays_until_its_signed_container_is_proven() {
    let mut module = Module::new();
    module.deliver(&hammer(1).sign());
    // One dated in between shows that the list is sorted, wherever a deny comes from.
    module.deliver(&no_hammer(0xffff).sign());
    let (answers, own) = module.forbid(vec![no_tools(HAMMER, Some(&["tool.use"]))]);
    let own_number = number(&own);
    // The deny itself is answered only once it was delivered.
    assert_eq!(answers, [told(1, "applied"), told(0xffff, "applied")]);
    assert_eq!(module.denied(&USE), Some(own_number));
    assert_eq!(module.denies(), [own_number, 0xffff]);

    module.restart();
    assert_eq!(module.denies(), [own_number, 0xffff]);
    let to_sign = module.to_sign();
    assert_eq!(to_sign.len(), 1);
    assert_eq!(to_sign[0].kind, OwnKind::Deny);
    assert_eq!(to_sign[0].id, own);
    let step = module.guard.signed(&module.state, &own);
    assert_eq!(step.in_effect, None);
    module.save(step);
    assert_eq!(module.to_sign(), []);
    module.recheck();
    assert_eq!(module.denies(), [own_number, 0xffff]);

    // Its container comes while nobody can check it. The own form goes on counting, once.
    let signed = by_computer(&to_sign[0]);
    let keys = module.keys.take();
    let answers = module.deliver(&signed);
    assert!(answers.contains(&told(own_number, "waiting: guard_unavailable")));
    assert_eq!(module.denies(), [own_number, 0xffff]);
    let own_denies = |module: &Module| {
        let value = serde_json::to_value(&module.state).unwrap();
        value
            .get("own_denies")
            .map(|own| own.as_array().unwrap().len())
    };
    assert_eq!(own_denies(&module), Some(1));

    module.keys = keys;
    let answers = module.recheck();
    assert!(answers.contains(&told(own_number, "applied")));
    assert_eq!(module.denies(), [own_number, 0xffff]);
    assert_eq!(own_denies(&module), None);
    assert!(module.held().contains(&signed));
}

#[test]
fn a_lift_ends_an_own_deny_before_and_after_it_was_delivered() {
    let mut module = Module::new();
    let (_, own) = module.forbid(vec![no_tools(HAMMER, None)]);
    let to_sign = module.to_sign().remove(0);
    let record = Record::decode(&to_sign.record).unwrap();
    let named = cortexkit_fleet_guard::cortexkit_fleet_records::LiftedDeny {
        deny_id: own.clone(),
        deny_digest: record.canonical_digest().unwrap(),
    };
    let lift = by_device(&lift_record(1, vec![named], NOW), &phone(), None);
    assert_eq!(module.deliver(&lift), [told(1, "applied")]);
    assert_eq!(module.denies(), [0; 0]);
    let answers = module.deliver(&by_computer(&to_sign));
    assert_eq!(answers, [told(1, "applied"), told(number(&own), "removed")]);
    assert_eq!(module.denies(), [0; 0]);
}

#[test]
fn own_records_are_signed_removals_first() {
    let mut module = Module::new();
    let (_, deny) = module.forbid(vec![no_tools(HAMMER, None)]);
    let (_, removal) = module.remove(vec![whole_grant(1)]);
    let to_sign = module.to_sign();
    let listed: Vec<_> = to_sign
        .iter()
        .map(|own| (own.kind, own.id.as_str(), own.payload.is_some()))
        .collect();
    assert_eq!(
        listed,
        [
            (OwnKind::Removal, removal.as_str(), false),
            (OwnKind::Deny, deny.as_str(), true)
        ]
    );
    // Both can be signed and delivered as they are.
    for own in &to_sign {
        module.deliver(&by_computer(own));
    }
    assert_eq!(module.to_sign(), []);
    assert_eq!(module.held().len(), 2);
}

#[test]
fn a_deny_made_here_has_a_scope_and_has_to_be_valid() {
    let module = Module::new();
    let forbid = |rows, scope, fleet: Option<&str>| {
        let mut module = module.clone();
        module.fleet = fleet.map(Into::into);
        let step = module.guard.forbid(
            &module.state,
            Forbid { rows, scope },
            &module.env(),
            &mut module.random(),
        )?;
        module.save(step);
        let own = module.to_sign().remove(0);
        let part =
            |bytes: &[u8]| serde_json::from_slice::<Value>(bytes).unwrap()["computers"].clone();
        assert_eq!(part(&own.record), part(own.payload.as_ref().unwrap()));
        Ok(part(&own.record))
    };
    let rows = || vec![no_tools(HAMMER, None)];
    let here = Some(FLEET);
    assert_eq!(forbid(rows(), Scope::Fleet, here), Ok(json!("fleet")));
    assert_eq!(forbid(rows(), Scope::ThisComputer, here), Ok(json!([HERE])));
    assert_eq!(
        forbid(rows(), Scope::Fleet, None),
        Err(Refusal::NoCurrentFleet)
    );
    let refused = forbid(vec![], Scope::Fleet, here).unwrap_err();
    assert_eq!(refused.to_string(), "deny_invalid at rows");
    assert_eq!(refused.code(), "deny_invalid");
    assert_eq!(refused.class(), Class::Final);
    let nothing = vec![no_tools(HAMMER, Some(&[]))];
    assert_eq!(
        forbid(nothing, Scope::Fleet, here),
        Err(Refusal::DenyInvalid {
            field: "rows[0].actions".into()
        })
    );

    // A random source that repeats itself mustn't overwrite the first deny.
    let mut same = |bytes: &mut [u8]| bytes.fill(1);
    let mut again = |state: &State| {
        let no = Forbid {
            rows: rows(),
            scope: Scope::Fleet,
        };
        module.guard.forbid(state, no, &module.env(), &mut same)
    };
    let first = again(&module.state).unwrap();
    let second = again(&first.state.unwrap());
    assert_eq!(second.unwrap_err(), Refusal::RecordConflict);
}

#[test]
fn another_record_with_the_id_of_an_own_deny_is_a_conflict() {
    let mut module = Module::new();
    let (_, own) = module.forbid(vec![no_tools(HAMMER, None)]);
    let other = DenySpec::new(number(&own), vec![no_tools(SAW, None)]);
    assert_eq!(module.refuses(&other.sign()), "record_conflict");
}

// --- reading ---

#[test]
fn waiting_lists_only_grants_and_record_finds_grants_and_denies() {
    let mut module = Module::new();
    module.deliver(&DenySpec::unread(1).sign());
    module.deliver(&no_hammer(2).sign_with(&lost_phone()));
    module.deliver(&lift(3, &[&no_hammer(9)], NOW));
    module.deliver(&removal(4, vec![whole_grant(9)], NOW));
    module.deliver(&hammer(5).sign_with(&lost_phone()));
    let (_, own) = module.forbid(vec![no_tools(SAW, None)]);
    assert_eq!(module.waiting(), [(5, "signer_unknown".into(), false)]);

    let record = module.record(1).unwrap();
    assert_eq!(record.container, DenySpec::unread(1).sign());
    let digest = DenySpec::unread(1).parts().0.canonical_digest().unwrap();
    assert_eq!(record.digest, digest);
    assert!(record.proven);
    let record = module.record(2).unwrap();
    assert_eq!(record.container, no_hammer(2).sign_with(&lost_phone()));
    assert!(!record.proven);
    assert_eq!(module.record(3), None);
    assert_eq!(module.record(4), None);
    // Nobody has signed this one yet.
    assert_eq!(module.record(number(&own)), None);
}

#[test]
fn a_lifted_deny_can_still_be_read() {
    let (module, deny) = lifted();
    assert_eq!(module.record(1).unwrap().container, deny.sign_here());
}

#[test]
fn removals_denies_lifts_and_grants_are_handed_back_in_this_order() {
    let grants = [6, 1].map(|number| hammer(number).sign());
    let removals = [7, 2].map(|number| removal(number, vec![whole_grant(9)], NOW));
    let denies = [no_hammer(8).sign(), DenySpec::unread(3).sign()];
    let lifts = [9, 4].map(|number| lift(number, &[&no_hammer(8)], NOW));
    let mut module = Module::new();
    // They arrive mixed, and each kind stays in its order of arrival.
    for pair in 0..2 {
        for kind in [&grants, &lifts, &denies, &removals] {
            module.deliver(&kind[pair]);
        }
    }
    // `held` reads pages of two containers, so it also goes from one kind to the next.
    let expected = [removals, denies, lifts, grants].concat();
    assert_eq!(module.held(), expected);
    module.deliver(&removal(10, vec![whole_grant(9)], NOW));
    assert_eq!(module.held().len(), 9);
    // Denies and lifts have no delivery time that could end.
    module.now = NOW + 30 * DAY;
    assert_eq!(module.held()[..2], expected[..2]);
    assert_eq!(module.held()[3..], expected[2..6]);
}

#[test]
fn a_serialized_deny_holds_the_object_that_was_signed() {
    let mut module = Module::new();
    let deny = no_hammer(1);
    module.deliver(&deny.sign());
    module.deliver(&DenySpec::unread(2).sign());
    let value = serde_json::to_value(&module.in_effect).unwrap();
    let signed: Value = serde_json::from_slice(&deny.payload()).unwrap();
    assert_eq!(signed["kind"], "deny-payload/v1");
    assert_eq!(
        value,
        json!({
            "rows": [],
            "denies": [{
                "id": id(1),
                "digest": deny.parts().0.canonical_digest().unwrap(),
                "payload": signed,
            }],
            "unread_denies": [id(2)],
        })
    );
}
