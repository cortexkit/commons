//! `CarrierBook`: what it takes from a message of Connected Devices, and what a guard makes of
//! it. `test-vectors/tap-key-v1` holds messages that Connected Devices recorded. They are copied
//! byte for byte, and the checksums in `SHA256SUMS` beside them show it.

mod common;

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use common::*;
use cortexkit_fleet_guard::{
    cortexkit_fleet_records::{fingerprint, DeviceKey, KeyBook},
    BookError, BookList, CarrierBook, Taken, Tap, UnreadReason,
};
use p256::ecdsa::SigningKey;
use serde_json::{json, Value};

const KEY_BOOK: &str = include_str!("../test-vectors/tap-key-v1/key-book.json");
const TAP_KEY_CASES: &str = include_str!("../test-vectors/tap-key-v1/cases.json");

fn device_row(key: &SigningKey) -> Value {
    json!({
        "fingerprint": print_of(key),
        "public_key_b64url": URL_SAFE_NO_PAD.encode(public_key(key)),
        "registered_at_ms": 100,
    })
}

fn print_of(key: &SigningKey) -> String {
    fingerprint(&public_key(key))
}

fn removed(mut row: Value, at_ms: u64) -> Value {
    row["removed_after"] = at_ms.into();
    row
}

fn without(mut row: Value, member: &str) -> Value {
    row.as_object_mut().unwrap().remove(member).unwrap();
    row
}

fn with(mut row: Value, member: &str, value: Value) -> Value {
    row[member] = value;
    row
}

fn computer_row(box_id: &str, keys: &[[u8; 32]]) -> Value {
    let keys: Vec<_> = keys.iter().map(|key| URL_SAFE_NO_PAD.encode(key)).collect();
    json!({ "box_id": box_id, "public_keys_b64url": keys })
}

fn here_key() -> [u8; 32] {
    computer_key().verifying_key().to_bytes()
}

/// This computer in its fleet, with the phone's two keys.
fn message() -> Value {
    json!({
        "box_id": HERE,
        "fleet_id": FLEET,
        "devices": [device_row(&phone())],
        "tap_devices": [device_row(&tap_key())],
        "computers": [computer_row(HERE, &[here_key()])],
    })
}

fn take(book: &mut CarrierBook, message: &Value) -> Result<Taken, BookError> {
    book.take(&serde_json::to_vec(message).unwrap())
}

/// A new book after this message.
fn read(message: &Value) -> (CarrierBook, Taken) {
    let mut book = CarrierBook::new(None);
    let taken = take(&mut book, message).unwrap();
    (book, taken)
}

/// What changed: the fleet, the keys.
fn changes(taken: &Taken) -> (bool, bool) {
    assert_eq!(taken.changed(), taken.fleet_changed || taken.keys_changed);
    (taken.fleet_changed, taken.keys_changed)
}

fn has_keys(book: &CarrierBook) -> bool {
    book.env(HERE, NOW).keys.is_some()
}

/// List, id and reason of each row that was left out.
fn unread(taken: &Taken) -> Vec<(BookList, Option<&str>, UnreadReason)> {
    taken
        .unread
        .iter()
        .map(|row| (row.list, row.id.as_deref(), row.reason))
        .collect()
}

// --- the recorded messages ---

fn recorded(part: &str) -> Vec<Value> {
    let mut file: Value = serde_json::from_str(KEY_BOOK).unwrap();
    serde_json::from_value(file[part].take()).unwrap()
}

/// Compares the book with the recorded rows, member by member.
fn assert_holds(book: &CarrierBook, reply: &Value) {
    let machine_id = reply["box_id"].as_str().unwrap();
    let env = book.env(machine_id, NOW);
    let keys = env.keys.unwrap();
    assert_eq!(env.tap, Tap::Unknown);
    let key = |row: &Value| DeviceKey {
        public_key: URL_SAFE_NO_PAD
            .decode(row["public_key_b64url"].as_str().unwrap())
            .unwrap(),
        registered_at_ms: row["registered_at_ms"].as_u64().unwrap(),
        removed_after: row.get("removed_after").map(|at| at.as_u64().unwrap()),
    };
    for row in reply["devices"].as_array().unwrap() {
        let id = row["fingerprint"].as_str().unwrap();
        assert_eq!(keys.device(id), Some(key(row)));
        assert_eq!(keys.tap_device(id), None);
    }
    for row in reply.get("tap_devices").into_iter().flat_map(rows_of) {
        let id = row["fingerprint"].as_str().unwrap();
        assert_eq!(keys.tap_device(id), Some(key(row)));
        assert_eq!(keys.device(id), None);
    }
    for row in reply["computers"].as_array().unwrap() {
        let expected: Vec<[u8; 32]> = rows_of(&row["public_keys_b64url"])
            .iter()
            .map(|key| URL_SAFE_NO_PAD.decode(key.as_str().unwrap()).unwrap())
            .map(|key| key.try_into().unwrap())
            .collect();
        assert_eq!(keys.computer(row["box_id"].as_str().unwrap()), expected);
    }
}

fn rows_of(list: &Value) -> &Vec<Value> {
    list.as_array().unwrap()
}

#[test]
fn the_recorded_cases_are_read() {
    let cases = recorded("cases");
    let (mut books, mut tap_keys, mut errors) = (0, 0, 0);
    for case in &cases {
        let mut book = CarrierBook::new(None);
        // A refused read has no reply. Its error is no key book either.
        let Some(reply) = case.get("reply") else {
            assert!(take(&mut book, &case["error"]).is_err());
            errors += 1;
            continue;
        };
        let taken = take(&mut book, reply).unwrap();
        assert_eq!((changes(&taken), unread(&taken)), ((true, true), vec![]));
        assert_eq!(book.fleet_id(), Some("fixture-fleet"));
        assert_holds(&book, reply);
        books += 1;
        tap_keys += reply
            .get("tap_devices")
            .map_or(0, |list| rows_of(list).len());
    }
    assert_eq!((books, tap_keys, errors), (4, 4, 1));
}

