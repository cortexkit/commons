//! Plays the published cases in `test-vectors`, which other languages can play, too:
//! `fleet-guard-v1` with grants and removals, `fleet-guard-deny-v1` with denies and lifts, and
//! `fleet-guard-tap-v1` with grants that a person gave with a tap, and `fleet-guard-hold-v1`
//! with the first book, a hold and its recovery inventory.
//!
//! After a change to the contract, write the files again with
//! `FLEET_GUARD_WRITE_VECTORS=1 cargo test -p cortexkit-fleet-guard --test vectors`, read the
//! difference, and update `SHA256SUMS`.

mod common;

use std::collections::BTreeMap;

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use common::*;
use cortexkit_fleet_guard::{
    cingulate_grant::{
        canonicalize, AccessRequest, DenyComputers, DenyPayload, DenyRecordFacts, DenyRowInput,
        RequestedResource, RequestedSubject, ResourceKind, SubjectKind,
    },
    cortexkit_fleet_records::{fingerprint, DeviceKey, KeyBook},
    Answer, CarrierBook, Class, Env, Forbid, Guard, InEffect, InventoryPage, OwnKind, PageLimit,
    RecordToSign, Refusal, Row, Rules, Scope, State, Step, Tap, Waiting,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

const GRANTS: &str = "fleet-guard-vectors/v1";
const DENIES: &str = "fleet-guard-deny-vectors/v1";
const TAPS: &str = "fleet-guard-tap-vectors/v1";
const HOLDS: &str = "fleet-guard-hold-vectors/v1";

#[derive(Serialize, Deserialize)]
struct Vectors {
    schema: String,
    issuer: String,
    machine_id: String,
    fleet_id: String,
    now_ms: u64,
    keys: Keys,
    rules: ToolShed,
    /// What agents are about to do. Each step says which deny stands against each of them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    requests: Option<BTreeMap<String, Request>>,
    cases: Vec<Case>,
}

#[derive(Serialize, Deserialize)]
struct Request {
    agent_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    project_root: Option<String>,
    subject: Named,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    resource: Option<Keyed>,
    action_id: String,
}

#[derive(Serialize, Deserialize)]
struct Named {
    kind: String,
    id: String,
}

#[derive(Serialize, Deserialize)]
struct Keyed {
    kind: String,
    key: String,
}

impl Request {
    fn as_asked(&self) -> AccessRequest<'_> {
        AccessRequest {
            agent_id: &self.agent_id,
            project_root: self.project_root.as_deref(),
            subject: RequestedSubject {
                kind: match self.subject.kind.as_str() {
                    "package" => SubjectKind::Package,
                    "ability" => SubjectKind::Ability,
                    other => panic!("{other}"),
                },
                id: &self.subject.id,
            },
            resource: self.resource.as_ref().map(|resource| {
                assert_eq!(resource.kind, "folder");
                RequestedResource {
                    kind: ResourceKind::Folder,
                    key: &resource.key,
                }
            }),
            action_id: &self.action_id,
        }
    }
}

#[derive(Serialize, Deserialize)]
struct Keys {
    devices: Vec<Device>,
    /// The second keys, which sign after a tap.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    tap_devices: Vec<Device>,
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
    /// Fingerprint of a device, and the time at which the key book says that it was removed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    removed: Option<BTreeMap<String, u64>>,
    /// The computer's setting for permissions that were given with a tap.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tap: Option<String>,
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
    Opened,
    KeyBook(Value),
    Inventory {
        after_previous_page: bool,
        containers: usize,
        bytes: usize,
    },
    CaughtUp {
        fleet_id: Option<String>,
    },
    /// A person says "Don't allow" on this computer.
    Forbid {
        /// In the form that the payload has them.
        rows: Value,
        scope: String,
        /// The 16 bytes that the random source gives for the id.
        random_hex: String,
    },
}

