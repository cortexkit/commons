//! One test for each behaviour that `CONTRACT.md` promises.

mod common;

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use common::*;
use cortexkit_fleet_guard::{
    cingulate_grant::{GrantPayload, Holder, RecordFacts},
    cortexkit_fleet_records::{fingerprint, Computers, Record, Setting, SettingSubject},
    Class, Draft, Mark, PageLimit, Refusal, Scope, State, LEFT_OUT_OF_BACKUPS, MARK_FILE,
};
use serde_json::{json, Value};

const LOOK: &str = "agent:agent_example|package:@example/hammer|* tool.look";
const USE: &str = "agent:agent_example|package:@example/hammer|* tool.use";
const SAW_LOOK: &str = "agent:agent_example|package:@example/saw|* tool.look";
const OPEN: &str = "agent:agent_example|ability:folders|folder:/work folder.open";

fn hammer(number: u64) -> GrantSpec {
    GrantSpec::new(number, vec![tools(HAMMER, &["tool.look", "tool.use"])])
}

#[test]
fn a_grant_counts_and_a_removal_takes_its_part_away() {
    let mut module = Module::new();
    let both = GrantSpec::new(1, vec![folder("/work"), tools(HAMMER, &["tool.look"])]);
    assert_eq!(module.deliver(&both.sign()), [told(1, "applied")]);
    assert_eq!(module.allowed(), [OPEN, LOOK]);
    let row = &module.in_effect.rows[1];
    assert_eq!(row.grants[0].id, id(1));
    assert_eq!(
        row.grants[0].digest,
        both.parts().0.canonical_digest().unwrap()
    );

    let only_the_tools = cortexkit_fleet_guard::Cancel::Grant {
        grant_id: id(1),
        row_key: Some(row_key(HAMMER)),
        action_id: None,
    };
    let answers = module.deliver(&removal(2, vec![only_the_tools], NOW));
    assert!(answers.contains(&told(2, "applied")));
    assert_eq!(module.allowed(), [OPEN]);
    module.deliver(&removal(3, vec![whole_grant(1)], NOW));
    assert_eq!(module.allowed(), [""; 0]);
    assert!(module.all_answers().contains(&told(1, "removed")));
}

#[test]
fn a_known_id_with_another_digest_is_a_conflict() {
    let mut module = Module::new();
    module.deliver(&hammer(1).sign());
    let before = module.state.clone();
    let other = GrantSpec::new(1, vec![tools(SAW, &["tool.use"])]);
    assert_eq!(module.refuses(&other.sign()), "record_conflict");
    assert_eq!(
        module.refuses(&removal(1, vec![whole_grant(9)], NOW)),
        "record_conflict"
    );

    // The same goes for the id of a removal that was made here and isn't signed yet.
    let (_, own) = module.remove(vec![whole_grant(9)]);
    let number = u64::from_str_radix(&own, 16).unwrap();
    assert_eq!(module.refuses(&hammer(number).sign()), "record_conflict");
    assert_eq!(module.state.mark().is_some(), before.mark().is_some());
}

#[test]
fn a_record_that_nobody_vouched_for_gives_way_to_a_signed_one() {
    let mut module = Module::new();
    let stranger = GrantSpec::new(1, vec![tools(SAW, &["tool.use"])]).sign_with(&lost_phone());
    assert_eq!(
        module.deliver(&stranger),
        [told(1, "waiting: signer_unknown")]
    );
    // Two that nobody can check: the first one stays, and the second one may come again.
    let second = hammer(1).sign_with(&lost_phone());
    assert_eq!(module.refuses(&second), "record_unsettled");
    assert_eq!(module.deliver(&hammer(1).sign()), [told(1, "applied")]);
    assert_eq!(module.held(), [hammer(1).sign()]);
    assert_eq!(module.refuses(&stranger), "record_conflict");
}

/// Delivers a genuine and a false record under one id while neither can be checked, lets the
/// keys arrive, and delivers both again, as a carrier does after a `retry`. The false one has
/// to be gone in every order. Returns the module for a look at what is allowed.
fn after_the_keys(
    unchecked: &Module,
    book: &Book,
    genuine: &[u8],
    false_one: &[u8],
    genuine_first: bool,
    recheck: bool,
) -> Module {
    let mut module = unchecked.clone();
    let (first, second) = if genuine_first {
        (genuine, false_one)
    } else {
        (false_one, genuine)
    };
    module.deliver(first);
    let refused = module
        .guard
        .record_deliver(&module.state, second, &module.env())
        .unwrap_err();
    assert_eq!(refused, Refusal::RecordUnsettled);
    assert_eq!(refused.class(), Class::Retry);
    module.restart();

    module.keys = Some(book.clone());
    if recheck {
        module.recheck();
    }
    module.deliver(genuine);
    assert!(module.held().contains(&genuine.to_vec()));
    assert!(!module.held().contains(&false_one.to_vec()));
    // Against the proven one it's a conflict for good.
    let refused = module
        .guard
        .record_deliver(&module.state, false_one, &module.env())
        .unwrap_err();
    assert_eq!(refused, Refusal::RecordConflict);
    assert_eq!(refused.class(), Class::Final);
    module
}

