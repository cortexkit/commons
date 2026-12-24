//! Plays `test-vectors/fleet-guard-v1/cases.json`, which other languages can play, too.
//!
//! After a change to the contract, write the file again with
//! `FLEET_GUARD_WRITE_VECTORS=1 cargo test -p cortexkit-fleet-guard --test vectors`, read the
//! difference, and update `SHA256SUMS`.

mod common;

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use common::*;
use cortexkit_fleet_guard::{
    cortexkit_fleet_records::{DeviceKey, KeyBook},
    Answer, Class, Env, Guard, Row, Rules, State, Waiting,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

const PATH: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/test-vectors/fleet-guard-v1/cases.json"
);

#[derive(Serialize, Deserialize)]
struct Vectors {
    schema: String,
    issuer: String,
    machine_id: String,
    fleet_id: String,
    now_ms: u64,
    keys: Keys,
    rules: ToolShed,
    cases: Vec<Case>,
}

#[derive(Serialize, Deserialize)]
struct Keys {
    devices: Vec<Device>,
    computers: Vec<Computer>,
}

#[derive(Serialize, Deserialize)]
struct Device {
    fingerprint: String,
    public_key_b64url: String,
    registered_at_ms: u64,
}

#[derive(Serialize, Deserialize)]
struct Computer {
    box_id: String,
    public_keys_b64url: Vec<String>,
}

#[derive(Serialize, Deserialize)]
struct Case {
    name: String,
    /// Whether the guard has caught up with the fleet before the first step.
    caught_up: bool,
    steps: Vec<Play>,
}

#[derive(Serialize, Deserialize)]
struct Play {
    call: Call,
    /// From this step on, instead of the file's own values.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    now_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    key_book: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    installed: Option<Vec<String>>,
    expected: Value,
    /// Beside `expected` and not in it, so that a reader that compares all of `expected` with
    /// answers and rows still works. Missing where the step is refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    expected_waiting: Option<Value>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Call {
    /// The exact text of the container.
    Deliver(String),
    Recheck,
    CaughtUp {
        fleet_id: Option<String>,
    },
}

fn play(call: Call) -> Play {
    Play {
        call,
        now_ms: None,
        key_book: None,
        installed: None,
        expected: Value::Null,
        expected_waiting: None,
    }
}

fn deliver(container: Vec<u8>) -> Play {
    play(Call::Deliver(String::from_utf8(container).unwrap()))
}