fn play(call: Call) -> Play {
    Play {
        call,
        now_ms: None,
        key_book: None,
        installed: None,
        removed: None,
        tap: None,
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

/// The phone's removal, as the key book tells it from this step on.
fn removed_at(at_ms: u64, play: Play) -> Play {
    let phone = fingerprint(&public_key(&phone()));
    Play {
        removed: Some([(phone, at_ms)].into()),
        ..play
    }
}

fn deny_cases() -> Vec<Case> {
    let hammer = GrantSpec::new(1, vec![tools(HAMMER, &["tool.look", "tool.use"])]).sign();
    let no_use = |number| DenySpec::new(number, vec![no_tools(HAMMER, Some(&["tool.use"]))]);
    let deny = no_use(2);
    let unread = DenySpec::unread(2);
    let case = |name: &str, steps| Case {
        name: name.into(),
        caught_up: true,
        steps,
    };
    let project = DenySpec::new(
        5,
        vec![DenyRowInput {
            holder: cortexkit_fleet_guard::cingulate_grant::DenyHolder::Project {
                project_root: "/work".into(),
            },
            ..no_tools(HAMMER, None)
        }],
    );
    let mut lookalike = no_use(2);
    lookalike.rows = vec![no_tools(SAW, None)];
    let by_two = lift_record(3, vec![deny.named()], NOW);
    // The own deny of the last cases, and what the computer and a device sign for it.
    let mut module = Module::never_started();
    module.random.set(0xaaff);
    module.forbid(vec![no_tools(HAMMER, None)]);
    let own = module.to_sign().remove(0);
    let own_record =
        cortexkit_fleet_guard::cortexkit_fleet_records::Record::decode(&own.record).unwrap();
    let own_named = cortexkit_fleet_guard::cortexkit_fleet_records::LiftedDeny {
        deny_id: own.id.clone(),
        deny_digest: own_record.canonical_digest().unwrap(),
    };
    let own_payload: Value = serde_json::from_slice(own.payload.as_ref().unwrap()).unwrap();
    let forbid = || {
        play(Call::Forbid {
            rows: own_payload["rows"].clone(),
            scope: "fleet".into(),
            random_hex: own.id.clone(),
        })
    };
    vec![
        case(
            "a deny wins over a grant, and its lift ends it",
            vec![
                deliver(hammer.clone()),
                deliver(deny.sign()),
                deliver(lift(3, &[&deny], NOW)),
            ],
        ),
        case(
            "a deny that came first wins over a later grant, too",
            vec![deliver(deny.sign()), deliver(hammer.clone())],
        ),
        case(
            "a lift that came before its deny",
            vec![deliver(lift(3, &[&deny], NOW)), deliver(deny.sign())],
        ),
        case(
            "after a lift, a new deny forbids the same again, and the old one stays lifted",
            vec![
                deliver(deny.sign()),
                deliver(lift(3, &[&deny], NOW)),
                deliver(no_use(4).sign()),
                deliver(deny.sign()),
            ],
        ),
        case(
            "a lift that is dated before the deny, and one that names another digest",
            vec![
                deliver(deny.sign()),
                deliver(lift(3, &[&deny], deny.issued_at_ms - 1)),
                deliver(lift(4, &[&lookalike], NOW)),
            ],
        ),
        case(
            "a lift from a device that turns out to have been removed before",
            vec![
                deliver(deny.sign_here()),
                deliver(lift(3, &[&deny], NOW)),
                removed_at(NOW, play(Call::Recheck)),
            ],
        ),
        case(
            "a lift from before the removal of its device goes on",
            vec![
                deliver(deny.sign_here()),
                deliver(lift(3, &[&deny], NOW)),
                removed_at(NOW + 1, play(Call::Recheck)),
            ],
        ),
        case(
            "without a key book the last result about a lift stays",
            vec![
                deliver(deny.sign_here()),
                deliver(lift(3, &[&deny], NOW)),
                Play {
                    key_book: Some(false),
                    ..removed_at(NOW, play(Call::Recheck))
                },
                Play {
                    key_book: Some(true),
                    ..play(Call::Recheck)
                },
            ],
        ),
        case(
            "of a lift with two signers the first stays, and the other one can come again",
            vec![
                deliver(deny.sign_here()),
                deliver(by_device(&by_two, &phone(), None)),
                deliver(by_device(&by_two, &lost_phone(), None)),
                removed_at(NOW, play(Call::Recheck)),
                deliver(by_device(&by_two, &lost_phone(), None)),
            ],
        ),
        case(
            "a removed device still denies",
            vec![removed_at(NOW - 5_000, deliver(deny.sign()))],
        ),
        case(
            "a deny with a kind of resource that this version doesn't know, and its lift",
            vec![
                deliver(hammer.clone()),
                deliver(unread.sign()),
                deliver(lift(3, &[&unread], NOW)),
            ],
        ),
        Case {
            caught_up: false,
            ..case(
                "a pause stops permissions and not a deny",
                vec![
                    deliver(hammer.clone()),
                    deliver(deny.sign()),
                    play(Call::CaughtUp {
                        fleet_id: Some(FLEET.into()),
                    }),
                ],
            )
        },
        case(
            "a deny that surely covers a request is named before one that only could",
            vec![deliver(project.sign()), deliver(no_use(6).sign())],
        ),
        case(
            "what is refused changes nothing",
            vec![
                deliver(signed_here(&by_two, None)),
                deliver(forged(&deny.sign())),
                deliver(by_device(
                    &deny.parts().0,
                    &phone(),
                    Some(&no_use(4).payload()),
                )),
                deliver(deny.sign()),
                deliver(lookalike.sign()),
            ],
        ),
        case(
            "a false deny that came before the keys doesn't keep the genuine one out",
            vec![
                Play {
                    key_book: Some(false),
                    ..deliver(forged(&lookalike.sign()))
                },
                deliver(deny.sign()),
                Play {
                    key_book: Some(true),
                    ..play(Call::Recheck)
                },
                deliver(deny.sign()),
            ],
        ),
        case(
            "a deny that is said here counts at once, and once after its delivery",
            vec![deliver(hammer), forbid(), deliver(by_computer(&own))],
        ),
        case(
            "a lift ends a deny that was said here",
            vec![
                forbid(),
                deliver(by_device(
                    &lift_record(3, vec![own_named], NOW),
                    &phone(),
                    None,
                )),
                deliver(by_computer(&own)),
            ],
        ),
    ]
}

fn tap_cases() -> Vec<Case> {
    let hammer = GrantSpec::new(1, vec![tools(HAMMER, &["tool.look", "tool.use"])]);
    let not_everyday = GrantSpec::new(1, vec![tools(HAMMER, &["tool.look"]), folder("/work")]);
    let newer = GrantSpec::new(2, vec![tools(SAW, &["tool.look"])]).replacing(&[1]);
    let after_the_delivery = hammer.deliver_until_ms + 1;
    let case = |name: &str, steps| Case {
        name: name.into(),
        caught_up: true,
        steps,
    };
    let set = |tap: &str, play: Play| Play {
        tap: Some(tap.into()),
        ..play
    };
    let recheck = || play(Call::Recheck);
    let keys = |there, play: Play| Play {
        key_book: Some(there),
        ..play
    };
    let removed = |at_ms: u64, play: Play| {
        let both = [phone(), tap_key()].map(|key| (fingerprint(&public_key(&key)), at_ms));
        Play {
            removed: Some(both.into()),
            ..play
        }
    };
    let card = sign_card_with(&[hammer.clone(), newer.clone()], &tap_key());
    vec![
        case(
            "an everyday grant counts where a tap is enough",
            vec![set("allowed", deliver(hammer.tap()))],
        ),
        case(
            "an everyday grant waits where the person has to be checked, and the same record with \
             the first key's signature counts",
            vec![
                set("needs_check", deliver(hammer.tap())),
                deliver(hammer.sign()),
                deliver(hammer.tap()),
            ],
        ),
        case(
            "a grant waits while the setting can't be read",
            vec![
                deliver(hammer.tap()),
                set("needs_check", recheck()),
                set("unknown", recheck()),
            ],
        ),
        case(
            "a grant that isn't everyday waits for a later version, whatever the setting says",
            vec![
                set("allowed", deliver(not_everyday.tap())),
                set("needs_check", recheck()),
                set("unknown", recheck()),
            ],
        ),
        case(
            "a waiting grant counts when the setting changes, also after its delivery time",
            vec![
                set("needs_check", deliver(hammer.tap())),
                Play {
                    now_ms: Some(after_the_delivery),
                    ..set("allowed", recheck())
                },
            ],
        ),
        case(
            "a stricter setting takes nothing away that counts already",
            vec![
                set("allowed", deliver(hammer.tap())),
                set("needs_check", recheck()),
                set("unknown", deliver(hammer.tap())),
            ],
        ),
        case(
            "a grant replaces another one from the step on that accepts it",
            vec![
                deliver(hammer.sign()),
                set("needs_check", deliver(newer.tap())),
                set("allowed", recheck()),
                set("needs_check", recheck()),
            ],
        ),
        case(
            "the first key's container takes the place of a tapped one that counts",
            vec![
                set("allowed", deliver(hammer.tap())),
                set("needs_check", deliver(hammer.sign())),
            ],
        ),
        case(
            "the first key's container comes while the keys can't be read",
            vec![
                set("needs_check", deliver(hammer.tap())),
                keys(false, deliver(hammer.sign())),
                keys(true, recheck()),
            ],
        ),
        case(
            "both containers come before the keys",
            vec![
                keys(false, set("needs_check", deliver(hammer.tap()))),
                deliver(hammer.sign()),
                keys(true, recheck()),
            ],
        ),
        case(
            "the first key's container comes after the delivery time",
            vec![
                set("needs_check", deliver(hammer.tap())),
                Play {
                    now_ms: Some(after_the_delivery),
                    ..deliver(hammer.sign())
                },
            ],
        ),
        case(
            "what the module says comes before what a tapped grant waits for",
            vec![
                Play {
                    installed: Some(Vec::new()),
                    ..set("needs_check", deliver(hammer.tap()))
                },
                Play {
                    installed: Some(vec![HAMMER.into()]),
                    ..recheck()
                },
                deliver(removal(9, vec![whole_grant(1)], NOW)),
            ],
        ),
        case(
            "a second key signs no removal and no list of grants",
            vec![
                set(
                    "allowed",
                    deliver(GrantSpec::new(5, hammer.rows.clone()).sign()),
                ),
                deliver(by_device(
                    &removal_record(9, vec![whole_grant(5)], NOW),
                    &tap_key(),
                    None,
                )),
                deliver(card[0].clone()),
            ],
        ),
        case(
            "a device that was removed after it signed, with both its keys",
            vec![set("allowed", removed(NOW + 1, deliver(hammer.tap())))],
        ),
        case(
            "a device that had been removed before the date of the grant",
            vec![set("allowed", removed(NOW - 5_000, deliver(hammer.tap())))],
        ),
        case(
            "a grant that was proven before its device was removed goes on",
            vec![
                set("needs_check", deliver(hammer.tap())),
                removed(NOW, set("allowed", recheck())),
            ],
        ),
    ]
}

fn requests() -> BTreeMap<String, Request> {
    let using = |package: &str, action_id: &str| Request {
        agent_id: "agent_example".into(),
        project_root: Some("/work".into()),
        subject: Named {
            kind: "package".into(),
            id: package.into(),
        },
        resource: None,
        action_id: action_id.into(),
    };
    let open = Request {
        subject: Named {
            kind: "ability".into(),
            id: "folders".into(),
        },
        resource: Some(Keyed {
            kind: "folder".into(),
            key: "/work".into(),
        }),
        ..using(HAMMER, "folder.open")
    };
    let no_project = Request {
        project_root: None,
        ..using(HAMMER, "tool.use")
    };
    [
        ("look at the hammer", using(HAMMER, "tool.look")),
        ("open the folder", open),
        ("use the hammer", using(HAMMER, "tool.use")),
        ("use the hammer, in no known project", no_project),
        ("use the saw", using(SAW, "tool.use")),
    ]
    .map(|(name, request)| (name.into(), request))
    .into()
}

fn hold_cases(keys: &Keys) -> Vec<Case> {
    let mut book = serde_json::to_value(keys).unwrap();
    book["box_id"] = json!(HERE);
    let partial = book.clone();
    book["fleet_id"] = json!(FLEET);
    let mut hold = book.clone();
    hold["hold"] = json!("recovery-one");
    let catch_up = || {
        play(Call::CaughtUp {
            fleet_id: Some(FLEET.into()),
        })
    };
    let inventory = |after_previous_page| {
        play(Call::Inventory {
            after_previous_page,
            containers: 1,
            bytes: 65_536,
        })
    };
    let grant =
        |number| deliver(GrantSpec::new(number, vec![tools(HAMMER, &["tool.look"])]).sign());
    let no = || deliver(DenySpec::new(9, vec![no_tools(SAW, None)]).sign());
    vec![
        Case {
            name: "a proven permission waits for the fleet answer of the first book, but a deny counts".into(),
            caught_up: false,
            steps: vec![
                play(Call::Opened), play(Call::KeyBook(book.clone())), catch_up(), grant(1), no(),
                play(Call::Opened), play(Call::KeyBook(partial)), play(Call::KeyBook(book.clone())),
            ],
        },
        Case {
            name: "a hold on the first book persists and needs another catch-up after it ends".into(),
            caught_up: false,
            steps: vec![
                play(Call::Opened), play(Call::KeyBook(book.clone())), catch_up(), grant(1),
                play(Call::Opened), play(Call::KeyBook(hold.clone())), catch_up(),
                play(Call::KeyBook(book.clone())), catch_up(),
            ],
        },
        Case {
            name: "the inventory pages share a snapshot until a container arrives".into(),
            caught_up: false,
            steps: vec![
                play(Call::Opened), play(Call::KeyBook(hold)), grant(1), no(),
                inventory(false), inventory(true), inventory(false), grant(2), inventory(true),
            ],
        },
    ]
}

fn build(schema: &str) -> Vectors {
    let denies = schema == DENIES;
    // The cases without denies need a device that signs and isn't in the key book.
    let phones = if denies {
        vec![phone(), lost_phone()]
    } else {
        vec![phone()]
    };
    let registered = |key: &p256::ecdsa::SigningKey| {
        let public = public_key(key);
        Device {
            fingerprint: fingerprint(&public),
            public_key_b64url: URL_SAFE_NO_PAD.encode(public),
            registered_at_ms: 1,
        }
    };
    let mut vectors = Vectors {
        schema: schema.into(),
        issuer: ToolShed::ISSUER.into(),
        machine_id: HERE.into(),
        fleet_id: FLEET.into(),
        now_ms: NOW,
        keys: Keys {
            devices: phones.iter().map(registered).collect(),
            tap_devices: if schema == TAPS {
                vec![registered(&tap_key())]
            } else {
                Vec::new()
            },
            computers: vec![Computer {
                box_id: HERE.into(),
                public_keys_b64url: vec![
                    URL_SAFE_NO_PAD.encode(computer_key().verifying_key().to_bytes())
                ],
            }],
        },
        rules: ToolShed::new(),
        requests: denies.then(requests),
        cases: match schema {
            DENIES => deny_cases(),
            TAPS => tap_cases(),
            HOLDS => Vec::new(),
            _ => cases(),
        },
    };
    if schema == HOLDS {
        vectors.cases = hold_cases(&vectors.keys);
    }
    vectors
}

/// Reads rows in the form of a payload by putting them into one.
fn rows_to_forbid(rows: &Value) -> Vec<DenyRowInput> {
    let payload = canonicalize(
        &serde_json::to_vec(&json!({
            "kind": "deny-payload/v1",
            "deny_id": id(0),
            "issuer": ToolShed::ISSUER,
            "computers": "fleet",
            "rows": rows,
        }))
        .unwrap(),
    )
    .unwrap();
    let facts = DenyRecordFacts {
        id: &id(0),
        issuer: ToolShed::ISSUER,
        computers: &DenyComputers::Fleet,
        payload_digest: &fingerprint(&payload),
    };
    DenyPayload::decode(&payload, facts)
        .unwrap()
        .rows()
        .iter()
        .map(|row| DenyRowInput {
            holder: row.holder().clone(),
            subject: row.subject().clone(),
            resource: row.resource().cloned(),
            actions: row.actions().map(<[_]>::to_vec),
        })
        .collect()
}

/// The members of `expected` that only the cases with denies have.
fn denied(vectors: &Vectors, in_effect: &InEffect, to_sign: &[RecordToSign]) -> Value {
    let text = |bytes: &[u8]| String::from_utf8(bytes.to_vec()).unwrap();
    let denied: BTreeMap<_, _> = vectors
        .requests
        .iter()
        .flatten()
        .map(|(name, request)| {
            let deny = in_effect.denied(&request.as_asked());
            (name, deny.map(|deny| &deny.id))
        })
        .collect();
    let to_sign: Vec<_> = to_sign
        .iter()
        .map(|own| {
            json!({
                "kind": match own.kind {
                    OwnKind::Removal => "removal",
                    OwnKind::Deny => "deny",
                    _ => unreachable!(),
                },
                "id": own.id,
                "record": text(&own.record),
                "payload": own.payload.as_deref().map(text),
            })
        })
        .collect();
    json!({
        "denies": in_effect.denies,
        "unread_denies": in_effect.unread_denies,
        "denied": denied,
        "to_sign": to_sign,
    })
}

/// The exact text of each container that the guard hands back, in its order.
fn held(guard: &Guard<ToolShed>, state: &State, env: &Env<'_>) -> Value {
    let all = PageLimit {
        containers: usize::MAX,
        bytes: usize::MAX,
    };
    let page = guard.records_held(state, None, all, env).unwrap();
    let texts = page.containers.into_iter().map(String::from_utf8);
    texts.collect::<Result<Vec<_>, _>>().unwrap().into()
}

/// A step without its reply, which has another type for each operation.
fn parts<T>(step: Step<T>) -> (Option<State>, Option<InEffect>, Vec<Answer>) {
    (step.state, step.in_effect, step.answers)
}

fn refused(refusal: Refusal) -> (Value, Option<Value>) {
    let class = match refusal.class() {
        Class::Final => "final",
        Class::Retry => "retry",
        _ => unreachable!(),
    };
    (
        json!({"refused": {"code": refusal.code(), "class": class}}),
        None,
    )
}

/// What each step of a case gives, in the form of its `expected` and `expected_waiting`.
fn run(vectors: &Vectors, case: &Case) -> Vec<(Value, Option<Value>)> {
    let mut book = Book::default();
    for (listed, keys) in [
        (&vectors.keys.devices, &mut book.devices),
        (&vectors.keys.tap_devices, &mut book.tap_devices),
    ] {
        keys.extend(listed.iter().map(|device| {
            let key = DeviceKey {
                public_key: URL_SAFE_NO_PAD.decode(&device.public_key_b64url).unwrap(),
                registered_at_ms: device.registered_at_ms,
                removed_after: None,
            };
            (device.fingerprint.clone(), key)
        }));
    }
    for computer in &vectors.keys.computers {
        let keys = computer
            .public_keys_b64url
            .iter()
            .map(|key| URL_SAFE_NO_PAD.decode(key).unwrap().try_into().unwrap())
            .collect();
        book.computers.insert(computer.box_id.clone(), keys);
    }
    let mut rules = vectors.rules.clone();
    let mut now_ms = vectors.now_ms;
    let mut has_keys = true;
    let mut tap = Tap::Unknown;
    let mut state = State::default();
    let fleet = vectors.fleet_id.as_str();
    let mut carrier = CarrierBook::new(Some(fleet.into()));
    let mut inventory: Option<InventoryPage> = None;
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
            for (device, at_ms) in play.removed.iter().flatten() {
                let key = match book.devices.get_mut(device) {
                    Some(key) => key,
                    None => book.tap_devices.get_mut(device).unwrap(),
                };
                key.removed_after = Some(*at_ms);
            }
            tap = match play.tap.as_deref() {
                None => tap,
                Some("allowed") => Tap::Allowed,
                Some("needs_check") => Tap::NeedsCheck,
                Some("unknown") => Tap::Unknown,
                Some(other) => panic!("{other}"),
            };
            let guard = Guard::new(rules.clone());
            let keys = has_keys.then_some(&book as &dyn KeyBook);
            let taken = match &play.call {
                Call::Opened => {
                    carrier = CarrierBook::new(carrier.fleet_id().map(str::to_owned));
                    None
                }
                Call::KeyBook(message) => Some(carrier.take(&serde_json::to_vec(message).unwrap()).unwrap()),
                _ => None,
            };
            let mut env = if vectors.schema == HOLDS {
                carrier.env(&vectors.machine_id, now_ms)
            } else {
                Env::new(Some(fleet), &vectors.machine_id, keys, now_ms)
            };
            env.tap = tap;
            let step = match &play.call {
                Call::Deliver(container) => guard
                    .record_deliver(&state, container.as_bytes(), &env)
                    .map(parts),
                Call::Recheck | Call::KeyBook(_) => Ok(parts(guard.recheck(&state, &env))),
                Call::Opened => Ok(parts(guard.opened(&state, state.mark().as_ref(), &env, &mut |bytes| bytes.fill(7)))),
                Call::Inventory { after_previous_page, containers, bytes } => {
                    let (snapshot, cursor) = if *after_previous_page {
                        let last = inventory.as_ref().unwrap();
                        (Some(last.snapshot.as_str()), Some(last.next_cursor.as_deref().unwrap()))
                    } else {
                        (None, None)
                    };
                    let limit = PageLimit { containers: *containers, bytes: *bytes };
                    return match guard.inventory(&state, snapshot, cursor, limit, &env) {
                        Ok(page) => {
                            let containers: Vec<_> = page.containers.iter().map(|bytes| URL_SAFE_NO_PAD.encode(bytes)).collect();
                            let mut result = json!({"snapshot": page.snapshot, "containers_b64url": containers, "to_sign": page.to_sign});
                            if let Some(cursor) = &page.next_cursor {
                                result["next_cursor"] = json!(cursor);
                            }
                            inventory = Some(page);
                            (result, None)
                        }
                        Err(error) => refused(error),
                    };
                }
                Call::CaughtUp { fleet_id } => guard
                    .records_caught_up(&state, 1, fleet_id.as_deref(), &env)
                    .map(parts),
                Call::Forbid {
                    rows,
                    scope,
                    random_hex,
                } => {
                    let no = Forbid {
                        rows: rows_to_forbid(rows),
                        scope: match scope.as_str() {
                            "fleet" => Scope::Fleet,
                            "this_computer" => Scope::ThisComputer,
                            other => panic!("{other}"),
                        },
                    };
                    let drawn = u128::from_str_radix(random_hex, 16).unwrap().to_be_bytes();
                    guard
                        .forbid(&state, no, &env, &mut |bytes| bytes.copy_from_slice(&drawn))
                        .map(parts)
                }
            };
            match step {
                Ok((next, in_effect, answers)) => {
                    state = next.unwrap_or_else(|| state.clone());
                    let in_effect = in_effect.unwrap();
                    let rows = &in_effect.rows;
                    let waiting = guard.waiting(&state, &env);
                    agree(&case.name, rows, &waiting, &answers);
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
                    let mut expected = json!({"answers": answers, "rows": rows});
                    if vectors.schema == DENIES {
                        let to_sign = guard.records_to_sign(&state, &env);
                        let mut more = denied(vectors, &in_effect, &to_sign);
                        let members = expected.as_object_mut().unwrap();
                        members.append(more.as_object_mut().unwrap());
                    }
                    if vectors.schema == TAPS {
                        expected["held"] = held(&guard, &state, &env);
                    }
                    if vectors.schema == HOLDS {
                        expected["denies"] = json!(in_effect.denies);
                        expected["mark"] = json!(state.mark().as_ref().map(|mark| mark.as_str()));
                        if let Some(taken) = taken {
                            expected["book"] = json!({
                                "awaits_first_book": carrier.awaits_first_book(),
                                "hold": carrier.hold(),
                                "hold_changed": taken.hold_changed,
                            });
                        }
                    }
                    (expected, Some(waiting))
                }
                Err(error) => refused(error),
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

fn play_all(schema: &str, folder: &str) {
    let path = format!(
        "{}/test-vectors/{folder}/cases.json",
        env!("CARGO_MANIFEST_DIR")
    );
    if std::env::var_os("FLEET_GUARD_WRITE_VECTORS").is_some() {
        let mut vectors = build(schema);
        for index in 0..vectors.cases.len() {
            let results = run(&vectors, &vectors.cases[index]);
            for (play, result) in vectors.cases[index].steps.iter_mut().zip(results) {
                (play.expected, play.expected_waiting) = result;
            }
        }
        let mut text = serde_json::to_string_pretty(&vectors).unwrap();
        text.push('\n');
        std::fs::write(&path, text).unwrap();
    }
    let vectors: Vectors = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(vectors.schema, schema);
    assert_eq!(vectors.issuer, ToolShed::ISSUER);
    assert_eq!(vectors.cases.len(), build(schema).cases.len());
    for case in &vectors.cases {
        let expected: Vec<_> = case
            .steps
            .iter()
            .map(|play| (play.expected.clone(), play.expected_waiting.clone()))
            .collect();
        assert_eq!(run(&vectors, case), expected, "{}", case.name);
    }
}

#[test]
fn the_published_cases_give_the_published_results() {
    play_all(GRANTS, "fleet-guard-v1");
}

#[test]
fn the_published_cases_with_denies_give_the_published_results() {
    play_all(DENIES, "fleet-guard-deny-v1");
}

#[test]
fn the_published_cases_with_taps_give_the_published_results() {
    play_all(TAPS, "fleet-guard-tap-v1");
}

#[test]
fn the_published_cases_for_holds_give_the_published_results() {
    play_all(HOLDS, "fleet-guard-hold-v1");
}