#[test]
fn a_false_record_cannot_push_a_genuine_removal_or_grant_aside_before_the_keys_are_there() {
    // The genuine records come from the second phone. Either there's no key book at all, or
    // there's one that doesn't know this phone yet.
    let mut complete = Book::new();
    complete.register(&lost_phone());
    let mut no_book = Module::new();
    no_book.deliver(&hammer(1).sign());
    let unknown_signer = no_book.clone();
    no_book.keys = None;

    // What was proven stays in effect while the keys can't be read.
    no_book.recheck();
    assert_eq!(no_book.allowed(), [LOOK, USE]);

    let genuine_removal = by_device(
        &removal_record(2, vec![whole_grant(1)], NOW),
        &lost_phone(),
        None,
    );
    let harmless = by_device(
        &removal_record(2, vec![whole_grant(9)], NOW),
        &lost_phone(),
        None,
    );
    let genuine_grant = GrantSpec::new(2, vec![folder("/work")]).sign_with(&lost_phone());
    let greedy = GrantSpec::new(2, vec![tools(SAW, &["tool.look"])]).sign_with(&lost_phone());
    // The false ones have other content under the same id and a signature that no key made.
    type Case<'a> = (&'a [u8], [Vec<u8>; 2], &'a [&'a str]);
    let cases: [Case<'_>; 2] = [
        (&genuine_removal, [forged(&harmless), forged(&greedy)], &[]),
        (
            &genuine_grant,
            [forged(&greedy), forged(&harmless)],
            &[OPEN, LOOK, USE],
        ),
    ];
    for unchecked in [&no_book, &unknown_signer] {
        for (genuine, false_ones, allowed) in &cases {
            for false_one in false_ones {
                for genuine_first in [false, true] {
                    for recheck in [false, true] {
                        let module = after_the_keys(
                            unchecked,
                            &complete,
                            genuine,
                            false_one,
                            genuine_first,
                            recheck,
                        );
                        assert_eq!(module.allowed(), *allowed);
                        assert!(module.all_answers().contains(&told(2, "applied")));
                    }
                }
            }
        }
    }
}

#[test]
fn a_false_record_of_a_signer_who_stays_unknown_gives_way_too() {
    // Nothing is wrong with the false one's signature. Only its key is never registered.
    let mut module = Module::new();
    module.deliver(&hammer(1).sign());
    let false_one = by_device(
        &removal_record(2, vec![whole_grant(9)], NOW),
        &lost_phone(),
        None,
    );
    let genuine = removal(2, vec![whole_grant(1)], NOW);
    let book = module.keys.take().unwrap();
    for genuine_first in [false, true] {
        for recheck in [false, true] {
            let after =
                after_the_keys(&module, &book, &genuine, &false_one, genuine_first, recheck);
            assert_eq!(after.allowed(), [""; 0]);
        }
    }
}

#[test]
fn the_cheap_checks_leave_no_trace() {
    let module = Module::new();
    let good = hammer(1);
    let change = |edit: &dyn Fn(&mut GrantSpec)| {
        let mut spec = good.clone();
        edit(&mut spec);
        spec.sign()
    };
    let changed_text = |edit: &dyn Fn(&mut Value)| {
        let mut value: Value = serde_json::from_slice(&good.sign()).unwrap();
        edit(&mut value);
        serde_json::to_vec(&value).unwrap()
    };
    let mut too_long = good.sign();
    too_long.resize(cortexkit_fleet_records::MAX_CONTAINER_BYTES + 1, b' ');
    let setting = by_device(
        &Record::Setting(Setting {
            id: id(1),
            fleet_id: FLEET.into(),
            issuer: "toolshed".into(),
            subject: SettingSubject {
                guard: "toolshed".into(),
                key: "a".into(),
            },
            value_digest: fingerprint(b"1"),
            supersedes: None,
            generation: 1,
            issued_at_ms: NOW,
        }),
        &phone(),
        Some(b"1"),
    );
    let (Record::Grant(mut everywhere), payload) = good.parts() else {
        panic!()
    };
    everywhere.computers = Computers::Fleet;
    let everywhere = by_device(&Record::Grant(everywhere), &phone(), Some(&payload));

    let cases = [
        ("record_undecodable", too_long),
        ("record_undecodable", b"{}".to_vec()),
        ("record_undecodable", vec![0xff]),
        (
            "record_undecodable",
            changed_text(&|value| value["more"] = json!(1)),
        ),
        ("kind_invalid", setting),
        (
            "kind_invalid",
            // A kind that this version doesn't know. Its members are in canonical order.
            changed_text(&|value| value["record"] = json!({"kind": "fleet-unheard-of/v1"})),
        ),
        (
            "issuer_invalid",
            change(&|spec| spec.issuer = "greenhouse".into()),
        ),
        (
            "wrong_computer",
            change(&|spec| spec.computers = vec![ELSEWHERE.into()]),
        ),
        (
            "fleet_mismatch",
            change(&|spec| spec.fleet_id = OTHER_FLEET.into()),
        ),
        ("grant_fleet_scope", everywhere),
        (
            "signer_kind_invalid",
            changed_text(&|value| value["signer"] = json!({"key": "computer", "box_id": HERE})),
        ),
        (
            "payload_mismatch",
            changed_text(&|value| {
                value["payload"] = URL_SAFE_NO_PAD.encode(hammer(2).parts().1).into()
            }),
        ),
        (
            "payload_mismatch",
            changed_text(&|value| {
                value.as_object_mut().unwrap().remove("payload");
            }),
        ),
        ("signature_invalid", forged(&good.sign())),
    ];
    for (code, container) in cases {
        assert_eq!(module.refuses(&container), code);
    }
    let mut homeless = module.clone();
    homeless.fleet = None;
    assert_eq!(homeless.refuses(&good.sign()), "no_current_fleet");
    homeless.fleet = Some(String::new());
    assert_eq!(homeless.refuses(&good.sign()), "no_current_fleet");
}