fn cases() -> Vec<Case> {
    let hammer = |number| GrantSpec::new(number, vec![tools(HAMMER, &["tool.look", "tool.use"])]);
    let newer =
        GrantSpec::new(2, vec![tools(HAMMER, &["tool.look"]), folder("/work")]).replacing(&[1]);
    let case = |name: &str, steps| Case {
        name: name.into(),
        caught_up: true,
        steps,
    };
    let mut wrong_word = tools(HAMMER, &["tool.use"]);
    wrong_word.actions[0].label = "Look at the tool".into();
    let mut grouped = tools(HAMMER, &["tool.look"]);
    grouped.groups = vec![group()];
    let mut elsewhere = hammer(1);
    elsewhere.computers = vec![ELSEWHERE.into()];
    let mut other_issuer = hammer(1);
    other_issuer.issuer = "greenhouse".into();
    let mut late = hammer(1);
    late.deliver_until_ms = NOW - 1;
    late.issued_at_ms = NOW - 2;
    let card = sign_card(&[hammer(1), GrantSpec::new(3, vec![folder("/work")])]);
    let genuine_removal = removal(2, vec![whole_grant(1)], NOW);
    let false_removal = forged(&removal(2, vec![whole_grant(9)], NOW));
    let genuine_grant = GrantSpec::new(2, vec![folder("/work")]).sign();
    let false_grant = forged(&GrantSpec::new(2, vec![tools(SAW, &["tool.look"])]).sign());
    let removal_by_stranger = |what| by_device(&removal_record(2, what, NOW), &lost_phone(), None);
    // Both come while the keys can't be read. The refused one comes again once they can.
    let before_the_keys = |first: &[u8], second: &[u8], again: &[u8]| {
        vec![
            deliver(hammer(1).sign()),
            Play {
                key_book: Some(false),
                ..deliver(first.to_vec())
            },
            deliver(second.to_vec()),
            Play {
                key_book: Some(true),
                ..play(Call::Recheck)
            },
            deliver(again.to_vec()),
        ]
    };
    vec![
        case(
            "a grant counts, and a second delivery gets the same answer",
            vec![deliver(hammer(1).sign()), deliver(hammer(1).sign())],
        ),
        case(
            "a removal that came first wins",
            vec![
                deliver(removal(9, vec![whole_grant(1)], NOW)),
                deliver(hammer(1).sign()),
            ],
        ),
        case(
            "a removal by subject leaves the other row",
            vec![
                deliver(newer.sign()),
                deliver(removal(9, vec![whole_subject(HAMMER)], NOW)),
            ],
        ),
        case(
            "a newer grant takes the place of the older one, whichever comes first",
            vec![deliver(newer.sign()), deliver(hammer(1).sign())],
        ),
        case(
            "two grants of one card with one signature",
            card.into_iter().map(deliver).collect(),
        ),
        case(
            "an unknown signer waits",
            vec![deliver(hammer(1).sign_with(&lost_phone()))],
        ),
        case(
            "a missing key book waits and settles",
            vec![
                Play {
                    key_book: Some(false),
                    ..deliver(hammer(1).sign())
                },
                Play {
                    key_book: Some(true),
                    ..play(Call::Recheck)
                },
            ],
        ),
        case(
            "an action group waits",
            vec![deliver(GrantSpec::new(1, vec![grouped]).sign())],
        ),
        case(
            "a package that isn't installed yet",
            vec![
                Play {
                    installed: Some(Vec::new()),
                    ..deliver(hammer(1).sign())
                },
                Play {
                    installed: Some(vec![HAMMER.into()]),
                    ..play(Call::Recheck)
                },
            ],
        ),
        case(
            "a wrong word on the button",
            vec![deliver(GrantSpec::new(1, vec![wrong_word]).sign())],
        ),
        case(
            "a grant that comes after its delivery time",
            vec![deliver(late.sign())],
        ),
        case(
            "a grant ends at its time",
            vec![
                deliver(hammer(1).expiring(NOW + 100).sign()),
                Play {
                    now_ms: Some(NOW + 100),
                    ..play(Call::Recheck)
                },
            ],
        ),
        Case {
            caught_up: false,
            ..case(
                "everything is paused until the guard has caught up with this fleet",
                vec![
                    deliver(hammer(1).sign()),
                    play(Call::CaughtUp { fleet_id: None }),
                    play(Call::CaughtUp {
                        fleet_id: Some(OTHER_FLEET.into()),
                    }),
                    play(Call::CaughtUp {
                        fleet_id: Some(FLEET.into()),
                    }),
                ],
            )
        },
        case(
            "what is refused changes nothing",
            vec![
                deliver(b"{}".to_vec()),
                deliver(other_issuer.sign()),
                deliver(elsewhere.sign()),
                deliver(hammer(1).in_fleet(OTHER_FLEET).sign()),
                deliver(forged(&hammer(1).sign())),
                deliver(hammer(1).sign()),
                deliver(GrantSpec::new(1, vec![folder("/work")]).sign()),
            ],
        ),
        case(
            "a false record that came before the keys doesn't keep a genuine removal out",
            before_the_keys(&false_removal, &genuine_removal, &genuine_removal),
        ),
        case(
            "a false record that came after a genuine removal, but before the keys",
            before_the_keys(&genuine_removal, &false_removal, &false_removal),
        ),
        case(
            "a false record that came before the keys doesn't keep a genuine grant out",
            before_the_keys(&false_grant, &genuine_grant, &genuine_grant),
        ),
        case(
            "a record of an unknown signer gives way only to a proven one",
            vec![
                deliver(removal_by_stranger(vec![whole_grant(9)])),
                deliver(removal_by_stranger(vec![whole_grant(8)])),
                deliver(genuine_removal.clone()),
                deliver(removal_by_stranger(vec![whole_grant(9)])),
            ],
        ),
    ]
}

fn build() -> Vectors {
    let public = public_key(&phone());
    Vectors {
        schema: "fleet-guard-vectors/v1".into(),
        issuer: ToolShed::ISSUER.into(),
        machine_id: HERE.into(),
        fleet_id: FLEET.into(),
        now_ms: NOW,
        keys: Keys {
            devices: vec![Device {
                fingerprint: cortexkit_fleet_guard::cortexkit_fleet_records::fingerprint(&public),
                public_key_b64url: URL_SAFE_NO_PAD.encode(public),
                registered_at_ms: 1,
            }],
            computers: vec![Computer {
                box_id: HERE.into(),
                public_keys_b64url: vec![
                    URL_SAFE_NO_PAD.encode(computer_key().verifying_key().to_bytes())
                ],
            }],
        },
        rules: ToolShed::new(),
        cases: cases(),
    }
}

