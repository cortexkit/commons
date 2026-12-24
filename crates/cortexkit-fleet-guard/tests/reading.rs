//! The two operations that only read: `record` and `waiting`.

mod common;

use common::*;
use cortexkit_fleet_guard::{Env, Guard};

fn hammer(number: u64) -> GrantSpec {
    GrantSpec::new(number, vec![tools(HAMMER, &["tool.look"])])
}

fn saw(number: u64) -> GrantSpec {
    GrantSpec::new(number, vec![tools(SAW, &["tool.look"])])
}

/// A shed without the saw.
fn hammer_only() -> Guard<ToolShed> {
    Guard::new(ToolShed {
        installed: vec![HAMMER.into()],
        ..ToolShed::new()
    })
}

#[test]
fn a_record_is_the_delivered_bytes_whatever_became_of_the_grant() {
    // White space around it is allowed, so the bytes differ from a new encoding.
    let spaced = |spec: &GrantSpec| [b" \n", &spec.sign()[..], b"\n"].concat();
    let specs = [
        hammer(1),
        saw(2),
        hammer(3).expiring(NOW + 100),
        saw(4),
        hammer(5).replacing(&[4]),
    ];
    let containers = specs.each_ref().map(spaced);
    let mut module = Module::new();
    let check = |module: &Module| {
        for (spec, container) in specs.iter().zip(&containers) {
            let number = u64::from_str_radix(&spec.id, 16).unwrap();
            let record = module.record(number).unwrap();
            assert_eq!(record.container, *container, "record {number}");
            assert_eq!(record.digest, spec.parts().0.canonical_digest().unwrap());
            assert!(record.proven);
        }
    };
    for container in &containers {
        module.deliver(container);
    }
    module.deliver(&removal(9, vec![whole_grant(2)], NOW));
    check(&module);

    module.now = NOW + DAY + 1;
    module.recheck();
    assert_eq!(
        module.all_answers(),
        [
            told(1, "applied"),
            told(2, "removed"),
            told(3, "expired"),
            told(4, "superseded by 5"),
            told(5, "applied"),
            told(9, "applied"),
        ]
    );
    check(&module);
    module.restart();
    check(&module);
}

#[test]
fn there_is_no_record_of_another_fleet_of_an_unknown_id_or_of_a_removal() {
    let mut module = Module::new();
    module.deliver(&hammer(1).sign());
    module.deliver(&removal(2, vec![whole_grant(9)], NOW));
    let (_, own) = module.remove(vec![whole_grant(9)]);
    assert!(module.record(1).is_some());
    assert_eq!(module.record(2), None);
    assert_eq!(module.record(3), None);
    assert_eq!(
        module.guard.record(&module.state, &own, &module.env()),
        None
    );
    for fleet in [Some(OTHER_FLEET.into()), None, Some(String::new())] {
        module.fleet = fleet;
        assert_eq!(module.record(1), None);
    }
}

#[test]
fn of_several_unchecked_containers_the_first_comes_until_one_is_proven() {
    // The second one is dated ahead: its signature is good, but it doesn't count yet.
    let mut ahead = hammer(1);
    ahead.issued_at_ms = NOW + 400_000;
    for (spec, answer) in [(hammer(1), "applied"), (ahead, "refused: issued_in_future")] {
        let by_stranger = spec.sign_with(&lost_phone());
        let genuine = spec.sign();
        let mut module = Module::new();
        module.keys = None;
        for container in [&by_stranger, &forged(&genuine), &genuine] {
            module.deliver(container);
            let record = module.record(1).unwrap();
            assert_eq!(record.container, by_stranger);
            assert!(!record.proven);
        }
        // An empty key book knows no signer, so it proves nothing.
        module.keys = Some(Book::default());
        module.recheck();
        assert_eq!(module.record(1).unwrap().container, by_stranger);
        assert!(!module.record(1).unwrap().proven);

        module.keys = Some(Book::new());
        assert_eq!(module.recheck(), [told(1, answer)]);
        let record = module.record(1).unwrap();
        assert_eq!(record.container, genuine, "{answer}");
        assert!(record.proven);
        module.restart();
        assert_eq!(module.record(1), Some(record.clone()));

        module.keys = None;
        assert_eq!(module.recheck(), [told(1, answer)]);
        assert_eq!(module.record(1), Some(record), "{answer}");
    }
}

