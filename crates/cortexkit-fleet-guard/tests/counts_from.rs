mod common;

use std::collections::BTreeSet;

use common::*;
use cortexkit_fleet_guard::{
    cingulate_grant::RowInput,
    cortexkit_fleet_records::{encode_container, Computers, Record as WireRecord},
    Cancel, Draft, Env, Refusal, Tap,
};

const LIMIT: u64 = 2 * DAY;
const LATER: u64 = NOW + 100;
const ACTIONS: [&str; 2] = ["tool.look", "tool.use"];

fn draft(rows: Vec<RowInput>) -> Draft {
    Draft::new(rows, vec![HERE.into(), ELSEWHERE.into()], vec![])
}

fn hammer() -> Draft {
    draft(vec![tools(HAMMER, &ACTIONS)])
}

fn ask(module: &Module, draft: &Draft) -> Vec<Option<u64>> {
    module
        .guard
        .counts_from(&module.state, draft, &module.env())
}

fn remove_hammer(module: &mut Module, at: u64) -> Vec<Told> {
    module.deliver(&removal(100, vec![whole_subject(HAMMER)], at))
}

fn remove_action(package: &str, action: &str) -> Cancel {
    Cancel::Subject {
        subject: format!("package:{package}"),
        row_key: Some(row_key(package)),
        action_id: Some(action.into()),
    }
}

fn surviving_actions(module: &Module, draft: &Draft, issued_at_ms: u64) -> Vec<BTreeSet<String>> {
    let mut grant = GrantSpec::new(900, draft.rows.clone());
    grant.computers.clone_from(&draft.computers);
    grant.replaces.clone_from(&draft.replaces);
    grant.issued_at_ms = issued_at_ms;
    let step = module
        .guard
        .record_deliver(&module.state, &grant.sign(), &module.env())
        .unwrap();
    let in_effect = step.in_effect.unwrap();
    draft
        .rows
        .iter()
        .map(|row| {
            let key = row_key(&row.subject.id);
            in_effect
                .rows
                .iter()
                .filter(|row| row.row_key == key && row.grants.iter().any(|g| g.id == grant.id))
                .flat_map(|row| row.actions.iter().map(|action| action.id.clone()))
                .collect()
        })
        .collect()
}

#[test]
fn counts_from_keeps_draft_row_order() {
    let mut module = Module::new();
    module.deliver(&removal(100, vec![whole_subject(SAW)], LATER));
    let draft = draft(vec![tools(SAW, &ACTIONS), tools(HAMMER, &ACTIONS)]);
    assert_eq!(ask(&module, &draft), [Some(LATER), None]);
}

#[test]
fn counts_from_uses_the_later_removal_and_all_actions_survive_at_that_date() {
    let mut module = Module::new();
    module.deliver(&removal(
        100,
        vec![remove_action(HAMMER, ACTIONS[0])],
        LATER,
    ));
    module.deliver(&removal(
        101,
        vec![remove_action(HAMMER, ACTIONS[1])],
        LATER + 1,
    ));
    let draft = hammer();
    let answer = ask(&module, &draft)[0].unwrap();
    assert_eq!(answer, LATER + 1);
    assert_eq!(surviving_actions(&module, &draft, NOW), [BTreeSet::new()]);
    assert_eq!(
        surviving_actions(&module, &draft, answer - 1),
        [BTreeSet::from([ACTIONS[0].into()])]
    );
    assert_eq!(
        surviving_actions(&module, &draft, answer),
        [BTreeSet::from(ACTIONS.map(String::from))]
    );
}

#[test]
fn counts_from_warns_if_even_one_action_would_be_lost() {
    let mut module = Module::new();
    module.deliver(&removal(
        100,
        vec![remove_action(HAMMER, ACTIONS[1])],
        LATER,
    ));
    let draft = hammer();
    assert_eq!(
        surviving_actions(&module, &draft, NOW),
        [BTreeSet::from([ACTIONS[0].into()])]
    );
    assert_eq!(ask(&module, &draft), [Some(LATER)]);
    module
        .guard
        .prepare(draft, &module.env(), &mut module.random())
        .unwrap();
}