#[test]
fn refusals_say_whether_another_try_makes_sense() {
    for refusal in [
        Refusal::NoCurrentFleet,
        Refusal::FleetMismatch,
        Refusal::RecordUnsettled,
        Refusal::StateFull,
    ] {
        assert_eq!(refusal.class(), Class::Retry, "{refusal}");
    }
    for refusal in [Refusal::RecordConflict, Refusal::SignatureInvalid] {
        assert_eq!(refusal.class(), Class::Final, "{refusal}");
    }
}

#[test]
fn a_forged_copy_cannot_block_the_genuine_one() {
    let genuine = hammer(1).sign();
    let mut module = Module::new();
    assert_eq!(module.refuses(&forged(&genuine)), "signature_invalid");
    assert_eq!(module.deliver(&genuine), [told(1, "applied")]);

    // Without keys nobody can tell the two apart, so both are kept until somebody can.
    let mut module = Module::new();
    module.keys = None;
    module.deliver(&forged(&genuine));
    module.deliver(&genuine);
    assert_eq!(module.held().len(), 2);
    module.keys = Some(Book::new());
    assert_eq!(module.recheck(), [told(1, "applied")]);
    assert_eq!(module.held(), std::slice::from_ref(&genuine));

    // Only the forged one: with the key nothing of it is left.
    let mut module = Module::new();
    module.keys = None;
    module.deliver(&forged(&genuine));
    module.keys = Some(Book::new());
    assert_eq!(module.recheck(), []);
    assert_eq!(module.held(), Vec::<Vec<u8>>::new());
    assert_eq!(module.deliver(&genuine), [told(1, "applied")]);
}

#[test]
fn the_delivered_bytes_come_back_removals_first_and_then_in_the_order_of_arrival() {
    let mut module = Module::new();
    let mut spaced = b" \n".to_vec();
    spaced.extend(hammer(5).sign());
    spaced.push(b'\n');
    let mut short_lived = GrantSpec::new(4, vec![folder("/work")]);
    short_lived.deliver_until_ms = NOW + 10;
    let taken = removal(3, vec![whole_grant(5)], NOW);
    let card = sign_card(&[
        GrantSpec::new(2, vec![tools(SAW, &["tool.look"])]),
        GrantSpec::new(1, vec![tools(SAW, &["tool.use"])]),
    ]);
    let order = [&taken, &spaced, &short_lived.sign(), &card[0], &card[1]].map(Clone::clone);
    for container in [&order[1], &order[2], &order[0], &order[3], &order[4]] {
        module.deliver(container);
    }
    module.deliver(&taken);
    assert_eq!(module.held(), order);

    // A page can be continued after a restart, and a grant whose time has ended is left out.
    let limit = PageLimit {
        containers: 2,
        bytes: usize::MAX,
    };
    let page = |module: &Module, cursor: Option<&str>, limit| {
        module
            .guard
            .records_held(&module.state, cursor, limit, &module.env())
            .unwrap()
    };
    let first = page(&module, None, limit);
    assert_eq!(first.containers, order[..2]);
    module.restart();
    let second = page(&module, first.next_cursor.as_deref(), limit);
    assert_eq!(second.containers, order[2..4]);
    let third = page(&module, second.next_cursor.as_deref(), limit);
    assert_eq!(third.containers, order[4..]);
    assert_eq!(third.next_cursor, None);

    module.now = NOW + 11;
    assert_eq!(
        module.held(),
        [&order[0], &order[1], &order[3], &order[4]].map(Clone::clone)
    );
    module.now = NOW + 2 * DAY;
    assert_eq!(module.held(), [taken]);

    // A container that's larger than the limit still comes, by itself.
    module.now = NOW;
    let tiny = PageLimit {
        containers: 9,
        bytes: 1,
    };
    assert_eq!(page(&module, None, tiny).containers, order[..1]);
    for wrong in [
        "",
        "1",
        "x.1",
        "0.-1",
        "0.01",
        "00.1",
        "0.+1",
        "0.1.1",
        "4.1",
        "0.18446744073709551615",
    ] {
        assert_eq!(
            module
                .guard
                .records_held(&module.state, Some(wrong), limit, &module.env()),
            Err(Refusal::CursorInvalid),
            "{wrong}"
        );
    }
}

#[test]
fn an_unknown_signer_waits_and_settles_at_a_recheck() {
    let mut module = Module::new();
    let grant = hammer(1).sign_with(&lost_phone());
    assert_eq!(module.deliver(&grant), [told(1, "waiting: signer_unknown")]);
    assert_eq!(module.allowed(), [""; 0]);
    module.restart();
    module.keys.as_mut().unwrap().register(&lost_phone());
    assert_eq!(module.recheck(), [told(1, "applied")]);
    assert_eq!(module.allowed(), [LOOK, USE]);
}