#[test]
fn the_recorded_fleets_are_read() {
    let mut names = Vec::new();
    for case in recorded("fleets") {
        let mut book = CarrierBook::new(Some("stored".into()));
        let taken = take(&mut book, &case["reply"]).unwrap();
        assert_eq!(unread(&taken), []);
        assert_holds(&book, &case["reply"]);
        let name = case["name"].as_str().unwrap().to_owned();
        let expected = match name.as_str() {
            "the_vault_has_not_answered" => (Some("stored"), false),
            "no_group" => (None, true),
            "in_a_group" => (Some("fixture-fleet"), true),
            other => panic!("{other}"),
        };
        assert_eq!((book.fleet_id(), taken.fleet_changed), expected, "{name}");
        assert_eq!(book.env(HERE, NOW).fleet_id, expected.0, "{name}");
        names.push(name);
    }
    assert_eq!(names.len(), 3);
}

/// The keys of a computer stay after it was unpaired, because what it signed before still counts.
#[test]
fn the_recorded_computers_are_read() {
    let cases = recorded("computers");
    assert_eq!(cases.len(), 2);
    let mut book = CarrierBook::new(None);
    for (case, expected) in cases.iter().zip([(true, true), (false, false)]) {
        let taken = take(&mut book, &case["reply"]).unwrap();
        assert_eq!((changes(&taken), unread(&taken)), (expected, vec![]));
        assert_eq!(book.computer(ELSEWHERE).len(), 1);
        assert_holds(&book, &case["reply"]);
    }
}

// --- the fleet ---

#[test]
fn null_ends_the_last_known_fleet() {
    let (mut book, _) = read(&message());
    let taken = take(&mut book, &with(message(), "fleet_id", Value::Null)).unwrap();
    assert_eq!(changes(&taken), (true, false));
    assert_eq!(book.fleet_id(), None);
    assert_eq!(book.env(HERE, NOW).fleet_id, None);
}

#[test]
fn a_question_is_answered_only_by_a_message_that_names_it() {
    let mut drawn = 0;
    let mut random = |bytes: &mut [u8]| {
        drawn += 1;
        bytes.fill(drawn);
    };
    let (mut book, _) = read(&message());
    // Nobody has asked yet.
    assert!(!book.answered(None));
    assert!(!book.answered(Some("anything")));

    let first = book.question(&mut random).unwrap().to_owned();
    assert_eq!(first, "01".repeat(16));
    assert_eq!(book.question(&mut random), Some(&*first), "asked again");
    assert!(book.answered(Some(&first)));
    assert!(!book.answered(None));
    assert!(!book.answered(Some("another")));

    // The keys can change while the answer is on its way, and a message may be unreadable.
    let _ = take(&mut book, &with(message(), "devices", json!([]))).unwrap();
    let _ = take(&mut book, &without(message(), "fleet_id")).unwrap();
    let _ = book.take(b"{").unwrap_err();
    assert!(book.answered(Some(&first)));

    // While it was away or nobody listened, the computer could miss removals.
    let _ = take(&mut book, &with(message(), "fleet_id", Value::Null)).unwrap();
    assert_eq!(book.question(&mut random), None);
    let _ = take(&mut book, &message()).unwrap();
    assert!(!book.answered(Some(&first)));
    let second = book.question(&mut random).unwrap().to_owned();
    assert_ne!(first, second);
    book.lost();
    assert!(!book.answered(Some(&second)));
    assert_ne!(book.question(&mut random), Some(&*second));
}

#[test]
fn a_missing_fleet_id_keeps_the_last_known_fleet() {
    let (mut book, _) = read(&message());
    let silent = without(message(), "fleet_id");
    let taken = take(&mut book, &silent).unwrap();
    assert_eq!(changes(&taken), (false, false));
    assert_eq!(book.env(HERE, NOW).fleet_id, Some(FLEET));

    // It can't bring back a fleet that ended.
    let ended = take(&mut book, &with(message(), "fleet_id", Value::Null)).unwrap();
    assert_eq!(changes(&ended), (true, false));
    assert_eq!(changes(&take(&mut book, &silent).unwrap()), (false, false));
    assert_eq!(book.fleet_id(), None);
}

#[test]
fn an_empty_or_strange_fleet_id_is_an_error() {
    for fleet_id in [json!(""), json!(7), json!([FLEET]), json!(false)] {
        let (mut book, _) = read(&message());
        let error = take(&mut book, &with(message(), "fleet_id", fleet_id)).unwrap_err();
        assert_eq!(error, BookError::MemberInvalid { member: "fleet_id" });
        assert_eq!(error.to_string(), "member_invalid at fleet_id");
        assert_eq!(book.fleet_id(), Some(FLEET));
        assert!(!has_keys(&book));
    }
    assert_eq!(CarrierBook::new(Some(String::new())).fleet_id(), None);
}

// --- when there are keys ---

#[test]
fn the_keys_are_gone_once_the_watch_has_ended() {
    let mut book = CarrierBook::new(Some(FLEET.into()));
    assert!(!has_keys(&book));
    assert!(!book.lost(), "there were no keys yet");

    assert!(take(&mut book, &message()).unwrap().keys_changed);
    assert!(has_keys(&book));
    assert!(book.lost());
    assert!(!has_keys(&book));
    assert_eq!(book.device(&print_of(&phone())), None);
    assert_eq!(book.tap_device(&print_of(&tap_key())), None);
    assert!(book.computer(HERE).is_empty());
    assert_eq!(book.env(HERE, NOW).fleet_id, Some(FLEET));
    assert!(!book.lost(), "they are gone already");

    // The same book again is a change: containers may have waited for the keys.
    assert_eq!(
        changes(&take(&mut book, &message()).unwrap()),
        (false, true)
    );
    assert!(has_keys(&book));
}