/// One way in which a grant can wait.
struct Cause {
    reason: &'static str,
    proven: bool,
    grant: GrantSpec,
    signed_by: p256::ecdsa::SigningKey,
    /// What is different on this computer while the grant waits.
    surroundings: fn(&mut Module),
}

/// Every line that the contract's table of answers calls "asked again".
fn causes() -> Vec<Cause> {
    let cause = |reason, proven, grant| Cause {
        reason,
        proven,
        grant,
        signed_by: phone(),
        surroundings: |_| {},
    };
    let mut ahead = saw(1);
    ahead.issued_at_ms = NOW + 400_000;
    let mut row = tools(SAW, &["tool.look"]);
    row.groups = vec![group()];
    vec![
        Cause {
            surroundings: |module| module.keys = None,
            ..cause("guard_unavailable", false, saw(1))
        },
        Cause {
            signed_by: lost_phone(),
            ..cause("signer_unknown", false, saw(1))
        },
        cause("issued_in_future", true, ahead),
        cause("guard_unavailable", true, GrantSpec::new(1, vec![row])),
        Cause {
            surroundings: |module| module.guard = hammer_only(),
            ..cause("package_not_installed", true, saw(1))
        },
    ]
}

impl Cause {
    /// The other containers are taken in and proven first.
    fn play(&self, others: &[Vec<u8>], grant: &GrantSpec) -> Module {
        let mut module = Module::new();
        for other in others {
            module.deliver(other);
        }
        (self.surroundings)(&mut module);
        module.deliver(&grant.sign_with(&self.signed_by));
        module
    }

    fn entry(&self) -> (u64, String, bool) {
        (1, self.reason.into(), self.proven)
    }
}

#[test]
fn a_grant_waits_for_each_cause_with_the_reason_of_its_answer() {
    for cause in causes() {
        let mut module = cause.play(&[], &cause.grant);
        assert_eq!(module.waiting(), [cause.entry()]);
        assert_eq!(module.allowed(), [""; 0]);
        let answer = &module.all_answers()[0];
        assert!(answer.1.ends_with(&format!(": {}", cause.reason)));

        let entry = module
            .guard
            .waiting(&module.state, &module.env())
            .pop()
            .unwrap();
        let (record, payload) = cause.grant.parts();
        assert_eq!(entry.payload.canonical_bytes(), payload);
        assert_eq!(entry.digest, record.canonical_digest().unwrap());
        module.restart();
        assert_eq!(module.waiting(), [cause.entry()]);

        // Once the cause is gone it counts, and then it doesn't wait. Only the action group
        // stays: nothing in this version can resolve it.
        let mut book = Book::new();
        book.register(&lost_phone());
        module.keys = Some(book);
        module.guard = Guard::new(ToolShed::new());
        module.now = NOW + 100_000;
        module.recheck();
        if cause.grant.rows[0].groups.is_empty() {
            assert_eq!(module.waiting(), [], "{}", cause.reason);
            assert_eq!(module.allowed().len(), 1);
        } else {
            assert_eq!(module.waiting(), [cause.entry()]);
        }
    }
}