#[test]
fn a_missing_key_book_waits_and_settles_at_a_recheck() {
    let mut module = Module::new();
    module.keys = None;
    module.deliver(&hammer(1).sign());
    module.deliver(&removal(2, vec![whole_grant(1)], NOW));
    assert_eq!(
        module.all_answers(),
        [
            told(1, "waiting: guard_unavailable"),
            told(2, "waiting: guard_unavailable")
        ]
    );
    module.keys = Some(Book::new());
    assert_eq!(module.recheck(), [told(1, "removed"), told(2, "applied")]);

    // Too late: nobody could check the signature while the grant could still be delivered.
    let mut module = Module::new();
    module.keys = None;
    module.deliver(&hammer(1).sign());
    module.now = NOW + DAY + 1;
    module.keys = Some(Book::new());
    assert_eq!(module.recheck(), [told(1, "refused: window_ended")]);
}

#[test]
fn a_group_without_a_vocabulary_waits() {
    let mut row = tools(HAMMER, &["tool.look"]);
    row.groups = vec![group()];
    let mut module = Module::new();
    module.deliver(&hammer(1).sign());
    let grouped = GrantSpec::new(2, vec![row.clone()]).replacing(&[1]);
    assert!(module
        .deliver(&grouped.sign())
        .contains(&told(2, "waiting: guard_unavailable")));
    // Nothing of it counts, not even the action that is known, and it replaces nothing.
    assert_eq!(module.in_effect.rows.len(), 1);
    assert_eq!(module.in_effect.rows[0].grants[0].id, id(1));

    // A row with nothing but a group can still be removed.
    row.actions.clear();
    module.deliver(&GrantSpec::new(3, vec![row.clone()]).sign());
    module.deliver(&removal(4, vec![whole_grant(3)], NOW));
    let answers = module.all_answers();
    assert!(answers.contains(&told(2, "waiting: guard_unavailable")));
    assert!(answers.contains(&told(3, "removed")));

    let refused = module.guard.prepare(
        Draft::new(vec![row], vec![HERE.into()], Vec::new()),
        &module.env(),
        &mut module.random(),
    );
    assert_eq!(refused, Err(Refusal::VocabularyUnknown));
}

#[test]
fn a_removed_device_authorizes_no_grant_but_still_removes() {
    let mut module = Module::new();
    let key = module
        .keys
        .as_mut()
        .unwrap()
        .devices
        .values_mut()
        .next()
        .unwrap();
    key.removed_after = Some(NOW + 1);
    assert_eq!(
        module.deliver(&hammer(1).sign()),
        [told(1, "refused: signer_removed")]
    );
    module.deliver(&removal(2, vec![whole_grant(1)], NOW));
    assert!(module.all_answers().contains(&told(2, "applied")));

    // Another device signed the same record, so the record itself is fine.
    module.keys.as_mut().unwrap().register(&lost_phone());
    let other_copy = GrantSpec::new(3, vec![folder("/work")]);
    module.deliver(&other_copy.sign());
    assert!(module
        .deliver(&other_copy.sign_with(&lost_phone()))
        .contains(&told(3, "applied")));
}

#[test]
fn not_yet_can_become_applied_and_never_is_final() {
    let mut module = Module::new();
    module.guard = cortexkit_fleet_guard::Guard::new(ToolShed {
        installed: Vec::new(),
        ..ToolShed::new()
    });
    module.deliver(&hammer(1).sign());
    assert_eq!(
        module.all_answers(),
        [told(1, "refused: package_not_installed")]
    );
    // It was checked in time, so the package may also come weeks later.
    module.now = NOW + 30 * DAY;
    module.restart();
    module.guard = cortexkit_fleet_guard::Guard::new(ToolShed::new());
    assert_eq!(module.recheck(), [told(1, "applied")]);
    assert_eq!(module.allowed(), [LOOK, USE]);

    let mut module = Module::new();
    let mut row = tools(HAMMER, &["tool.use"]);
    row.actions[0].label = "Look at the tool".into();
    let mut wrong_word = GrantSpec::new(2, vec![row.clone()]);
    wrong_word.replaces = vec![id(1)];
    module.deliver(&hammer(1).sign());
    assert!(module
        .deliver(&wrong_word.sign())
        .contains(&told(2, "refused: display_mismatch")));
    // Even when the module's words become the ones on the button.
    let mut shed = ToolShed::new();
    shed.actions.get_mut("tool.use").unwrap().label = row.actions[0].label.clone();
    module.guard = cortexkit_fleet_guard::Guard::new(shed);
    module.restart();
    module.recheck();
    assert!(module
        .all_answers()
        .contains(&told(2, "refused: display_mismatch")));
}

#[test]
fn replaces_counts_only_once_the_new_grant_does() {
    let mut module = Module::new();
    module.deliver(&hammer(1).sign());
    let newer = GrantSpec::new(2, vec![tools(HAMMER, &["tool.look", "tool.new"])]).replacing(&[1]);
    // This computer has the older package, so it keeps the older permission.
    module.deliver(&newer.sign());
    assert_eq!(
        module.all_answers(),
        [told(1, "applied"), told(2, "refused: definition_unknown")]
    );
    assert_eq!(module.allowed(), [LOOK, USE]);

    let mut updated = ToolShed::new();
    let new = action("tool.new");
    updated.actions.insert(
        new.id,
        Definition {
            definition_digest: new.definition_digest,
            label: new.label,
        },
    );
    let mark = module.state.mark();
    module.guard = cortexkit_fleet_guard::Guard::new(updated);
    assert_eq!(
        module.recheck(),
        [told(1, "superseded by 2"), told(2, "applied")]
    );
    assert_eq!(module.in_effect.rows[0].grants[0].id, id(2));
    // A replacement takes permissions away, too, so a restore from before it has to be noticed.
    assert_ne!(module.state.mark(), mark);

    // The rows stop making sense: the old grant doesn't come back.
    module.guard = cortexkit_fleet_guard::Guard::new(ToolShed::new());
    module.recheck();
    module.restart();
    assert_eq!(
        module.all_answers(),
        [
            told(1, "superseded by 2"),
            told(2, "refused: definition_unknown")
        ]
    );
    assert_eq!(module.allowed(), [""; 0]);
}