#[test]
fn an_unreadable_message_takes_the_old_keys_away() {
    let undecodable: [&[u8]; 5] = [b"", b"{", b"[]", b"null", b"{} {}"];
    let mut messages: Vec<_> = undecodable
        .iter()
        .map(|bytes| (bytes.to_vec(), BookError::BookUndecodable))
        .collect();
    // Each also says `null` for the fleet, which mustn't count: nothing of such a message does.
    let left = with(message(), "fleet_id", Value::Null);
    for (changed, member) in [
        (with(left.clone(), "devices", json!({})), "devices"),
        (without(left.clone(), "devices"), "devices"),
        (
            with(left.clone(), "tap_devices", Value::Null),
            "tap_devices",
        ),
        (with(left.clone(), "computers", json!("none")), "computers"),
        (without(left.clone(), "computers"), "computers"),
        (with(left.clone(), "box_id", json!(10)), "box_id"),
    ] {
        let bytes = serde_json::to_vec(&changed).unwrap();
        messages.push((bytes, BookError::MemberInvalid { member }));
    }
    for (bytes, expected) in messages {
        let (mut book, _) = read(&message());
        assert_eq!(book.take(&bytes), Err(expected));
        assert!(!has_keys(&book), "{expected}");
        assert_eq!(book.device(&print_of(&phone())), None);
        assert_eq!(book.fleet_id(), Some(FLEET), "{expected}");
        assert!(take(&mut book, &message()).unwrap().keys_changed);
    }
}

#[test]
fn a_book_for_another_computer_gives_no_keys() {
    let (book, _) = read(&with(message(), "box_id", ELSEWHERE.into()));
    assert!(book.env(HERE, NOW).keys.is_none());
    assert_eq!(book.env(HERE, NOW).fleet_id, Some(FLEET));
    assert!(book.env(ELSEWHERE, NOW).keys.is_some());

    // One that names no computer counts everywhere.
    let (book, _) = read(&without(message(), "box_id"));
    assert!(book.env(HERE, NOW).keys.is_some());
    assert!(book.env(ELSEWHERE, NOW).keys.is_some());
}

// --- what changed ---

#[test]
fn a_change_is_reported() {
    let mut twice_registered = message();
    twice_registered["devices"][0]["registered_at_ms"] = 101.into();
    let mut removed_device = message();
    removed_device["devices"][0]["removed_after"] = 300.into();
    let mut unread_device = message();
    unread_device["devices"][0]["registered_at_ms"] = "100".into();
    for (next, expected) in [
        (
            with(message(), "fleet_id", OTHER_FLEET.into()),
            (true, false),
        ),
        (with(message(), "devices", json!([])), (false, true)),
        (without(message(), "tap_devices"), (false, true)),
        (with(message(), "computers", json!([])), (false, true)),
        (with(message(), "box_id", ELSEWHERE.into()), (false, true)),
        (twice_registered, (false, true)),
        (removed_device, (false, true)),
        (unread_device, (false, true)),
    ] {
        let (mut book, first) = read(&message());
        assert_eq!(changes(&first), (true, true));
        let taken = take(&mut book, &next).unwrap();
        assert_eq!(changes(&taken), expected, "{next}");
        // And only once.
        assert_eq!(changes(&take(&mut book, &next).unwrap()), (false, false));
    }
}

#[test]
fn the_same_book_in_another_order_is_no_change() {
    let phones = [device_row(&phone()), device_row(&lost_phone())];
    let taps = [device_row(&tap_key()), device_row(&lost_phone())];
    let computers = [
        computer_row(HERE, &[[1; 32], [2; 32]]),
        computer_row(ELSEWHERE, &[[3; 32]]),
    ];
    let first = json!({
        "box_id": HERE, "fleet_id": FLEET,
        "devices": phones, "tap_devices": taps, "computers": computers,
    });
    let (mut book, _) = read(&first);
    assert_eq!(changes(&take(&mut book, &first).unwrap()), (false, false));

    let list = |rows: &[Value]| {
        let rows: Vec<_> = rows.iter().map(Value::to_string).collect();
        format!("[{}]", rows.join(","))
    };
    // Written as text, because the order of the members is the point here.
    let phone_row = &phones[0];
    let turned = format!(
        r#"{{"later":{{"a":1}}, "tap_devices":{taps}, "computers":{computers}, "devices":[{last},
            {{"registered_at_ms":100, "name":"Phone", "public_key_b64url":{key},
              "fingerprint":{id}}}], "fleet_id":"{FLEET}", "box_id":"{HERE}"}}"#,
        taps = list(&[taps[1].clone(), taps[0].clone()]),
        computers = list(&[
            with(computers[1].clone(), "paired", true.into()),
            computer_row(HERE, &[[2; 32], [1; 32]]),
        ]),
        last = phones[1],
        key = phone_row["public_key_b64url"],
        id = phone_row["fingerprint"],
    );
    let taken = book.take(turned.as_bytes()).unwrap();
    assert_eq!((changes(&taken), unread(&taken)), ((false, false), vec![]));
}

// --- rows ---