#[test]
fn counts_from_keeps_an_own_removal_after_the_clock_is_set_right() {
    let mut module = Module::new();
    let ahead = NOW + LIMIT + 1;
    module.now = ahead;
    module.remove(vec![whole_subject(HAMMER)]);
    module.now = NOW;
    assert_eq!(ask(&module, &hammer()), [Some(ahead)]);
}

#[test]
fn counts_from_keeps_an_accepted_removal_after_the_clock_goes_back() {
    let mut module = Module::new();
    module.now = LATER + LIMIT;
    let at = module.now;
    assert_eq!(remove_hammer(&mut module, at), [told(100, "applied")]);
    module.now = NOW;
    assert_eq!(ask(&module, &hammer()), [Some(at)]);
}

#[test]
fn counts_from_ignores_removals_at_or_before_now() {
    for at in [NOW - 1, NOW] {
        let mut module = Module::new();
        remove_hammer(&mut module, at);
        assert_eq!(ask(&module, &hammer()), [None], "at {at}");
    }
}

#[test]
fn counts_from_ignores_a_removal_that_would_still_wait_for_its_time() {
    let mut module = Module::new();
    let at = NOW + LIMIT + 1;
    assert_eq!(
        remove_hammer(&mut module, at),
        [told(100, "refused: issued_in_future")]
    );
    assert_eq!(ask(&module, &hammer()), [None]);
}

#[test]
fn counts_from_includes_a_waiting_removal_when_the_next_step_would_count_it() {
    let mut module = Module::new();
    let at = NOW + LIMIT + 1;
    remove_hammer(&mut module, at);
    module.now += 1;
    assert_eq!(
        surviving_actions(&module, &hammer(), module.now),
        [BTreeSet::new()]
    );
    module.keys = None;
    assert_eq!(ask(&module, &hammer()), [Some(at)]);
}

#[test]
fn counts_from_ignores_a_removal_that_has_not_been_proven() {
    let mut module = Module::new();
    let keys = module.keys.take();
    assert_eq!(
        remove_hammer(&mut module, LATER),
        [told(100, "waiting: guard_unavailable")]
    );
    assert_eq!(ask(&module, &hammer()), [None]);
    module.keys = keys;
    assert_eq!(ask(&module, &hammer()), [None]);
}

#[test]
fn counts_from_ignores_a_removal_in_another_fleet() {
    let mut module = Module::new();
    module.fleet = Some(OTHER_FLEET.into());
    let mut record = removal_record(100, vec![whole_subject(HAMMER)], LATER);
    let WireRecord::Revoke(revoke) = &mut record else {
        unreachable!()
    };
    revoke.fleet_id = OTHER_FLEET.into();
    module.deliver(&by_device(&record, &phone(), None));
    assert_eq!(ask(&module, &hammer()), [Some(LATER)]);
    module.fleet = Some(FLEET.into());
    assert_eq!(ask(&module, &hammer()), [None]);
}

#[test]
fn counts_from_ignores_a_removal_for_another_computer() {
    let mut module = Module::new();
    let mut record = removal_record(100, vec![whole_subject(HAMMER)], LATER);
    let WireRecord::Revoke(revoke) = &mut record else {
        unreachable!()
    };
    revoke.computers = Computers::Listed(vec![ELSEWHERE.into()]);
    let env = Env::new(Some(FLEET), ELSEWHERE, module.env().keys, NOW);
    let step = module
        .guard
        .record_deliver(&module.state, &by_device(&record, &phone(), None), &env)
        .unwrap();
    module.save(step);
    assert_eq!(
        module.guard.counts_from(
            &module.state,
            &hammer(),
            &Env::new(Some(FLEET), ELSEWHERE, None, NOW)
        ),
        [Some(LATER)]
    );
    assert_eq!(ask(&module, &hammer()), [None]);
}