#[test]
fn a_grant_ends_at_its_time() {
    let mut module = Module::new();
    module.deliver(&hammer(1).expiring(NOW + 500).sign());
    module.deliver(
        &GrantSpec::new(2, vec![folder("/work")])
            .expiring(NOW + 300)
            .sign(),
    );
    module.deliver(&GrantSpec::new(3, vec![tools(SAW, &["tool.look"])]).sign());
    let next = |module: &Module| module.guard.next_expiry(&module.state, &module.env());
    assert_eq!(next(&module), Some(NOW + 300));
    module.now = NOW + 299;
    module.recheck();
    assert_eq!(module.allowed(), [OPEN, LOOK, USE, SAW_LOOK]);
    module.now = NOW + 300;
    module.recheck();
    assert_eq!(module.allowed(), [LOOK, USE, SAW_LOOK]);
    assert!(module.all_answers().contains(&told(2, "expired")));
    // The one that has passed isn't named again, or a timer would never rest.
    assert_eq!(next(&module), Some(NOW + 500));
    module.now = NOW + 500;
    module.recheck();
    assert_eq!(module.allowed(), [SAW_LOOK]);
    assert_eq!(next(&module), None);
}

#[test]
fn a_record_that_is_dated_ahead_counts_when_its_time_comes() {
    let mut module = Module::new();
    module.deliver(&hammer(1).sign());
    let ahead = removal(2, vec![whole_grant(1)], NOW + 2 * DAY + 100_000);
    assert!(module
        .deliver(&ahead)
        .contains(&told(2, "refused: issued_in_future")));
    let wake = module
        .guard
        .next_expiry(&module.state, &module.env())
        .unwrap();
    assert_eq!(wake, NOW + 100_000);
    module.now = wake;
    module.recheck();
    assert_eq!(module.allowed(), [""; 0]);

    // It carries a good signature, so another record can't push it aside meanwhile.
    let ahead = removal(4, vec![whole_grant(9)], module.now + 2 * DAY + 100_000);
    module.deliver(&ahead);
    assert_eq!(module.refuses(&hammer(4).sign()), "record_conflict");
    module.now += 200_000;
    assert!(module.deliver(&ahead).contains(&told(4, "applied")));

    let mut long = hammer(3);
    long.deliver_until_ms = long.issued_at_ms + 7 * DAY + 1;
    assert!(module
        .deliver(&long.sign())
        .contains(&told(3, "refused: window_too_long")));
}

#[test]
fn a_restored_state_is_paused_until_it_has_caught_up() {
    let mut module = Module::new();
    module.deliver(&hammer(1).sign());
    let backup = module.clone();
    let gone = removal(2, vec![whole_grant(1)], NOW);
    module.deliver(&gone);
    assert_eq!(module.allowed(), [""; 0]);

    // The store comes back from the backup. The mark file wasn't in it.
    module.state = backup.state.clone();
    module.restart();
    let paused = [LOOK, USE].map(|row| format!("{row} (paused)"));
    assert_eq!(module.allowed(), paused);
    assert!(module.guard.paused(&module.state, &module.env()));
    // It stays paused through another start, and through a message about another fleet or
    // about none.
    module.restart();
    module.recheck();
    module.caught_up(None);
    module.caught_up(Some(OTHER_FLEET));
    assert_eq!(module.allowed(), paused);
    module.deliver(&gone);
    module.caught_up(Some(FLEET));
    assert!(!module.guard.paused(&module.state, &module.env()));
    assert_eq!(module.allowed(), [""; 0]);

    // A missing file, a damaged one, and the very first start all pause, too.
    let mut lost_file = backup.clone();
    lost_file.mark_file = None;
    lost_file.restart();
    assert_eq!(lost_file.allowed(), paused);
    let mut first = Module::never_started();
    first.start();
    first.deliver(&hammer(1).sign());
    assert_eq!(first.allowed(), paused);
    // An ordinary start doesn't.
    let mut same = backup;
    same.restart();
    assert_eq!(same.allowed(), [LOOK, USE]);
}

#[test]
fn every_answer_is_given_again_after_a_restore() {
    let mut module = Module::new();
    let step = module
        .guard
        .record_deliver(&module.state, &hammer(1).sign(), &module.env())
        .unwrap();
    let answer = step.answers[0].clone();
    module.save(step);
    // Not taken over yet: it's repeated.
    assert_eq!(module.recheck(), [told(1, "applied")]);
    let taken = module.guard.answered(&module.state, &answer);
    assert_eq!(taken.in_effect, None);
    module.save(taken);
    assert_eq!(module.recheck(), []);
    assert_eq!(module.restart(), []);
    // A second delivery asks for it, so it's answered, and nothing has to be saved.
    let again = module
        .guard
        .record_deliver(&module.state, &hammer(1).sign(), &module.env())
        .unwrap();
    assert_eq!(again.answers, [answer]);
    assert_eq!(again.state, None);

    module.mark_file = None;
    assert_eq!(module.restart(), [told(1, "applied")]);
}