#[test]
fn an_unreadable_row_is_named_and_leaves_the_others() {
    let member = |member| UnreadReason::MemberInvalid { member };
    let lost = lost_phone();
    let lost_id = print_of(&lost);
    let row = device_row(&lost);
    let form = |key: &[u8]| {
        json!({
            "fingerprint": fingerprint(key),
            "public_key_b64url": URL_SAFE_NO_PAD.encode(key),
            "registered_at_ms": 100,
        })
    };
    let compressed = lost.verifying_key().to_encoded_point(true);
    let (short, long) = (compressed.as_bytes(), [4; 294]);
    let mut other_mark = public_key(&lost);
    other_mark[0] = 6;
    let id = Some(lost_id.as_str());
    let rows = [
        (json!("a device"), None, UnreadReason::RowInvalid),
        (
            without(row.clone(), "fingerprint"),
            None,
            member("fingerprint"),
        ),
        (
            without(row.clone(), "public_key_b64url"),
            id,
            member("public_key_b64url"),
        ),
        (
            without(row.clone(), "registered_at_ms"),
            id,
            member("registered_at_ms"),
        ),
        (
            with(row.clone(), "registered_at_ms", json!(-1)),
            id,
            member("registered_at_ms"),
        ),
        (
            with(row.clone(), "removed_after", json!("300")),
            id,
            member("removed_after"),
        ),
        (
            with(row.clone(), "removed_after", Value::Null),
            id,
            member("removed_after"),
        ),
        (
            with(row.clone(), "public_key_b64url", json!("+/=")),
            id,
            UnreadReason::KeyUnknown,
        ),
        (
            form(short),
            Some(&fingerprint(short)),
            UnreadReason::KeyUnknown,
        ),
        (
            form(&long),
            Some(&fingerprint(&long)),
            UnreadReason::KeyUnknown,
        ),
        (
            form(&other_mark),
            Some(&fingerprint(&other_mark)),
            UnreadReason::KeyUnknown,
        ),
    ]
    .map(|(row, id, reason)| (row, id.map(str::to_owned), reason));
    for (row, id, reason) in rows {
        for list in [BookList::Devices, BookList::TapDevices] {
            // Once before the readable rows and once behind them.
            for behind in [false, true] {
                let mut book = message();
                let rows = book[list.name()].as_array_mut().unwrap();
                rows.insert(if behind { rows.len() } else { 0 }, row.clone());
                let (book, taken) = read(&book);
                assert_eq!(unread(&taken), [(list, id.as_deref(), reason)], "{row}");
                assert!(book.device(&print_of(&phone())).is_some(), "{row}");
                assert!(book.tap_device(&print_of(&tap_key())).is_some(), "{row}");
                assert_eq!(book.computer(HERE), [here_key()]);
                for id in id.iter().chain([&lost_id]) {
                    assert_eq!(
                        (book.device(id), book.tap_device(id)),
                        (None, None),
                        "{row}"
                    );
                }
            }
        }
    }
}

#[test]
fn an_unreadable_computer_is_named_and_leaves_the_others() {
    let member = |member| UnreadReason::MemberInvalid { member };
    let row = computer_row(ELSEWHERE, &[[3; 32]]);
    let new_key = json!([
        URL_SAFE_NO_PAD.encode([3; 32]),
        URL_SAFE_NO_PAD.encode([3; 33])
    ]);
    for (row, id, reason) in [
        (json!([]), None, UnreadReason::RowInvalid),
        (without(row.clone(), "box_id"), None, member("box_id")),
        (
            without(row.clone(), "public_keys_b64url"),
            Some(ELSEWHERE),
            member("public_keys_b64url"),
        ),
        (
            with(row.clone(), "public_keys_b64url", json!([3])),
            Some(ELSEWHERE),
            member("public_keys_b64url"),
        ),
        (
            with(row.clone(), "public_keys_b64url", new_key),
            Some(ELSEWHERE),
            UnreadReason::KeyUnknown,
        ),
    ] {
        let mut book = message();
        book["computers"].as_array_mut().unwrap().insert(0, row);
        let (book, taken) = read(&book);
        assert_eq!(unread(&taken), [(BookList::Computers, id, reason)]);
        assert!(book.computer(ELSEWHERE).is_empty());
        assert_eq!(book.computer(HERE), [here_key()]);
        assert!(book.device(&print_of(&phone())).is_some());
    }
}

#[test]
fn a_fingerprint_has_to_be_the_one_of_the_key() {
    let mut row = device_row(&lost_phone());
    row["fingerprint"] = fingerprint(b"another key").into();
    let mut book = message();
    book["devices"].as_array_mut().unwrap().push(row);
    let (book, taken) = read(&book);
    let id = fingerprint(b"another key");
    assert_eq!(
        unread(&taken),
        [(
            BookList::Devices,
            Some(id.as_str()),
            UnreadReason::FingerprintMismatch
        )]
    );
    assert_eq!(
        taken.unread[0].to_string(),
        format!("devices {id:?}: fingerprint_mismatch")
    );
    assert_eq!(book.device(&id), None);
    assert_eq!(book.device(&print_of(&lost_phone())), None);
    assert!(book.device(&print_of(&phone())).is_some());
}

#[test]
fn an_rsa_key_is_read() {
    let cases: Value = serde_json::from_str(TAP_KEY_CASES).unwrap();
    let key = rows_of(&cases["statements"])
        .iter()
        .find(|case| case["first_key_form"] == "rsa2048_spki")
        .map(|case| URL_SAFE_NO_PAD.decode(case["first_public_key_b64url"].as_str().unwrap()))
        .unwrap()
        .unwrap();
    let id = fingerprint(&key);
    let of = |key: &[u8]| {
        let row = json!({
            "fingerprint": fingerprint(key),
            "public_key_b64url": URL_SAFE_NO_PAD.encode(key),
            "registered_at_ms": 0,
        });
        read(&with(message(), "devices", json!([row])))
    };
    let (book, taken) = of(&key);
    assert_eq!(unread(&taken), []);
    assert_eq!(book.device(&id).unwrap().public_key, key);

    // Signatures of a key with another exponent (here 65539), or with a modulus of fewer
    // than 2048 bits, can't be checked.
    let mut exponent = key.clone();
    *exponent.last_mut().unwrap() = 3;
    let mut shorter = key.clone();
    shorter[33] &= 0x7f;
    for key in [exponent, shorter] {
        let (book, taken) = of(&key);
        let id = fingerprint(&key);
        assert_eq!(
            unread(&taken),
            [(
                BookList::Devices,
                Some(id.as_str()),
                UnreadReason::KeyUnknown
            )]
        );
        assert_eq!(book.device(&id), None);
    }
}

#[test]
fn a_removed_device_keeps_its_removal() {
    let mut book = message();
    book["devices"][0]["removed_after"] = 300.into();
    book["tap_devices"][0]["removed_after"] = 0.into();
    let (book, taken) = read(&book);
    assert_eq!(unread(&taken), []);
    let phone = book.device(&print_of(&phone())).unwrap();
    assert_eq!(
        (phone.registered_at_ms, phone.removed_after),
        (100, Some(300))
    );
    let tap = book.tap_device(&print_of(&tap_key())).unwrap();
    assert_eq!((tap.registered_at_ms, tap.removed_after), (100, Some(0)));
}

