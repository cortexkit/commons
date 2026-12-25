//! What a state looks like that holds nothing new: without denies and lifts exactly as 0.2.0
//! wrote it, and with them exactly as 0.3.1 did.

mod common;

use common::*;
use cortexkit_fleet_guard::{Mark, State, Tap};
use serde_json::{json, Value};

/// What 0.2.0 saved at the end of [`everything_from_0_2`], and its mark. This version must not
/// write these files: they show what the older one did.
const STATE: &str = include_str!("fixtures/state-0.2.0.json");
const MARK: &str = include_str!("fixtures/state-0.2.0.mark");

/// What 0.3.1 saved at the end of [`everything_from_0_3`]. The same goes for this file.
const STATE_WITH_DENIES: &str = include_str!("fixtures/state-0.3.1.json");

/// The marks that 0.3.2 gave the states of [`with_denies_checked`] and [`with_a_tap_checked`].
const MARK_WITH_DENIES: &str = "ef85e953121368753f3ef38a504f6c2a31ffda59254761b4c4f1b703efc9362a";
const MARK_WITH_A_TAP: &str = "d845059a47d3fa88379fdbd6094f9e6abe59bb656e196c9da05396699a1b5cb9";

/// Both forms of the phase of a record that 0.3.4 and older let wait for its time. In the states
/// here only removal 7 has it. It's dated less than 48 hours ahead, so it counts now.
const WAITED: &str = r#"{"phase":{"unsettled":"issued_in_future"},"#;
const COUNTS: &str = r#"{"phase":"accepted","#;