#[test]
fn the_mark_file_holds_one_line_and_stays_out_of_backups() {
    let module = Module::new();
    let mark = module.state.mark().unwrap();
    assert_eq!(Mark::parse(&format!("{mark}\n")), Some(mark.clone()));
    assert_eq!(Mark::parse(&mark.as_str()[1..]), None);
    assert_eq!(Mark::parse(""), None);
    assert_eq!(State::default().mark(), None);
    assert_eq!(LEFT_OUT_OF_BACKUPS, [MARK_FILE]);
}

#[test]
fn records_of_another_fleet_rest_until_it_is_the_current_one_again() {
    let mut module = Module::new();
    module.deliver(&hammer(1).sign());
    let (_, own) = module.remove(vec![whole_subject(SAW)]);

    module.fleet = Some(OTHER_FLEET.into());
    assert_eq!(module.recheck(), []);
    assert_eq!(module.allowed(), [""; 0]);
    assert_eq!(module.held(), Vec::<Vec<u8>>::new());
    assert!(module
        .guard
        .records_to_sign(&module.state, &module.env())
        .is_empty());
    // Back again, removals may have been missed. That holds although nothing of the other
    // fleet was ever caught up with.
    module.fleet = Some(FLEET.into());
    assert_eq!(module.recheck(), [told(1, "applied")]);
    assert_eq!(
        module.allowed(),
        [LOOK, USE].map(|row| format!("{row} (paused)"))
    );
    module.caught_up(Some(FLEET));
    assert_eq!(module.allowed(), [LOOK, USE]);

    // A new fleet is paused until its first catch-up.
    module.fleet = Some(OTHER_FLEET.into());
    let there = GrantSpec::new(2, vec![folder("/work")]).in_fleet(OTHER_FLEET);
    assert_eq!(module.deliver(&there.sign()), [told(2, "applied")]);
    assert_eq!(module.allowed(), [format!("{OPEN} (paused)")]);
    module.caught_up(Some(OTHER_FLEET));
    assert_eq!(module.allowed(), [OPEN]);
    module.fleet = Some(FLEET.into());
    module.recheck();
    assert_eq!(
        module.allowed(),
        [LOOK, USE].map(|row| format!("{row} (paused)"))
    );
    assert_eq!(module.held(), [hammer(1).sign()]);
    assert_eq!(
        module.guard.records_to_sign(&module.state, &module.env())[0].id,
        own
    );
    module.caught_up(Some(FLEET));
    assert_eq!(module.allowed(), [LOOK, USE]);

    // Without a fleet nothing from records counts.
    module.fleet = None;
    assert_eq!(module.recheck(), []);
    assert_eq!(module.allowed(), [""; 0]);
    assert!(!module.guard.paused(&module.state, &module.env()));
}

#[test]
fn a_computer_that_comes_back_to_its_fleet_is_paused_until_it_has_caught_up() {
    let mut module = Module::new();
    module.deliver(&hammer(1).sign());
    assert_eq!(module.allowed(), [LOOK, USE]);

    module.fleet = None;
    module.recheck();
    // The module may restart while the computer is away.
    module.state = serde_json::from_str(&serde_json::to_string(&module.state).unwrap()).unwrap();
    module.fleet = Some(FLEET.into());
    module.recheck();
    assert!(module.guard.paused(&module.state, &module.env()));
    assert_eq!(
        module.allowed(),
        [LOOK, USE].map(|row| format!("{row} (paused)"))
    );

    module.caught_up(Some(FLEET));
    assert_eq!(module.allowed(), [LOOK, USE]);
}

#[test]
fn a_backup_from_before_the_computer_left_its_fleet_starts_a_pause() {
    let mut module = Module::new();
    module.deliver(&hammer(1).sign());
    let backup = module.state.clone();
    let paused = [LOOK, USE].map(|row| format!("{row} (paused)"));

    module.fleet = None;
    module.recheck();
    // The module stored that it has no fleet, so the backup would count only from the moment
    // when the computer comes back.
    let away = module.mark_file.clone();
    module.fleet = Some(FLEET.into());
    module.recheck();
    assert_eq!(module.mark_file, away, "coming back is no new pause");

    module.state = backup.clone();
    module.restart();
    assert_eq!(module.allowed(), paused);

    // Also once it has caught up again, and after each further time away.
    module.caught_up(Some(FLEET));
    let mut backups = vec![backup];
    for _ in 0..2 {
        backups.push(module.state.clone());
        module.fleet = Some(OTHER_FLEET.into());
        module.recheck();
        module.fleet = Some(FLEET.into());
        module.recheck();
        module.caught_up(Some(FLEET));
        assert_eq!(module.allowed(), [LOOK, USE]);
    }
    let file = module.mark_file.clone();
    for old in backups {
        module.state = old;
        module.mark_file = file.clone();
        module.restart();
        assert_eq!(module.allowed(), paused);
    }
}