#[test]
fn counts_from_ignores_a_removal_that_only_names_an_unrelated_grant() {
    let mut module = Module::new();
    module.deliver(&removal(100, vec![whole_grant(1)], LATER));
    let mut draft = hammer();
    draft.replaces.push(id(2));
    assert_eq!(ask(&module, &draft), [None]);
}

#[test]
fn counts_from_includes_a_removal_that_names_a_replaced_grant() {
    let mut module = Module::new();
    module.deliver(&removal(100, vec![whole_grant(1)], LATER));
    let mut draft = hammer();
    draft.replaces.push(id(1));
    assert_eq!(ask(&module, &draft), [Some(LATER)]);
}

#[test]
fn counts_from_follows_replacements_that_the_step_would_accept() {
    let mut module = Module::new();
    let replacement = GrantSpec::new(2, vec![tools(HAMMER, &["tool.look"])]).replacing(&[1]);
    module.deliver(&replacement.tap());
    module.deliver(&removal(100, vec![whole_grant(1)], LATER));
    let mut draft = hammer();
    draft.replaces.push(id(2));
    assert_eq!(ask(&module, &draft), [None]);
    module.tap = Tap::Allowed;
    assert_eq!(ask(&module, &draft), [Some(LATER)]);
    assert_eq!(surviving_actions(&module, &draft, NOW), [BTreeSet::new()]);
}

#[test]
fn counts_from_does_not_consider_denies() {
    let mut module = Module::new();
    let deny = DenySpec::new(100, vec![no_tools(HAMMER, None)]).dated(LATER);
    module.deliver(&deny.sign());
    assert_eq!(module.denied(&using(HAMMER, ACTIONS[0])), Some(100));
    assert_eq!(ask(&module, &hammer()), [None]);
}

#[test]
fn counts_from_is_the_same_without_keys_or_while_paused() {
    let mut module = Module::new();
    remove_hammer(&mut module, LATER);
    assert!(!module.guard.paused(&module.state, &module.env()));
    assert_eq!(ask(&module, &hammer()), [Some(LATER)]);
    module.keys = None;
    assert_eq!(ask(&module, &hammer()), [Some(LATER)]);
    module.mark_file = None;
    module.restart();
    assert!(module.guard.paused(&module.state, &module.env()));
    assert_eq!(ask(&module, &hammer()), [Some(LATER)]);
}

#[test]
fn counts_from_does_not_change_the_state_bytes() {
    let mut module = Module::new();
    let at = NOW + LIMIT + 1;
    remove_hammer(&mut module, at);
    module.now += 1;
    let before = serde_json::to_vec(&module.state).unwrap();
    let id_before = module.random.get();
    assert_eq!(ask(&module, &hammer()), [Some(at)]);
    assert_eq!(serde_json::to_vec(&module.state).unwrap(), before);
    assert_eq!(module.random.get(), id_before);
}

#[test]
fn counts_from_gives_no_times_without_a_current_fleet() {
    let mut module = Module::new();
    remove_hammer(&mut module, LATER);
    module.fleet = None;
    let draft = draft(vec![tools(HAMMER, &ACTIONS), tools(SAW, &ACTIONS)]);
    assert_eq!(ask(&module, &draft), [None, None]);
    assert!(matches!(
        module
            .guard
            .prepare(draft, &module.env(), &mut module.random()),
        Err(Refusal::NoCurrentFleet)
    ));
}

#[test]
fn counts_from_gives_no_times_for_a_draft_not_addressed_here() {
    let mut module = Module::new();
    remove_hammer(&mut module, LATER);
    let mut draft = hammer();
    draft.computers = vec![ELSEWHERE.into()];
    assert_eq!(ask(&module, &draft), [None]);
}