/// What each step of a case gives, in the form of its `expected` and `expected_waiting`.
fn run(vectors: &Vectors, case: &Case) -> Vec<(Value, Option<Value>)> {
    let mut book = Book::default();
    for device in &vectors.keys.devices {
        book.devices.insert(
            device.fingerprint.clone(),
            DeviceKey {
                public_key: URL_SAFE_NO_PAD.decode(&device.public_key_b64url).unwrap(),
                registered_at_ms: device.registered_at_ms,
                removed_after: None,
            },
        );
    }
    let mut rules = vectors.rules.clone();
    let mut now_ms = vectors.now_ms;
    let mut has_keys = true;
    let mut state = State::default();
    let fleet = vectors.fleet_id.as_str();
    if case.caught_up {
        let env = Env::new(Some(fleet), &vectors.machine_id, None, now_ms);
        let step = Guard::new(rules.clone())
            .records_caught_up(&state, 1, Some(fleet), &env)
            .unwrap();
        state = step.state.unwrap();
    }
    case.steps
        .iter()
        .map(|play| {
            now_ms = play.now_ms.unwrap_or(now_ms);
            has_keys = play.key_book.unwrap_or(has_keys);
            if let Some(installed) = &play.installed {
                rules.installed = installed.clone();
            }
            let guard = Guard::new(rules.clone());
            let keys = has_keys.then_some(&book as &dyn KeyBook);
            let env = Env::new(Some(fleet), &vectors.machine_id, keys, now_ms);
            let step = match &play.call {
                Call::Deliver(container) => {
                    guard.record_deliver(&state, container.as_bytes(), &env)
                }
                Call::Recheck => Ok(guard.recheck(&state, &env)),
                Call::CaughtUp { fleet_id } => {
                    guard.records_caught_up(&state, 1, fleet_id.as_deref(), &env)
                }
            };
            match step {
                Ok(step) => {
                    state = step.state.unwrap_or_else(|| state.clone());
                    let rows = step.in_effect.unwrap().rows;
                    let waiting = guard.waiting(&state, &env);
                    agree(&case.name, &rows, &waiting, &step.answers);
                    let waiting = waiting
                        .iter()
                        .map(|entry| {
                            json!({
                                "id": entry.id,
                                "digest": entry.digest,
                                "reason": entry.reason,
                                "proven": entry.proven,
                            })
                        })
                        .collect();
                    (
                        json!({"answers": step.answers, "rows": rows}),
                        Some(waiting),
                    )
                }
                Err(refusal) => {
                    let class = match refusal.class() {
                        Class::Final => "final",
                        Class::Retry => "retry",
                        _ => unreachable!(),
                    };
                    let refused = json!({"refused": {"code": refusal.code(), "class": class}});
                    (refused, None)
                }
            }
        })
        .collect()
}

/// What waits, what is in effect and what is answered never contradict each other. This
/// compares the three with each other and not with `cases.json`, so a mistake shows also when
/// that file is written anew with wrong results.
fn agree(case: &str, rows: &[Row], waiting: &[Waiting], answers: &[Answer]) {
    for entry in waiting {
        assert!(
            rows.iter()
                .flat_map(|row| &row.grants)
                .all(|grant| grant.id != entry.id),
            "{case}: {} waits and is in effect",
            entry.id
        );
        let answer = answers.iter().find(|a| a.record_id == entry.id).unwrap();
        assert_eq!(answer.reason.as_ref(), Some(&entry.reason), "{case}");
        assert_eq!(answer.record_digest, entry.digest, "{case}");
    }
}

#[test]
fn the_published_cases_give_the_published_results() {
    if std::env::var_os("FLEET_GUARD_WRITE_VECTORS").is_some() {
        let mut vectors = build();
        for index in 0..vectors.cases.len() {
            let results = run(&vectors, &vectors.cases[index]);
            for (play, result) in vectors.cases[index].steps.iter_mut().zip(results) {
                (play.expected, play.expected_waiting) = result;
            }
        }
        let mut text = serde_json::to_string_pretty(&vectors).unwrap();
        text.push('\n');
        std::fs::write(PATH, text).unwrap();
    }
    let vectors: Vectors = serde_json::from_slice(&std::fs::read(PATH).unwrap()).unwrap();
    assert_eq!(vectors.schema, "fleet-guard-vectors/v1");
    assert_eq!(vectors.issuer, ToolShed::ISSUER);
    assert_eq!(vectors.cases.len(), cases().len());
    for case in &vectors.cases {
        let expected: Vec<_> = case
            .steps
            .iter()
            .map(|play| (play.expected.clone(), play.expected_waiting.clone()))
            .collect();
        assert_eq!(run(&vectors, case), expected, "{}", case.name);
    }
}
