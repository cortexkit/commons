//! Records that are dated ahead: a removal and a deny count up to 48 hours before their date, and
//! what gives something waits until five minutes before it.

mod common;

use common::*;
use cortexkit_fleet_guard::{State, Step, Tap};
use serde_json::{json, Value};

const MINUTE: u64 = 60_000;
const HOUR: u64 = 60 * MINUTE;
const LOOK: &str = "agent:agent_example|package:@example/hammer|* tool.look";
const TOO_EARLY: &str = "refused: issued_in_future";

fn look(number: u64, issued_at_ms: u64) -> GrantSpec {
    GrantSpec {
        issued_at_ms,
        deliver_until_ms: issued_at_ms + DAY,
        ..GrantSpec::new(number, vec![tools(HAMMER, &["tool.look"])])
    }
}

fn no_hammer(number: u64, issued_at_ms: u64) -> DenySpec {
    DenySpec::new(number, vec![no_tools(HAMMER, None)]).dated(issued_at_ms)
}

fn no_more_hammer(number: u64, issued_at_ms: u64) -> Vec<u8> {
    removal(number, vec![whole_subject(HAMMER)], issued_at_ms)
}

fn next(module: &Module) -> Option<u64> {
    module.guard.next_expiry(&module.state, &module.env())
}

fn answer(module: &Module, number: u64) -> String {
    let answers = module.all_answers();
    let found = answers.into_iter().find(|told| told.0 == number);
    found.unwrap().1
}

#[test]
fn each_kind_counts_from_its_own_limit_on() {
    let old_deny = no_hammer(1, NOW - 1);
    let named = old_deny.clone();
    type Dated = Box<dyn Fn(u64) -> Vec<u8>>;
    let kinds: [(&str, Dated, u64, &str); 8] = [
        (
            "grant",
            Box::new(|at| look(9, at).sign()),
            5 * MINUTE,
            "applied",
        ),
        (
            "tapped grant",
            Box::new(|at| look(9, at).tap()),
            5 * MINUTE,
            "applied",
        ),
        (
            "lift",
            Box::new(move |at| lift(9, &[&named], at)),
            5 * MINUTE,
            "applied",
        ),
        (
            "removal",
            Box::new(|at| no_more_hammer(9, at)),
            48 * HOUR,
            "applied",
        ),
        (
            "removal by a computer",
            Box::new(|at| signed_here(&removal_record(9, vec![whole_grant(8)], at), None)),
            48 * HOUR,
            "applied",
        ),
        (
            "deny",
            Box::new(|at| no_hammer(9, at).sign()),
            48 * HOUR,
            "applied",
        ),
        (
            "deny by a computer",
            Box::new(|at| no_hammer(9, at).sign_here()),
            48 * HOUR,
            "applied",
        ),
        (
            "unread deny",
            Box::new(|at| DenySpec::unread(9).dated(at).sign()),
            48 * HOUR,
            "waiting: guard_unavailable",
        ),
    ];
    for (kind, dated, limit, counts) in kinds {
        let mut before = Module::new();
        before.tap = Tap::Allowed;
        before.deliver(&old_deny.sign());

        for ahead in [5 * MINUTE, limit] {
            let mut module = before.clone();
            module.deliver(&dated(NOW + ahead));
            assert_eq!(answer(&module, 9), counts, "{kind}, {ahead} ms ahead");
            assert_eq!(next(&module), None, "{kind}");
            assert_ne!(module.state, before.state);
        }

        let mut module = before.clone();
        module.deliver(&dated(NOW + limit + 1));
        assert_eq!(answer(&module, 9), TOO_EARLY, "{kind}");
        assert_eq!(module.state.mark(), before.state.mark(), "{kind}");
        assert_eq!(module.in_effect, before.in_effect, "{kind}");
        assert_eq!(next(&module), Some(NOW + 1), "{kind}");
        module.recheck();
        assert_eq!(answer(&module, 9), TOO_EARLY, "{kind}");
        module.now = NOW + 1;
        module.recheck();
        assert_eq!(answer(&module, 9), counts, "{kind}");
        assert_eq!(next(&module), None, "{kind}");
    }
}

/// The module after an older version let these records wait for their time.
fn with_waiting(records: &[(u64, Vec<u8>)]) -> Module {
    let mut module = Module::new();
    module.deliver(&look(1, NOW - 1).sign());
    // The clock was so far behind that this version lets them wait as well.
    module.now = NOW - 3 * DAY;
    for (number, record) in records {
        assert!(module.deliver(record).contains(&told(*number, TOO_EARLY)));
    }
    module.now = NOW;
    assert_eq!(module.allowed(), [LOOK]);
    module
}