#[test]
fn counts_from_omits_a_row_the_payload_rules_refuse() {
    let mut module = Module::new();
    module.deliver(&removal(
        100,
        vec![whole_subject(HAMMER), whole_subject(SAW)],
        LATER,
    ));
    let mut invalid = tools(HAMMER, &ACTIONS);
    invalid.actions[0].definition_digest = "not-a-digest".into();
    let draft = draft(vec![invalid, tools(SAW, &ACTIONS)]);
    assert_eq!(ask(&module, &draft), [None, Some(LATER)]);
    assert!(matches!(
        module
            .guard
            .prepare(draft, &module.env(), &mut module.random()),
        Err(Refusal::GrantInvalid { .. })
    ));
}

#[test]
fn counts_from_omits_a_row_with_unknown_action_groups() {
    let mut module = Module::new();
    remove_hammer(&mut module, LATER);
    let mut draft = hammer();
    draft.rows[0].groups.push(group());
    assert_eq!(ask(&module, &draft), [None]);
}

#[test]
fn counts_from_agrees_with_surviving_actions_in_many_small_states() {
    let mut pick = picker(7);
    let signer = device(&phone());
    let mut module = Module::new();
    let packages = [HAMMER, SAW];
    let mut saw_time = false;
    let mut saw_none = false;
    for round in 0..200 {
        let mut records = Vec::new();
        for number in 1..=3 {
            let mut grant = GrantSpec::new(number, vec![tools(HAMMER, &ACTIONS)]);
            grant.replaces = (1..number).filter(|_| pick(2) == 0).map(id).collect();
            records.push(("accepted", grant.unsigned()));
        }
        for number in 100..100 + pick(6) {
            let row_key = (pick(2) == 0).then(|| row_key(packages[pick(2) as usize]));
            let action_id = (pick(2) == 0).then(|| ACTIONS[pick(2) as usize].into());
            let cancel = if pick(2) == 0 {
                Cancel::Subject {
                    subject: format!("package:{}", packages[pick(2) as usize]),
                    row_key,
                    action_id,
                }
            } else {
                Cancel::Grant {
                    grant_id: id(1 + pick(4)),
                    row_key,
                    action_id,
                }
            };
            let at = NOW - 2 + pick(8);
            let record = removal_record(number, vec![cancel], at);
            let container = encode_container(&record, &signer, &[0], None).unwrap();
            let phase = if pick(4) == 0 {
                "signer_unknown"
            } else {
                "accepted"
            };
            records.push((phase, container));
        }
        let entries: Vec<_> = records
            .iter()
            .map(|(phase, bytes)| (*phase, bytes.as_slice()))
            .collect();
        module.state = saved(&entries);
        let rows = [SAW, HAMMER].map(|package| tools(package, &ACTIONS[pick(2) as usize..]));
        let mut draft = draft(rows.into());
        draft.replaces = (1..=4).filter(|_| pick(2) == 0).map(id).collect();
        let now = surviving_actions(&module, &draft, NOW);
        let answer = ask(&module, &draft);
        assert_eq!(answer.len(), draft.rows.len());
        for (index, time) in answer.into_iter().enumerate() {
            let all = draft.rows[index]
                .actions
                .iter()
                .map(|action| action.id.clone())
                .collect();
            let case = format!("round {round}, row {index}, answer {time:?}");
            match time {
                Some(at) => {
                    saw_time = true;
                    assert!(at > NOW, "{case}");
                    assert_ne!(now[index], all, "{case}");
                    assert_ne!(
                        surviving_actions(&module, &draft, at - 1)[index],
                        all,
                        "{case}"
                    );
                    assert_eq!(surviving_actions(&module, &draft, at)[index], all, "{case}");
                }
                None => {
                    saw_none = true;
                    assert_eq!(now[index], all, "{case}");
                }
            }
        }
    }
    assert!(saw_time && saw_none);
}