#[test]
fn a_state_on_another_computer_allows_nothing_there() {
    let mut module = Module::new();
    module.deliver(&hammer(1).sign());
    let stranger = "0000000000000000000000000000000c";
    let env = cortexkit_fleet_guard::Env::new(Some(FLEET), stranger, None, NOW);
    let step = module.guard.recheck(&module.state, &env);
    assert!(step.in_effect.unwrap().rows.is_empty());
    assert!(step.answers.is_empty());
}

#[test]
fn a_removal_made_here_counts_at_once_and_stays_until_it_is_signed() {
    let mut module = Module::new();
    module.deliver(&hammer(1).sign());
    let mark = module.state.mark();
    let (answers, own) = module.remove(vec![whole_grant(1)]);
    // The removal itself is answered only once it was delivered.
    assert_eq!(answers, [told(1, "removed")]);
    assert_eq!(module.allowed(), [""; 0]);
    assert_ne!(module.state.mark(), mark);

    module.restart();
    let to_sign = module.guard.records_to_sign(&module.state, &module.env());
    assert_eq!(to_sign.len(), 1);
    assert_eq!(to_sign[0].id, own);
    let step = module.guard.signed(&module.state, &own);
    assert_eq!(step.in_effect, None);
    module.save(step);
    assert!(module
        .guard
        .records_to_sign(&module.state, &module.env())
        .is_empty());
    // It isn't here in its signed form yet, so it goes on counting by itself.
    module.recheck();
    assert_eq!(module.allowed(), [""; 0]);

    let mark = module.state.mark();
    let signed = by_computer(&to_sign[0]);
    let number = u64::from_str_radix(&own, 16).unwrap();
    assert!(module.deliver(&signed).contains(&told(number, "applied")));
    assert_eq!(module.allowed(), [""; 0]);
    assert!(module.held().contains(&signed));
    let value = serde_json::to_value(&module.state).unwrap();
    assert_eq!(value["own_removals"], json!([]));
    // The same removal in another form is no news.
    assert_eq!(module.state.mark(), mark);
}

#[test]
fn a_removal_can_be_for_this_computer_only_and_has_to_be_valid() {
    let module = Module::new();
    let remove = |what, scope, fleet| {
        let mut module = module.clone();
        module.fleet = fleet;
        let step = module.guard.remove(
            &module.state,
            what,
            scope,
            &module.env(),
            &mut module.random(),
        );
        step.map(|step| {
            let state = step.state.unwrap();
            let record = &module.guard.records_to_sign(&state, &module.env())[0].record;
            serde_json::from_slice::<Value>(record).unwrap()["computers"].clone()
        })
    };
    let fleet = Some(FLEET.to_owned());
    assert_eq!(
        remove(vec![whole_grant(1)], Scope::ThisComputer, fleet.clone()),
        Ok(json!([HERE]))
    );
    assert_eq!(
        remove(vec![whole_grant(1)], Scope::Fleet, fleet.clone()),
        Ok(json!("fleet"))
    );
    assert_eq!(
        remove(vec![], Scope::Fleet, fleet.clone()),
        Err(Refusal::RemovalInvalid)
    );
    assert_eq!(
        remove(vec![whole_subject("")], Scope::Fleet, fleet),
        Err(Refusal::RemovalInvalid)
    );
    assert_eq!(
        remove(vec![whole_grant(1)], Scope::Fleet, None),
        Err(Refusal::NoCurrentFleet)
    );

    // A random source that repeats itself mustn't overwrite the first removal.
    let mut same = |bytes: &mut [u8]| bytes.fill(1);
    let first = module
        .guard
        .remove(
            &module.state,
            vec![whole_grant(1)],
            Scope::Fleet,
            &module.env(),
            &mut same,
        )
        .unwrap();
    let second = module.guard.remove(
        &first.state.unwrap(),
        vec![whole_grant(2)],
        Scope::Fleet,
        &module.env(),
        &mut same,
    );
    assert_eq!(second.unwrap_err(), Refusal::RecordConflict);
}

#[test]
fn a_prepared_grant_can_be_signed_and_delivered() {
    let mut module = Module::new();
    let mut draft = Draft::new(
        vec![tools(HAMMER, &["tool.use", "tool.look"])],
        vec![ELSEWHERE.into(), HERE.into()],
        vec![id(9)],
    );
    draft.expires_at_ms = Some(NOW + 5);
    let prepared = module
        .guard
        .prepare(draft.clone(), &module.env(), &mut module.random())
        .unwrap();
    let record = Record::decode(&prepared.record).unwrap();
    assert_eq!(record.canonical_digest().unwrap(), prepared.digest);
    let Record::Grant(grant) = &record else {
        panic!()
    };
    let Computers::Listed(computers) = &grant.computers else {
        panic!()
    };
    GrantPayload::decode(
        &prepared.payload,
        RecordFacts {
            id: &prepared.id,
            computers,
            payload_digest: &grant.payload_digest,
            issued_at_ms: NOW as i64,
        },
    )
    .unwrap();
    module.deliver(&by_device(&record, &phone(), Some(&prepared.payload)));
    assert_eq!(module.allowed(), [LOOK, USE]);
    assert_eq!(module.in_effect.rows[0].expires_at_ms, Some(NOW + 5));

    draft.rows.clear();
    let refused = module
        .guard
        .prepare(draft.clone(), &module.env(), &mut module.random())
        .unwrap_err();
    assert_eq!(refused.to_string(), "grant_invalid at rows");
    module.fleet = None;
    assert_eq!(
        module
            .guard
            .prepare(draft, &module.env(), &mut module.random()),
        Err(Refusal::NoCurrentFleet)
    );
}