#[test]
fn the_same_device_twice_keeps_the_latest_removal() {
    let row = device_row(&phone());
    let again = with(row.clone(), "registered_at_ms", 400.into());
    let early = removed(row.clone(), 200);
    let late = removed(row, 300);
    let id = print_of(&phone());
    for (one, other, removed_after) in [
        (&again, &late, Some(300)),
        (&early, &late, Some(300)),
        (&again, &early, Some(200)),
    ] {
        for rows in [json!([one, other]), json!([other, one])] {
            let (book, taken) = read(&with(message(), "devices", rows.clone()));
            assert_eq!(unread(&taken), []);
            let key = book.device(&id).unwrap();
            assert_eq!(
                (key.registered_at_ms, key.removed_after),
                (100, removed_after)
            );

            // The second keys follow the same rule.
            let taps = with(with(message(), "devices", json!([])), "tap_devices", rows);
            assert_eq!(read(&taps).0.tap_device(&id), Some(key));
        }
    }
}

/// Otherwise a removal that the computer signed with the left-out key would be refused for good.
#[test]
fn the_same_computer_twice_has_the_keys_of_both_rows() {
    let rows = json!([
        computer_row(HERE, &[[2; 32], [1; 32]]),
        computer_row(HERE, &[[3; 32], [1; 32]]),
    ]);
    let (book, taken) = read(&with(message(), "computers", rows));
    assert_eq!(unread(&taken), []);
    assert_eq!(book.computer(HERE), [[1; 32], [2; 32], [3; 32]]);
}

/// The unread row could be the one that says that the device was removed.
#[test]
fn a_readable_row_doesnt_count_beside_an_unread_one_about_the_same_key() {
    let good = device_row(&phone());
    let id = print_of(&phone());
    let removal_unread = with(good.clone(), "removed_after", json!("300"));
    let unnamed = without(removed(good.clone(), 300), "fingerprint");
    for bad in [removal_unread, unnamed] {
        for (devices, taps) in [
            (json!([good, bad]), json!([])),
            (json!([bad, good]), json!([])),
            (json!([good]), json!([bad])),
            (json!([bad]), json!([good])),
        ] {
            let book = with(with(message(), "devices", devices), "tap_devices", taps);
            let (book, taken) = read(&book);
            assert_eq!(taken.unread.len(), 1);
            assert_eq!((book.device(&id), book.tap_device(&id)), (None, None));
        }
    }

    let bad = with(computer_row(HERE, &[]), "public_keys_b64url", json!(["AA"]));
    let rows = json!([computer_row(HERE, &[here_key()]), bad]);
    let (book, taken) = read(&with(message(), "computers", rows));
    assert_eq!(
        unread(&taken),
        [(BookList::Computers, Some(HERE), UnreadReason::KeyUnknown)]
    );
    assert!(book.computer(HERE).is_empty());
}

/// Both lists give it. The guard then takes it for unknown, see `KeyBook::tap_device`.
#[test]
fn a_key_in_both_lists_stays_in_both() {
    let both = with(message(), "tap_devices", json!([device_row(&phone())]));
    let (book, taken) = read(&both);
    assert_eq!(unread(&taken), []);
    let id = print_of(&phone());
    assert!(book.device(&id).is_some() && book.tap_device(&id).is_some());

    let mut module = Module::new();
    deliver(&mut module, &book, &hammer(1).sign());
    assert_eq!(module.allowed(), NOTHING);
    let answers = module.guard.waiting(&module.state, &book.env(HERE, NOW));
    assert_eq!(answers[0].reason, "signer_unknown");
}

// --- through a guard ---

const NOTHING: [String; 0] = [];

fn hammer(number: u64) -> GrantSpec {
    GrantSpec::new(number, vec![tools(HAMMER, &["tool.look"])])
}

fn deliver(module: &mut Module, book: &CarrierBook, container: &[u8]) {
    let step = module
        .guard
        .record_deliver(&module.state, container, &book.env(HERE, NOW))
        .unwrap();
    module.save(step);
}

/// A new message came: takes it in and looks at everything again.
fn told_by_carrier(module: &mut Module, book: &mut CarrierBook, message: &Value) {
    assert_eq!(unread(&take(book, message).unwrap()), []);
    recheck(module, book);
}

fn recheck(module: &mut Module, book: &CarrierBook) {
    let step = module.guard.recheck(&module.state, &book.env(HERE, NOW));
    module.save(step);
}

#[test]
fn a_permission_ends_with_the_fleet_and_comes_back_with_it() {
    let mut module = Module::new();
    let mut book = CarrierBook::new(None);
    told_by_carrier(&mut module, &mut book, &message());
    deliver(&mut module, &book, &hammer(1).sign());
    let counts = [format!("{} tool.look", row_key(HAMMER))];
    assert_eq!(module.allowed(), counts);

    // The person removes this computer from the account.
    let removed = with(message(), "fleet_id", Value::Null);
    told_by_carrier(&mut module, &mut book, &removed);
    assert_eq!(module.allowed(), NOTHING);

    // While the carrier can't tell, that stays so.
    told_by_carrier(&mut module, &mut book, &without(message(), "fleet_id"));
    assert_eq!(module.allowed(), NOTHING);

    // Back again, the permission waits until the computer has caught up.
    told_by_carrier(&mut module, &mut book, &message());
    assert_eq!(module.allowed(), [format!("{} (paused)", counts[0])]);
    module.caught_up(Some(FLEET));
    assert_eq!(module.allowed(), counts);
}