#[test]
fn what_is_removed_replaced_expired_or_not_for_here_does_not_wait() {
    for cause in causes() {
        let reason = cause.reason;
        let gone = removal(8, vec![whole_grant(1)], NOW);
        assert_eq!(cause.play(&[gone], &cause.grant).waiting(), [], "{reason}");
        let newer = hammer(7).replacing(&[1]).sign();
        assert_eq!(cause.play(&[newer], &cause.grant).waiting(), [], "{reason}");

        let mut removed_here = cause.play(&[], &cause.grant);
        removed_here.remove(vec![whole_grant(1)]);
        assert_eq!(removed_here.waiting(), [], "{reason}");

        // Also before the next step has looked at the clock.
        let end = NOW + 500_000;
        let mut expiring = cause.play(&[], &cause.grant.clone().expiring(end));
        expiring.now = end - 1;
        assert_eq!(expiring.waiting(), [cause.entry()]);
        expiring.now = end;
        assert_eq!(expiring.waiting(), [], "{reason}");
        expiring.recheck();
        assert_eq!(expiring.waiting(), [], "{reason}");

        let mut elsewhere = cause.play(&[], &cause.grant);
        let env = Env::new(Some(FLEET), "0000000000000000000000000000000c", None, NOW);
        assert_eq!(elsewhere.guard.waiting(&elsewhere.state, &env), []);
        for fleet in [Some(OTHER_FLEET.into()), None] {
            elsewhere.fleet = fleet;
            assert_eq!(elsewhere.waiting(), [], "{reason}");
        }
        elsewhere.fleet = Some(FLEET.into());
        assert_eq!(elsewhere.waiting(), [cause.entry()]);
    }
}

#[test]
fn what_is_refused_for_good_does_not_wait() {
    let mut too_long = hammer(1);
    too_long.deliver_until_ms = too_long.issued_at_ms + 7 * DAY + 1;
    let mut late = hammer(1);
    late.deliver_until_ms = NOW - 1;
    late.issued_at_ms = NOW - 2;
    let mut wrong_word = tools(HAMMER, &["tool.use"]);
    wrong_word.actions[0].label = "Look at the tool".into();
    for (grant, reason) in [
        (&too_long, "window_too_long"),
        (&late, "window_ended"),
        (&GrantSpec::new(1, vec![wrong_word]), "display_mismatch"),
    ] {
        let mut module = Module::new();
        let answers = module.deliver(&grant.sign());
        assert_eq!(answers, [told(1, &format!("refused: {reason}"))]);
        assert_eq!(module.waiting(), []);
    }

    let mut module = Module::new();
    for key in module.keys.as_mut().unwrap().devices.values_mut() {
        key.removed_after = Some(NOW + 1);
    }
    let answers = module.deliver(&hammer(1).sign());
    assert_eq!(answers, [told(1, "refused: signer_removed")]);
    assert_eq!(module.waiting(), []);
}

#[test]
fn an_unchecked_grant_that_no_key_can_help_does_not_wait() {
    let mut longest = hammer(1);
    longest.deliver_until_ms = longest.issued_at_ms + 7 * DAY;
    let mut too_long = longest.clone();
    too_long.deliver_until_ms += 1;
    for (keys, reason) in [
        (None, "guard_unavailable"),
        (Some(Book::default()), "signer_unknown"),
    ] {
        let mut module = Module::new();
        module.keys = keys;
        let still_waiting = [told(1, &format!("waiting: {reason}"))];
        let mut other = module.clone();
        assert_eq!(other.deliver(&too_long.sign()), still_waiting);
        assert_eq!(other.waiting(), []);

        module.deliver(&longest.sign());
        module.now = longest.deliver_until_ms;
        assert_eq!(module.waiting(), [(1, reason.into(), false)]);
        module.now += 1;
        assert_eq!(module.recheck(), still_waiting);
        assert_eq!(module.waiting(), []);
    }

    // This one is proven, but it will be refused as soon as it's due.
    let mut ahead = hammer(1);
    ahead.issued_at_ms = NOW + 400_000;
    ahead.deliver_until_ms = ahead.issued_at_ms + 7 * DAY + 1;
    let mut module = Module::new();
    let answers = module.deliver(&ahead.sign());
    assert_eq!(answers, [told(1, "refused: issued_in_future")]);
    assert_eq!(module.waiting(), []);
}

#[test]
fn a_grant_waits_again_when_its_rows_stop_making_sense() {
    let mut module = Module::new();
    for number in [3, 1, 2] {
        module.deliver(&saw(number).sign());
    }
    module.deliver(&hammer(4).sign());
    assert_eq!(module.waiting(), []);
    module.guard = hammer_only();
    module.recheck();
    // Sorted by id, not by arrival.
    let waits = |number| (number, "package_not_installed".to_owned(), true);
    assert_eq!(module.waiting(), [waits(1), waits(2), waits(3)]);
    assert_eq!(module.in_effect.rows.len(), 1);
}