#[test]
fn a_state_with_another_format_is_not_read() {
    let read = |value: &Value| {
        serde_json::from_value::<State>(value.clone())
            .unwrap_err()
            .to_string()
    };
    let mut module = Module::new();
    module.deliver(&hammer(1).sign());
    module.remove(vec![whole_grant(1)]);
    let good = serde_json::to_value(&module.state).unwrap();
    assert_eq!(good["format"], 1);

    let mut newer = good.clone();
    newer["format"] = json!(4);
    // The number decides, whatever else a later version may have written.
    newer["records"] = json!("something else");
    assert_eq!(
        read(&newer),
        "fleet guard state has format 4, but this version reads only 1 to 3"
    );
    let mut none = good.clone();
    none.as_object_mut().unwrap().remove("format");
    assert_eq!(read(&none), "fleet guard state has no format number");

    let damage = |edit: &dyn Fn(&mut Value)| {
        let mut value = good.clone();
        edit(&mut value);
        read(&value)
    };
    let damaged = [
        damage(&|v| v["more"] = json!(1)),
        damage(&|v| v["records"][0]["containers"] = json!([])),
        damage(&|v| v["records"][0]["containers"][0]["container"] = json!("{}")),
        damage(&|v| v["records"][0]["containers"][0]["arrival"] = json!(7)),
        damage(&|v| {
            let twice = v["records"][0].clone();
            v["records"].as_array_mut().unwrap().push(twice);
        }),
        damage(&|v| v["own_removals"][0]["record"] = json!("{}")),
        damage(&|v| {
            let twice = v["own_removals"][0].clone();
            v["own_removals"].as_array_mut().unwrap().push(twice);
        }),
    ];
    for error in damaged {
        assert!(
            error.starts_with("fleet guard state is damaged: "),
            "{error}"
        );
    }
}

#[test]
fn rows_with_one_key_stay_apart_when_they_allow_different_things() {
    let mut module = Module::new();
    module.deliver(
        &GrantSpec::new(1, vec![tools(HAMMER, &["tool.look"])])
            .expiring(NOW + 100)
            .sign(),
    );
    module.deliver(&hammer(2).expiring(NOW + 200).sign());
    let rows = &module.in_effect.rows;
    assert_eq!(rows.len(), 2);
    let of = |action: &str| {
        let row = rows
            .iter()
            .find(|row| row.actions.iter().any(|a| a.id == action))
            .unwrap();
        (row.grants.len(), row.expires_at_ms)
    };
    assert_eq!(of("tool.look"), (2, Some(NOW + 200)));
    assert_eq!(of("tool.use"), (1, Some(NOW + 200)));

    // One grant without an end keeps the action for good.
    module.deliver(&GrantSpec::new(3, vec![tools(HAMMER, &["tool.look"])]).sign());
    let look = module
        .in_effect
        .rows
        .iter()
        .find(|row| row.grants.len() == 3)
        .unwrap();
    assert_eq!(look.expires_at_ms, None);
}

#[test]
fn the_methods_that_a_person_approved_are_not_lost() {
    struct Anything;
    impl cortexkit_fleet_guard::Rules for Anything {
        const ISSUER: &'static str = "toolshed";
        fn review(&self, _: &cortexkit_fleet_guard::Grant) -> cortexkit_fleet_guard::Review {
            cortexkit_fleet_guard::Review::Known
        }
    }
    use cortexkit_fleet_guard::cingulate_grant::{SecretDestination, SecretKind, SubjectKind};
    let mut row = tools(HAMMER, &["tool.use"]);
    row.holder = Holder::Flow {
        machine_id: HERE.into(),
        flow_id: "flow".into(),
        install_id: "install".into(),
        version: 1,
        code_hash: "0".repeat(64),
    };
    row.subject.kind = SubjectKind::Credential;
    row.subject.id = "credential:example".into();
    row.subject.destination = Some(SecretDestination {
        kind: SecretKind::AgentApiKey,
        r#use: json!({
            "host": "api.example.com", "path_prefix": "", "location": "authorization_bearer",
        }),
        machine_id: None,
    });
    row.methods = Some(vec!["GET".into()]);
    let mut writing = row.clone();
    writing.methods = Some(vec!["GET".into(), "POST".into()]);

    let guard = cortexkit_fleet_guard::Guard::new(Anything);
    let module = Module::new();
    let mut state = module.state.clone();
    let mut rows = Vec::new();
    for (number, row) in [(1, row), (2, writing)] {
        let step = guard
            .record_deliver(
                &state,
                &GrantSpec::new(number, vec![row]).sign(),
                &module.env(),
            )
            .unwrap();
        state = step.state.unwrap();
        rows = step.in_effect.unwrap().rows;
    }
    // They have the same row key. Joined, the first grant would allow what only the second does.
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].row_key, rows[1].row_key);
    let mut methods: Vec<_> = rows
        .iter()
        .map(|row| (row.grants[0].id.clone(), row.methods.clone().unwrap().len()))
        .collect();
    methods.sort();
    assert_eq!(methods, [(id(1), 1), (id(2), 2)]);
}