/// The state of these steps as the older version saved it, with removal 7 still waiting.
fn as_an_older_version(module: &Module) -> State {
    let text = serde_json::to_string(&module.state).unwrap();
    let removal_7 = format!(r#"\"id\":\"{}\""#, id(7));
    let its_container = text.find(&removal_7).unwrap();
    let its_phase = text[..its_container].rfind(COUNTS).unwrap();
    let (before, after) = text.split_at(its_phase);
    let older = [before, WAITED, &after[COUNTS.len()..]].concat();
    serde_json::from_str(&older).unwrap()
}

/// A state with something in each member and each phase that 0.2.0 knew.
fn everything_from_0_2() -> Module {
    let look = |number| GrantSpec::new(number, vec![tools(HAMMER, &["tool.look"])]);
    let mut module = Module::new();
    module.deliver(&look(1).sign());
    module.deliver(&look(2).replacing(&[1]).sign());
    module.deliver(&look(3).sign());
    module.deliver(&removal(4, vec![whole_grant(3)], NOW));
    // A word that never becomes right, a package that isn't here, and a record dated ahead.
    let mut wrong_word = tools(HAMMER, &["tool.use"]);
    wrong_word.actions[0].label = "Look at the tool".into();
    module.deliver(&GrantSpec::new(5, vec![wrong_word]).sign());
    module.deliver(&GrantSpec::new(6, vec![tools("@example/drill", &["tool.look"])]).sign());
    module.deliver(&removal(7, vec![whole_subject(SAW)], NOW + 400_000));
    // Two containers of one record from a device that nobody knows.
    let waiting = look(8).sign_with(&lost_phone());
    module.deliver(&waiting);
    module.deliver(&[&waiting[..], b"\n"].concat());
    module.keys = None;
    module.deliver(&look(9).sign());
    module.keys = Some(Book::new());

    let answer = module.guard.recheck(&module.state, &module.env()).answers[0].clone();
    module.save(module.guard.answered(&module.state, &answer));
    let (_, own) = module.remove(vec![whole_subject(SAW)]);
    module.save(module.guard.signed(&module.state, &own));
    module.remove(vec![whole_grant(6)]);
    module
}

/// The same with each kind of deny and lift that 0.3.1 knew.
fn everything_from_0_3() -> Module {
    let deny = |number| DenySpec::new(number, vec![no_tools(HAMMER, None)]);
    let mut module = everything_from_0_2();
    module.deliver(&deny(20).sign());
    module.deliver(&lift(21, &[&deny(20)], NOW));
    module.deliver(&DenySpec::unread(22).sign());
    module.deliver(&deny(23).sign_with(&lost_phone()));
    module.forbid(vec![no_tools(SAW, None)]);
    module
}

/// Denies and lifts, all of them checked. Only grants wait for a key.
fn with_denies_checked() -> Module {
    let deny = DenySpec::new(20, vec![no_tools(HAMMER, None)]);
    let mut module = everything_from_0_2();
    module.deliver(&deny.sign());
    module.deliver(&lift(21, &[&deny], NOW));
    module.deliver(&DenySpec::unread(22).sign());
    module.forbid(vec![no_tools(SAW, None)]);
    module
}

/// The same with a grant that counts after a tap and replaces another one.
fn with_a_tap_checked() -> Module {
    let mut module = with_denies_checked();
    module.set_tap(Tap::Allowed);
    let look = GrantSpec::new(24, vec![tools(HAMMER, &["tool.look"])]);
    module.deliver(&look.replacing(&[2]).tap());
    module
}

/// What a state is written as, and the number in it.
fn written(module: &Module) -> (String, u64) {
    let text = serde_json::to_string(&module.state).unwrap();
    let value: Value = serde_json::from_str(&text).unwrap();
    (text, value["format"].as_u64().unwrap())
}

#[test]
fn a_state_of_0_2_loads_and_is_written_and_marked_as_0_2_does() {
    let loaded: State = serde_json::from_str(STATE).unwrap();
    assert_eq!(serde_json::to_string(&loaded).unwrap(), STATE);
    assert_eq!(loaded.mark().unwrap().as_str(), MARK);

    // The same steps end in the same bytes here, except that removal 7 counts.
    let module = everything_from_0_2();
    assert_eq!(module.format(), 1);
    let older = as_an_older_version(&module);
    assert_eq!(serde_json::to_string(&older).unwrap(), STATE);
    assert_eq!(older, loaded);
}

#[test]
fn a_state_with_denies_is_read_and_written_as_0_3_1_does() {
    let loaded: State = serde_json::from_str(STATE_WITH_DENIES).unwrap();
    assert_eq!(serde_json::to_string(&loaded).unwrap(), STATE_WITH_DENIES);
    let module = everything_from_0_3();
    assert_eq!(module.format(), 2);
    let older = as_an_older_version(&module);
    assert_eq!(serde_json::to_string(&older).unwrap(), STATE_WITH_DENIES);
    assert_eq!(older, loaded);
}

#[test]
fn a_state_without_unchecked_removals_denies_and_lifts_is_marked_as_before() {
    for (module, format, mark) in [
        (everything_from_0_2(), 1, MARK),
        (with_denies_checked(), 2, MARK_WITH_DENIES),
        (with_a_tap_checked(), 3, MARK_WITH_A_TAP),
    ] {
        assert_eq!(module.format(), format);
        let older = as_an_older_version(&module);
        assert_eq!(older.mark().unwrap().as_str(), mark);
        // Removal 7 is in the mark once it counts.
        assert_ne!(module.state.mark(), older.mark());
        assert_eq!(reload(&module.state).mark(), module.state.mark());
    }
}

#[test]
fn a_removal_that_an_older_version_let_wait_counts_at_the_first_start_without_a_pause() {
    for (saved, mark) in [(STATE, MARK), (STATE_WITH_DENIES, "")] {
        for keys in [None, Some(Book::new())] {
            let mut module = Module::never_started();
            module.state = serde_json::from_str(saved).unwrap();
            // Of the second state no mark was recorded.
            module.mark_file = Mark::parse(mark).or(module.state.mark());
            module.keys = keys;
            let older = module.state.mark();
            let answers = module.start();
            assert!(answers.contains(&told(7, "applied")), "{answers:?}");
            assert!(!module.guard.paused(&module.state, &module.env()));
            assert_ne!(module.state.mark(), older);
            // The next start finds the new mark and changes nothing.
            let state = module.state.clone();
            module.restart();
            assert_eq!(module.state, state);
        }
    }
}

#[test]
fn each_deny_and_each_lift_gives_the_state_format_2_also_an_unchecked_one() {
    let deny = DenySpec::new(20, vec![no_tools(HAMMER, None)]);
    let changes: [&dyn Fn(&mut Module); 6] = [
        &|module| drop(module.deliver(&deny.sign())),
        &|module| drop(module.deliver(&DenySpec::unread(20).sign())),
        &|module| drop(module.deliver(&lift(21, &[&deny], NOW))),
        &|module| drop(module.forbid(vec![no_tools(HAMMER, None)])),
        &|module| drop(module.deliver(&deny.sign_with(&lost_phone()))),
        &|module| {
            module.keys = None;
            module.deliver(&lift(21, &[&deny], NOW));
        },
    ];
    for change in changes {
        let mut module = everything_from_0_2();
        change(&mut module);
        let (text, format) = written(&module);
        assert_eq!(format, 2);
        reload(&module.state);

        // No version ever wrote a deny into a state of format 1.
        let wrong = text.replacen("\"format\":2", "\"format\":1", 1);
        let error = serde_json::from_str::<State>(&wrong).unwrap_err();
        assert!(error.to_string().contains("is damaged"), "{error}");
    }

    // A deny that turns out to be false leaves no trace, and the number is the old one again.
    let mut module = everything_from_0_2();
    module.keys = None;
    module.deliver(&forged(&deny.sign()));
    assert_eq!(written(&module).1, 2);
    module.keys = Some(Book::new());
    module.recheck();
    assert_eq!(written(&module).1, 1);
}

#[test]
fn the_own_denies_of_a_damaged_state_are_not_read() {
    let mut module = Module::new();
    module.forbid(vec![no_tools(HAMMER, None)]);
    module.remove(vec![whole_grant(1)]);
    let good = serde_json::to_value(&module.state).unwrap();
    let damages: [&dyn Fn(&mut Value); 5] = [
        &|v| {
            drop(
                v["own_denies"][0]
                    .as_object_mut()
                    .unwrap()
                    .remove("payload"),
            )
        },
        &|v| v["own_denies"][0]["payload"] = json!("{}"),
        &|v| v["own_denies"][0]["record"] = json!("{}"),
        &|v| v["own_denies"][0] = v["own_removals"][0].clone(),
        &|v| {
            let twice = v["own_denies"][0].clone();
            v["own_denies"].as_array_mut().unwrap().push(twice);
        },
    ];
    for damage in damages {
        let mut value = good.clone();
        damage(&mut value);
        let error = serde_json::from_value::<State>(value).unwrap_err();
        assert!(error.to_string().contains("is damaged"), "{error}");
    }
}

#[test]
fn the_mark_changes_with_each_deny_and_each_lift_and_not_with_their_order() {
    let deny = DenySpec::new(1, vec![no_tools(HAMMER, None)]);
    let unread = DenySpec::unread(2);
    let containers = [deny.sign(), unread.sign(), lift(3, &[&deny], NOW)];
    let mut module = Module::new();
    let mut marks = vec![module.state.mark()];
    for container in &containers {
        module.deliver(container);
        marks.push(module.state.mark());
    }
    module.forbid(vec![no_tools(SAW, None)]);
    marks.push(module.state.mark());
    for (index, mark) in marks.iter().enumerate() {
        assert!(!marks[..index].contains(mark), "{index}");
    }

    let mut backwards = Module::new();
    backwards.forbid(vec![no_tools(SAW, None)]);
    for container in containers.iter().rev() {
        backwards.deliver(container);
    }
    assert_eq!(backwards.state.mark(), module.state.mark());

    // The signed form of an own deny is no news.
    module.deliver(&by_computer(&module.to_sign()[0]));
    assert_eq!(module.state.mark(), backwards.state.mark());

    // One that nobody could check yet was acknowledged all the same, so it's in the mark, too.
    let before = module.state.mark();
    module.deliver(&DenySpec::unread(4).sign_with(&lost_phone()));
    assert_ne!(module.state.mark(), before);
}