#[test]
fn a_permission_stays_while_the_carrier_cant_tell() {
    let mut module = Module::new();
    let mut book = CarrierBook::new(None);
    told_by_carrier(&mut module, &mut book, &message());
    deliver(&mut module, &book, &hammer(1).sign());
    let counts = [format!("{} tool.look", row_key(HAMMER))];

    told_by_carrier(&mut module, &mut book, &without(message(), "fleet_id"));
    assert_eq!(module.allowed(), counts);

    assert!(book.lost());
    recheck(&mut module, &book);
    assert_eq!(module.allowed(), counts);

    // A new one waits for the keys, and counts with the next message.
    let saw = GrantSpec::new(2, vec![tools(SAW, &["tool.look"])]);
    deliver(&mut module, &book, &saw.sign());
    assert_eq!(module.allowed(), counts);
    told_by_carrier(&mut module, &mut book, &message());
    assert_eq!(module.allowed().len(), 2);

    // The module stops and starts again, before the first message.
    let book = CarrierBook::new(book.fleet_id().map(str::to_owned));
    recheck(&mut module, &book);
    assert_eq!(module.in_effect.rows.len(), 2);
    assert!(module.in_effect.rows.iter().all(|row| row.paused));
}

/// The stored state as a later start of the module reads it.
fn stored_and_read(module: &mut Module) {
    let text = serde_json::to_string(&module.state).unwrap();
    module.state = serde_json::from_str(&text).unwrap();
}

fn during(membership: &str) -> Value {
    with(message(), "membership", json!(membership))
}

#[test]
fn a_module_that_was_stopped_while_the_computer_was_removed_pauses() {
    let mut module = Module::new();
    let mut book = CarrierBook::new(None);
    told_by_carrier(&mut module, &mut book, &during("one"));
    deliver(&mut module, &book, &hammer(1).sign());
    let counts = [format!("{} tool.look", row_key(HAMMER))];
    let paused = [format!("{} (paused)", counts[0])];
    let mark = module.state.mark();

    // An ordinary restart, also with a carrier that names no membership yet.
    for first in [during("one"), message(), during("one")] {
        stored_and_read(&mut module);
        book = CarrierBook::new(Some(FLEET.into()));
        recheck(&mut module, &book);
        assert_eq!(module.allowed(), paused);
        told_by_carrier(&mut module, &mut book, &first);
        assert_eq!(module.allowed(), counts);
    }
    assert_eq!(module.state.mark(), mark);

    // While the module was stopped, the person removed the computer and added it again.
    stored_and_read(&mut module);
    book = CarrierBook::new(Some(FLEET.into()));
    told_by_carrier(&mut module, &mut book, &during("two"));
    assert_eq!(module.allowed(), paused);
    assert!(module.guard.paused(&module.state, &book.env(HERE, NOW)));
    assert_ne!(
        module.state.mark(),
        mark,
        "a backup from before has to be noticed"
    );

    let step = module
        .guard
        .records_caught_up(&module.state, 1, Some(FLEET), &book.env(HERE, NOW));
    module.save(step.unwrap());
    assert_eq!(module.allowed(), counts);
    stored_and_read(&mut module);
    recheck(&mut module, &book);
    assert_eq!(module.allowed(), counts);
    told_by_carrier(&mut module, &mut book, &during("three"));
    assert_eq!(module.allowed(), paused);
}

#[test]
fn the_first_membership_pauses_nothing_and_is_remembered() {
    let mut module = Module::new();
    let mut book = CarrierBook::new(None);
    told_by_carrier(&mut module, &mut book, &message());
    deliver(&mut module, &book, &hammer(1).sign());
    let counts = [format!("{} tool.look", row_key(HAMMER))];

    let taken = take(&mut book, &during("one")).unwrap();
    assert!(taken.membership_changed && taken.changed() && !taken.fleet_changed);
    recheck(&mut module, &book);
    assert_eq!(module.allowed(), counts);
    let taken = take(&mut book, &during("one")).unwrap();
    assert!(!taken.changed());

    stored_and_read(&mut module);
    book = CarrierBook::new(Some(FLEET.into()));
    told_by_carrier(&mut module, &mut book, &during("two"));
    assert_ne!(module.allowed(), counts);
}

/// Connected Devices went back to a version that names no membership, and caught up again.
#[test]
fn a_catch_up_without_a_membership_keeps_the_known_one() {
    let mut module = Module::new();
    let mut book = CarrierBook::new(None);
    told_by_carrier(&mut module, &mut book, &during("one"));
    let state = module.state.clone();

    book = CarrierBook::new(Some(FLEET.into()));
    told_by_carrier(&mut module, &mut book, &message());
    let env = book.env(HERE, NOW);
    let step = module
        .guard
        .records_caught_up(&module.state, 1, Some(FLEET), &env);
    module.save(step.unwrap());
    assert_eq!(module.state, state);
}

/// Versions before 0.3.9 refuse a state with a member that they don't know. In `caught_up`, they
/// find another fleet than the current one, and catch up again.
#[test]
fn an_older_version_can_read_the_state_and_pauses() {
    let mut module = Module::new();
    let mut book = CarrierBook::new(None);
    told_by_carrier(&mut module, &mut book, &message());
    let before = serde_json::to_value(&module.state).unwrap();
    assert_eq!(before["caught_up"], FLEET);

    told_by_carrier(&mut module, &mut book, &during("one"));
    let mut after = serde_json::to_value(&module.state).unwrap();
    assert_eq!(after["caught_up"], format!("{FLEET}\none"));
    after["caught_up"] = json!(FLEET);
    assert_eq!(after, before);
}

#[test]
fn a_question_from_before_the_return_is_answered_by_nobody() {
    let mut random = |bytes: &mut [u8]| bytes.fill(7);
    let (mut book, _) = read(&message());
    let first = book.question(&mut random).unwrap().to_owned();
    // The membership is only named now. The computer may have had it all the time.
    let _ = take(&mut book, &during("one")).unwrap();
    assert!(book.answered(Some(&first)));
    // A message without it says nothing about a return.
    let _ = take(&mut book, &message()).unwrap();
    let _ = take(&mut book, &during("one")).unwrap();
    assert!(book.answered(Some(&first)));
    let _ = take(&mut book, &during("two")).unwrap();
    assert!(!book.answered(Some(&first)));
}

#[test]
fn a_membership_that_isnt_a_text_is_an_error() {
    for strange in [json!(""), json!(1), Value::Null] {
        let (mut book, _) = read(&message());
        let refused = take(&mut book, &with(message(), "membership", strange)).unwrap_err();
        assert_eq!(
            refused,
            BookError::MemberInvalid {
                member: "membership"
            }
        );
        assert!(!has_keys(&book));
    }
}