#[test]
fn what_an_older_version_let_wait_counts_at_the_first_step_whichever_it_is() {
    let waiting = with_waiting(&[
        (2, no_more_hammer(2, NOW + DAY)),
        (3, no_hammer(3, NOW + 48 * HOUR).sign()),
        (4, no_more_hammer(4, NOW + 48 * HOUR + 1)),
        (5, no_hammer(5, NOW + 48 * HOUR + 1).sign()),
    ]);
    type First = fn(&mut Module);
    let steps: [First; 7] = [
        |module| drop(module.restart()),
        |module| drop(module.recheck()),
        |module| module.caught_up(Some(FLEET)),
        |module| drop(module.deliver(&look(6, NOW).sign())),
        // Deliveries are repeated, so one of the two can also be the first that comes.
        |module| drop(module.deliver(&no_hammer(3, NOW + 48 * HOUR).sign())),
        |module| drop(module.remove(vec![whole_grant(99)])),
        |module| drop(module.forbid(vec![no_tools(SAW, None)])),
    ];
    for (index, step) in steps.into_iter().enumerate() {
        for keys in [None, Some(Book::new())] {
            let mut module = waiting.clone();
            module.state = reload(&module.state);
            module.keys = keys;
            step(&mut module);
            assert_eq!(module.allowed(), [""; 0], "step {index}");
            assert!(module.denies().contains(&3), "step {index}");
            assert!(!module.denies().contains(&5), "step {index}");
            assert!(!module.guard.paused(&module.state, &module.env()));
            let answers = [1, 2, 3, 4, 5].map(|number| answer(&module, number));
            let expected = ["removed", "applied", "applied", TOO_EARLY, TOO_EARLY];
            assert_eq!(answers, expected, "step {index}");
            assert_ne!(module.state.mark(), waiting.state.mark());
        }
    }
}

#[test]
fn a_waiting_no_ends_in_the_same_state_as_one_that_is_delivered_now() {
    let records = [
        (2, no_more_hammer(2, NOW + DAY)),
        (3, no_hammer(3, NOW + DAY).sign()),
    ];
    let mut updated = with_waiting(&records);
    updated.recheck();
    let mut fresh = Module::new();
    fresh.deliver(&look(1, NOW - 1).sign());
    for (_, record) in &records {
        fresh.deliver(record);
    }
    assert_eq!(updated.allowed(), [""; 0]);
    assert_eq!(updated.denies(), [3]);
    assert_eq!(updated.state, fresh.state);
    assert_eq!(updated.in_effect, fresh.in_effect);
}

#[test]
fn a_waiting_no_counts_when_its_time_comes_while_the_keys_are_away() {
    let mut module = with_waiting(&[
        (2, no_more_hammer(2, NOW + 48 * HOUR + 1)),
        (3, no_hammer(3, NOW + 48 * HOUR + 1).sign()),
        (4, look(4, NOW + 48 * HOUR + 1).sign()),
    ]);
    module.keys = None;
    module.recheck();
    assert_eq!(module.allowed(), [LOOK]);
    assert_eq!(next(&module), Some(NOW + 1));
    module.now = NOW + 1;
    module.recheck();
    assert_eq!(module.allowed(), [""; 0]);
    assert_eq!(module.denies(), [3]);
    // The grant goes on waiting for its own time, five minutes before its date.
    assert_eq!(answer(&module, 4), TOO_EARLY);
    assert_eq!(next(&module), Some(NOW + 48 * HOUR + 1 - 5 * MINUTE));
}

#[test]
fn of_several_containers_in_a_state_of_0_1_the_good_one_counts_once_there_are_keys() {
    let good = no_more_hammer(2, NOW + DAY);
    let value = |keys: &[&[u8]]| -> Value {
        let containers: Vec<_> = keys
            .iter()
            .enumerate()
            .map(|(arrival, text)| {
                json!({"arrival": arrival, "container": std::str::from_utf8(text).unwrap()})
            })
            .collect();
        json!({
            "format": 1,
            "next_arrival": 2,
            "caught_up": FLEET,
            "records": [{"phase": {"unsettled": "issued_in_future"}, "containers": containers}],
            "own_removals": [],
        })
    };
    let mut module = Module::new();
    module.state = serde_json::from_value::<State>(value(&[&forged(&good), &good])).unwrap();
    module.keys = None;
    module.recheck();
    assert_eq!(answer(&module, 2), TOO_EARLY);
    module.keys = Some(Book::new());
    module.recheck();
    assert_eq!(answer(&module, 2), "applied");
    assert_eq!(module.held(), [good]);
}

#[test]
fn a_new_allow_from_before_the_date_of_a_removal_is_removed_for_good() {
    let date = NOW + 10 * MINUTE;
    for removal_first in [true, false] {
        let mut module = Module::new();
        module.deliver(&look(1, NOW - 1).sign());
        let again = look(3, NOW).sign();
        let replacing = look(4, NOW).replacing(&[1]).sign();
        let by_id = removal(5, vec![whole_grant(1)], date);
        let mut records = vec![no_more_hammer(2, date), by_id, again, replacing];
        if !removal_first {
            records.reverse();
        }
        for record in &records {
            module.deliver(record);
        }
        for now in [NOW, date - 5 * MINUTE, date, date + DAY] {
            module.now = now;
            module.recheck();
            assert_eq!(module.allowed(), [""; 0]);
            assert_eq!(answer(&module, 3), "removed");
            assert_eq!(answer(&module, 4), "removed");
            // Nothing promises that it will count later.
            assert_eq!(next(&module), None);
            assert_eq!(module.waiting(), []);
        }

        // Allowed at the date of the removal, it counts.
        module.deliver(&look(6, date).sign());
        assert_eq!(answer(&module, 6), "applied");
        assert_eq!(module.allowed(), [LOOK]);
    }

    // The same clock says "no" and then "yes". The "yes" waits, and there's a moment for it.
    let mut module = Module::new();
    module.deliver(&no_more_hammer(2, date));
    module.deliver(&look(3, date).sign());
    assert_eq!(module.waiting(), [(3, "issued_in_future".into(), true)]);
    assert_eq!(next(&module), Some(date - 5 * MINUTE));
    module.now = date - 5 * MINUTE;
    module.recheck();
    assert_eq!(module.allowed(), [LOOK]);
}