fn holding(id: &str) -> Value {
    with(message(), "hold", json!(id))
}

#[test]
fn a_hold_on_the_first_book_keeps_proven_rows_paused() {
    let mut module = Module::new();
    module.deliver(&hammer(1).sign());
    let mut book = CarrierBook::new(Some(FLEET.into()));
    let first = take(&mut book, &holding("recovery-one")).unwrap();
    assert!(first.hold_changed && first.changed());
    assert_eq!(book.hold(), Some("recovery-one"));
    assert!(!book.awaits_first_book());
    assert!(module.guard.paused(&module.state, &book.env(HERE, NOW)));
    recheck(&mut module, &book);
    assert_eq!(module.allowed(), [paused_hammer()]);
}

fn paused_hammer() -> String {
    format!("{} tool.look (paused)", row_key(HAMMER))
}

#[test]
fn a_hold_is_bounded_by_bytes_and_survives_an_error_or_an_unknown_fleet() {
    let mut book = CarrierBook::new(Some(FLEET.into()));
    let hold = "é".repeat(32);
    let partial = without(holding(&hold), "fleet_id");
    assert!(take(&mut book, &partial).unwrap().hold_changed);
    assert!(
        book.awaits_first_book(),
        "the partial book did not name the fleet"
    );
    for unknown in [
        without(message(), "fleet_id"),
        with(without(message(), "fleet_id"), "hold", Value::Null),
    ] {
        assert!(!take(&mut book, &unknown).unwrap().hold_changed);
        assert_eq!(book.hold(), Some(&*hold));
        assert!(book.awaits_first_book());
    }
    for bad in [json!(""), json!(format!("{hold}a")), json!(1), json!([])] {
        assert_eq!(
            take(&mut book, &with(message(), "hold", bad)),
            Err(BookError::MemberInvalid { member: "hold" })
        );
        assert_eq!(book.hold(), Some(&*hold));
        assert!(book.awaits_first_book());
        assert!(!has_keys(&book));
    }
    assert!(
        take(&mut book, &with(message(), "hold", Value::Null))
            .unwrap()
            .hold_changed
    );
    assert_eq!(book.hold(), None);
    assert!(!book.awaits_first_book());
}

#[test]
fn opened_pauses_proven_rows_until_a_readable_book_names_the_fleet() {
    let mut module = Module::new();
    module.deliver(&hammer(1).sign());
    let counting = module.allowed();
    let saved = module.state.clone();
    let mut book = CarrierBook::new(Some(FLEET.into()));
    let env = book.env(HERE, NOW);
    let step = module.guard.opened(
        &saved,
        module.mark_file.as_ref(),
        &env,
        &mut module.random(),
    );
    assert!(step.state.is_none(), "this wait is not stored");
    module.save(step);
    let paused = [paused_hammer()];
    assert_eq!(module.allowed(), paused);
    assert!(!module.guard.paused(&saved, &env), "no catch-up needed");

    assert!(book.take(b"not a book").is_err());
    assert!(book.awaits_first_book());
    assert!(take(&mut book, &without(message(), "fleet_id"))
        .unwrap()
        .changed());
    assert!(has_keys(&book));
    assert!(book.awaits_first_book());
    recheck(&mut module, &book);
    assert_eq!(module.allowed(), paused);

    let taken = take(&mut book, &message()).unwrap();
    assert!(
        taken.changed(),
        "the fleet answer alone calls for a recheck"
    );
    assert!(!taken.fleet_changed && !taken.keys_changed);
    assert!(!book.awaits_first_book());
    recheck(&mut module, &book);
    assert_eq!(module.allowed(), counting);
    assert_eq!(module.state, saved);

    assert!(book.lost());
    assert!(!book.awaits_first_book());
    recheck(&mut module, &book);
    assert_eq!(module.allowed(), counting);
    let none = with(message(), "fleet_id", Value::Null);
    assert!(!read(&none).0.awaits_first_book());
}

#[test]
fn each_hold_and_its_end_invalidate_the_previous_question() {
    let (mut book, _) = read(&message());
    let mut draw = 0;
    let mut random = |bytes: &mut [u8]| {
        draw += 1;
        bytes.fill(draw);
    };
    let mut previous = book.question(&mut random).unwrap().to_owned();
    for id in ["one", "two"] {
        let changed = take(&mut book, &holding(id)).unwrap();
        assert!(changed.changed() && changed.hold_changed && !changed.keys_changed);
        let current = book.question(&mut random).unwrap().to_owned();
        assert_ne!(current, previous);
        assert!(!book.answered(Some(&previous)));
        assert!(!book.answered(Some(&current)));
        assert!(!take(&mut book, &holding(id)).unwrap().changed());
        assert_eq!(book.question(&mut random), Some(&*current));
        previous = current;
    }
    assert!(take(&mut book, &message()).unwrap().hold_changed);
    let current = book.question(&mut random).unwrap().to_owned();
    assert_ne!(current, previous);
    assert!(!book.answered(Some(&previous)));
    assert!(book.answered(Some(&current)));
}

#[test]
fn a_hold_ends_only_after_the_answer_to_a_new_question() {
    let mut module = Module::new();
    module.deliver(&hammer(1).sign());
    let counting = module.allowed();
    let (mut book, _) = read(&message());
    let before = book.question(&mut module.random()).unwrap().to_owned();
    told_by_carrier(&mut module, &mut book, &holding("recovery"));
    let acknowledgment = book.question(&mut module.random()).unwrap().to_owned();
    told_by_carrier(&mut module, &mut book, &message());
    let after = book.question(&mut module.random()).unwrap().to_owned();
    for (request, allowed) in [(&before, false), (&acknowledgment, false), (&after, true)] {
        assert_eq!(book.answered(Some(request)), allowed);
        let env = book.env(HERE, NOW);
        if book.answered(Some(request)) {
            let step = module
                .guard
                .records_caught_up(&module.state, 1, Some(FLEET), &env)
                .unwrap();
            module.save(step);
            assert_eq!(module.allowed(), counting);
        } else {
            assert!(module.guard.paused(&module.state, &env));
            assert_eq!(module.allowed(), [paused_hammer()]);
        }
    }
}