#[test]
fn a_no_that_is_dated_ahead_is_in_the_mark_as_soon_as_it_counts() {
    type Signed = fn(u64) -> Vec<u8>;
    let kinds: [Signed; 2] = [|at| no_more_hammer(2, at), |at| no_hammer(2, at).sign()];
    for no in kinds {
        let mut module = Module::new();
        module.deliver(&look(1, NOW - 1).sign());
        let backup = module.state.clone();
        module.deliver(&no(NOW + 48 * HOUR));
        assert_ne!(module.state.mark(), backup.mark());
        module.restart();
        assert!(!module.guard.paused(&module.state, &module.env()));
        // The store comes back from before it, and that is noticed.
        module.state = backup.clone();
        module.restart();
        assert!(module.guard.paused(&module.state, &module.env()));

        // One that still waits comes into the mark with the step that lets it count.
        let mut module = Module::new();
        module.deliver(&no(NOW + 48 * HOUR + 1));
        let waiting = module.state.mark();
        assert_eq!(waiting, Module::new().state.mark());
        module.now = NOW + 1;
        module.restart();
        assert!(!module.guard.paused(&module.state, &module.env()));
        assert_ne!(module.state.mark(), waiting);
    }
}

#[test]
fn the_lift_of_a_deny_that_is_dated_ahead_waits_for_its_own_time() {
    let date = NOW + 10 * MINUTE;
    let deny = no_hammer(1, date);
    for lift_first in [true, false] {
        let mut module = Module::new();
        let mut records = [deny.sign(), lift(2, &[&deny], date)];
        if lift_first {
            records.reverse();
        }
        for record in &records {
            module.deliver(record);
        }
        assert_eq!(module.denies(), [1]);
        // The lift is asked again, and from its date follows until when.
        assert_eq!(
            module.all_answers(),
            [told(1, "applied"), told(2, TOO_EARLY)]
        );
        assert_eq!(next(&module), Some(date - 5 * MINUTE));
        module.now = date - 5 * MINUTE - 1;
        module.recheck();
        assert_eq!(module.denies(), [1]);
        module.now = date - 5 * MINUTE;
        module.recheck();
        assert_eq!(module.denies(), [0; 0]);
        assert_eq!(
            module.all_answers(),
            [told(1, "removed"), told(2, "applied")]
        );
        assert_eq!(next(&module), None);
    }
}

#[test]
fn a_lift_from_before_its_deny_never_ends_it() {
    let date = NOW + 10 * MINUTE;
    let deny = no_hammer(1, date);
    for lift_first in [true, false] {
        let mut module = Module::new();
        let mut records = [deny.sign(), lift(2, &[&deny], date - 1)];
        if lift_first {
            records.reverse();
        }
        for record in &records {
            module.deliver(record);
        }
        module.now = date + 3 * DAY;
        module.recheck();
        assert_eq!(module.denies(), [1]);
        assert_eq!(
            module.all_answers(),
            [told(1, "applied"), told(2, "applied")]
        );
    }
}

#[test]
fn a_no_that_is_said_here_counts_however_far_ahead_the_clock_was() {
    for (ahead, delivered) in [(48 * HOUR, "applied"), (48 * HOUR + 1, TOO_EARLY)] {
        let mut module = Module::new();
        module.deliver(&look(1, NOW - 1).sign());
        module.now = NOW + ahead;
        let (_, gone) = module.remove(vec![whole_subject(HAMMER)]);
        let (_, denied) = module.forbid(vec![no_tools(SAW, None)]);
        let own = [number(&gone), number(&denied)];
        let mark = module.state.mark();
        // The clock is set right, and then the signed containers come back.
        module.now = NOW;
        module.recheck();
        let counts = |module: &Module| {
            assert_eq!(module.allowed(), [""; 0]);
            assert_eq!(module.denies(), [own[1]]);
            assert_eq!(module.state.mark(), mark);
        };
        counts(&module);
        for record in module.to_sign() {
            module.deliver(&by_computer(&record));
            counts(&module);
        }
        assert_eq!(own.map(|number| answer(&module, number)), [delivered; 2]);

        module.now = NOW + 1;
        let step: Step<()> = module.guard.recheck(&module.state, &module.env());
        module.save(step);
        counts(&module);
        assert_eq!(own.map(|number| answer(&module, number)), ["applied"; 2]);
        // Only the signed containers are left.
        assert_eq!(module.to_sign(), []);
    }
}