/// Connected Devices takes an acknowledgment only for the fleet that it names itself.
#[test]
fn a_hold_is_acknowledged_only_after_a_book_that_names_the_fleet() {
    for known in [None, Some(FLEET.to_owned())] {
        let mut module = Module::new();
        let mut book = CarrierBook::new(known);
        let partial = without(holding("recovery"), "fleet_id");
        told_by_carrier(&mut module, &mut book, &partial);
        assert_eq!(book.hold(), Some("recovery"));
        assert!(module.in_effect.rows.iter().all(|row| row.paused));
        assert_eq!(book.question(&mut module.random()), None);

        told_by_carrier(&mut module, &mut book, &holding("recovery"));
        let request = book.question(&mut module.random()).unwrap().to_owned();
        assert!(!book.answered(Some(&request)));
    }
}

#[test]
fn a_hold_saves_a_pause_and_notices_a_backup_from_before_it() {
    let mut module = Module::new();
    module.deliver(&hammer(1).sign());
    let before = module.state.clone();
    let before_mark = before.mark();
    let (mut book, _) = read(&holding("recovery"));
    recheck(&mut module, &book);
    let held_mark = module.state.mark();
    assert_ne!(before_mark, held_mark);
    let mut expected = serde_json::to_value(&before).unwrap();
    let old_number = expected["mark_base"].as_str().unwrap();
    let new_number = fingerprint(format!("held{old_number}").as_bytes());
    expected["mark_base"] = json!(&new_number[..32]);
    expected
        .as_object_mut()
        .unwrap()
        .remove("caught_up")
        .unwrap();
    assert_eq!(serde_json::to_value(&module.state).unwrap(), expected);

    // Neither another hold nor losing the watch needs a second save while already paused.
    assert!(
        take(&mut book, &holding("recovery-again"))
            .unwrap()
            .hold_changed
    );
    assert!(module
        .guard
        .recheck(&module.state, &book.env(HERE, NOW))
        .state
        .is_none());
    assert!(book.lost());
    assert_eq!(book.hold(), Some("recovery-again"));
    assert!(module
        .guard
        .recheck(&module.state, &book.env(HERE, NOW))
        .state
        .is_none());

    stored_and_read(&mut module);
    module.start();
    assert_eq!(
        module.state.mark(),
        held_mark,
        "a saved pause needs no new mark"
    );
    let paused = [paused_hammer()];
    assert_eq!(module.allowed(), paused);

    module.state = before;
    module.start();
    assert_eq!(module.allowed(), paused);
    assert_ne!(
        module.state.mark(),
        held_mark,
        "a restored backup starts another pause"
    );
}

#[test]
fn a_catch_up_during_a_hold_cannot_keep_or_set_caught_up() {
    let mut module = Module::new();
    module.deliver(&hammer(1).sign());
    let before = module.state.mark();
    let (book, _) = read(&holding("recovery"));
    let env = book.env(HERE, NOW);
    let step = module
        .guard
        .records_caught_up(&module.state, 1, Some(FLEET), &env)
        .unwrap();
    assert!(
        step.state.is_some(),
        "the first step with the hold still saves the pause"
    );
    module.save(step);
    assert_ne!(module.state.mark(), before);
    let step = module
        .guard
        .records_caught_up(&module.state, 2, Some(FLEET), &env)
        .unwrap();
    assert!(
        step.state.is_none(),
        "a catch-up must not change an already saved pause"
    );
    assert!(module.guard.paused(&module.state, &module.env()));
}

#[test]
fn denies_count_before_the_first_book_and_during_a_hold_and_can_be_lifted() {
    let mut module = Module::new();
    let deny = DenySpec::new(2, vec![no_tools(SAW, None)]);
    module.deliver(&hammer(1).sign());
    module.deliver(&deny.sign());
    let mut book = CarrierBook::new(Some(FLEET.into()));
    recheck(&mut module, &book);
    assert!(module.in_effect.rows[0].paused);
    assert_eq!(module.denies(), [2]);
    told_by_carrier(&mut module, &mut book, &holding("recovery"));
    assert!(module.in_effect.rows[0].paused);
    assert_eq!(module.denies(), [2]);
    deliver(&mut module, &book, &lift(3, &[&deny], NOW));
    assert!(module.denies().is_empty());
    assert!(module.in_effect.rows[0].paused);
}

/// The books that Connected Devices sends around a recovery of the permission history.
#[test]
fn the_books_of_a_recovery_bring_the_hold_and_end_it_outside_the_account() {
    let cases: Value =
        serde_json::from_str(include_str!("fixtures/recovery-hold-book-v1.json")).unwrap();
    let mut book = CarrierBook::default();
    let mut names = Vec::new();
    for case in cases["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        names.push(name);
        let taken = take(&mut book, &case["reply"]).unwrap();
        match name {
            "before_fleet_list" => {
                assert!(book.awaits_first_book());
                assert_eq!((book.fleet_id(), book.hold()), (None, None));
            }
            "after_fleet_list" => {
                assert!(taken.fleet_changed && taken.hold_changed && !book.awaits_first_book());
                assert_eq!(book.fleet_id(), Some(&*"b".repeat(32)));
                assert_eq!(book.hold(), Some(&*"3".repeat(32)));
                // The answer to a question can't end the pause while the hold stands.
                let id = book
                    .question(&mut |bytes: &mut [u8]| bytes.fill(7))
                    .unwrap()
                    .to_owned();
                assert!(!book.answered(Some(&id)));
            }
            // Every reader gets the same book.
            "held_fleet" => assert!(!taken.changed()),
            "outside_account" => {
                assert!(taken.fleet_changed && taken.hold_changed);
                assert_eq!((book.fleet_id(), book.hold()), (None, None));
            }
            other => panic!("no reader for {other}"),
        }
    }
    assert_eq!(names.len(), 6);
}
