use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use cortexkit_approval_statement::update::{verify_approval, Asked, Computer, Refusal, Statement};
use cortexkit_approval_statement::{ApprovalKey, KeyKind};
use p256::ecdsa::{signature::Signer as _, Signature, SigningKey};
use serde_json::{json, Value};

const COMPUTER: &str = "0101010101010101010101010101010101010101010101010101010101010101";
const PLAN: &str = "abababababababababababababababababababababababababababababababab";
const PAIRING: &str = "pair:1";
const DEVICE: &str = "device:1";
const NOW: u64 = 1_798_816_500_000;
const ONE_ROW: &str = concat!(
    r#"{"computers":[{"computer":"0101010101010101010101010101010101010101010101010101010101010101","pairing_id":"pair:1","plan_digest":"abababababababababababababababababababababababababababababababab"}],"#,
    r#""device_fingerprint":"device:1","issued_at_ms":"1798816500000","v":"ck-update-consent/v1"}"#,
);

fn one_row() -> Value {
    serde_json::from_str(ONE_ROW).unwrap()
}

fn json_row(n: u8) -> Value {
    json!({"computer": format!("{n:02x}").repeat(32), "pairing_id": PAIRING, "plan_digest": PLAN})
}

fn wire(computers: Vec<Value>) -> Value {
    let mut statement = one_row();
    statement["computers"] = Value::Array(computers);
    statement
}

fn reject(value: &Value) {
    let bytes = serde_jcs::to_vec(value).unwrap();
    assert_eq!(Statement::parse(&bytes), None, "{value}");
}

fn reject_replacement(from: &str, to: &str) {
    let changed = ONE_ROW.replacen(from, to, 1);
    assert_ne!(changed, ONE_ROW);
    assert_eq!(Statement::parse(changed.as_bytes()), None, "{changed}");
}

#[test]
fn parse_exact_canonical_bytes() {
    let parsed = Statement::parse(ONE_ROW.as_bytes()).unwrap();
    assert_eq!(parsed.to_bytes(), ONE_ROW.as_bytes());
    reject_replacement("{", "{ ");
    reject_replacement("pair:1", r"\u0070air:1");
    reject_replacement(
        r#""device_fingerprint":"device:1","issued_at_ms":"1798816500000""#,
        r#""issued_at_ms":"1798816500000","device_fingerprint":"device:1""#,
    );
    reject_replacement(
        r#""v":"ck-update-consent/v1""#,
        r#""v":"ck-update-consent/v1","v":"ck-update-consent/v1""#,
    );
    reject_replacement(
        r#""pairing_id":"pair:1""#,
        r#""pairing_id":"pair:1","pairing_id":"pair:1""#,
    );
}

#[test]
fn parse_refuses_unknown_statement_member() {
    let mut value = one_row();
    value["decision"] = json!("approved");
    reject(&value);
}

#[test]
fn parse_refuses_unknown_row_member() {
    let mut value = one_row();
    value["computers"][0]["decision"] = json!("approved");
    reject(&value);
}

#[test]
fn parse_requires_every_statement_member() {
    for member in ["computers", "device_fingerprint", "issued_at_ms", "v"] {
        let mut value = one_row();
        value.as_object_mut().unwrap().remove(member).unwrap();
        reject(&value);
    }
}

#[test]
fn parse_requires_every_row_member() {
    for member in ["computer", "pairing_id", "plan_digest"] {
        let mut value = one_row();
        value["computers"][0]
            .as_object_mut()
            .unwrap()
            .remove(member)
            .unwrap();
        reject(&value);
    }
}

#[test]
fn parse_requires_objects_and_computers_array() {
    reject(&json!([one_row()]));
    let mut value = one_row();
    value["computers"] = json_row(1);
    reject(&value);
    reject(&wire(vec![json!("not an object")]));
}

#[test]
fn parse_requires_text_values() {
    for member in ["device_fingerprint", "issued_at_ms", "v"] {
        let mut value = one_row();
        value[member] = json!(42);
        reject(&value);
    }
    for member in ["computer", "pairing_id", "plan_digest"] {
        let mut value = one_row();
        value["computers"][0][member] = json!(42);
        reject(&value);
    }
}

#[test]
fn parse_uses_settings_identifier_rules() {
    for text in [String::new(), "ü 🦀\n\"\\".repeat(500)] {
        let mut value = one_row();
        value["device_fingerprint"] = json!(text);
        value["computers"][0]["pairing_id"] = json!(text);
        let bytes = serde_jcs::to_vec(&value).unwrap();
        let statement = Statement::parse(&bytes).unwrap();
        assert_eq!(statement.device_fingerprint(), text);
        assert_eq!(statement.computers()[0].pairing_id(), text);
        assert_eq!(statement.to_bytes(), bytes);
    }
}

#[test]
fn parse_requires_this_version() {
    let mut value = one_row();
    value["v"] = json!("ck-update-consent/v2");
    reject(&value);
}

#[test]
fn parse_requires_unsigned_canonical_decimal_time() {
    for text in ["", "+1", "-1", "01", "18446744073709551616"] {
        let mut value = one_row();
        value["issued_at_ms"] = json!(text);
        reject(&value);
    }
    for t in [0, u64::MAX] {
        let mut value = one_row();
        value["issued_at_ms"] = json!(t.to_string());
        let bytes = serde_jcs::to_vec(&value).unwrap();
        assert_eq!(Statement::parse(&bytes).unwrap().issued_at_ms(), t);
    }
}

#[test]
fn parse_requires_lowercase_hex_64() {
    for member in ["computer", "plan_digest"] {
        for hex in [
            "a".repeat(63),
            "a".repeat(65),
            "A".repeat(64),
            "g".repeat(64),
        ] {
            let mut value = one_row();
            value["computers"][0][member] = json!(hex);
            reject(&value);
        }
    }
}

#[test]
fn parse_requires_at_least_one_computer() {
    reject(&wire(vec![]));
}

#[test]
fn parse_allows_up_to_32_computers() {
    let value = wire((1..=32).map(json_row).collect());
    let bytes = serde_jcs::to_vec(&value).unwrap();
    assert_eq!(Statement::parse(&bytes).unwrap().computers().len(), 32);
    reject(&wire((1..=33).map(json_row).collect()));
}

#[test]
fn parse_requires_computers_in_order() {
    reject(&wire(vec![json_row(2), json_row(1)]));
}

#[test]
fn parse_refuses_a_repeated_computer() {
    let mut same_computer = json_row(1);
    same_computer["pairing_id"] = json!("pair:2");
    reject(&wire(vec![json_row(1), same_computer]));
}

#[test]
fn constructor_sorts_and_refuses_duplicate_computers() {
    let row = Computer::new(COMPUTER, PAIRING, PLAN).unwrap();
    let later = Computer::new("02".repeat(32), PAIRING, PLAN).unwrap();
    let statement = Statement::new(vec![later.clone(), row.clone()], DEVICE, NOW).unwrap();
    assert_eq!(statement.computers(), &[row.clone(), later]);
    assert_eq!(Statement::parse(&statement.to_bytes()), Some(statement));
    let duplicate = Computer::new(COMPUTER, "another pairing", PLAN).unwrap();
    assert_eq!(Statement::new(vec![row, duplicate], DEVICE, NOW), None);
}

fn sign(bytes: &[u8]) -> (ApprovalKey, Vec<u8>) {
    let signer = SigningKey::from_slice(&[1; 32]).unwrap();
    let key =
        ApprovalKey::parse(signer.verifying_key().to_encoded_point(false).as_bytes()).unwrap();
    let signature: Signature = signer.sign(bytes);
    (key, signature.to_der().as_bytes().to_vec())
}

#[test]
fn approval_allows_clock_skew_at_both_ends() {
    let at = |issued, now| {
        let statement = Statement::new(
            vec![Computer::new(COMPUTER, PAIRING, PLAN).unwrap()],
            DEVICE,
            issued,
        )
        .unwrap();
        let bytes = statement.to_bytes();
        let (key, signature) = sign(&bytes);
        let asked = Asked::new(COMPUTER, PAIRING, PLAN, DEVICE, Some(now));
        verify_approval(&bytes, &signature, &asked, &key).map(|approval| approval.issued_at_ms)
    };
    assert_eq!(at(NOW - 630_000, NOW), Ok(NOW - 630_000));
    assert_eq!(at(NOW - 630_001, NOW), Err(Refusal::ApprovalExpired));
    assert_eq!(at(NOW + 30_000, NOW), Ok(NOW + 30_000));
    assert_eq!(at(NOW + 30_001, NOW), Err(Refusal::ApprovalExpired));
    assert_eq!(at(0, 0), Ok(0));
    assert_eq!(at(u64::MAX, u64::MAX), Ok(u64::MAX));
}

#[test]
fn approval_reports_the_first_refusal_and_only_time_can_be_skipped() {
    let bytes = ONE_ROW.as_bytes();
    let (key, signature) = sign(bytes);
    let mut asked = Asked::new(
        "other computer",
        PAIRING,
        "other plan",
        DEVICE,
        Some(NOW + 630_001),
    );
    assert_eq!(
        verify_approval(bytes, &[], &asked, &key),
        Err(Refusal::BadApproval)
    );
    assert_eq!(
        verify_approval(bytes, &signature, &asked, &key),
        Err(Refusal::WrongRow)
    );
    asked.computer = COMPUTER;
    assert_eq!(
        verify_approval(bytes, &signature, &asked, &key),
        Err(Refusal::ApprovalExpired)
    );
    asked.now_ms = None;
    assert_eq!(
        verify_approval(bytes, &signature, &asked, &key),
        Err(Refusal::PlanStale)
    );
    asked.plan_digest = PLAN;
    assert!(verify_approval(bytes, &signature, &asked, &key).is_ok());
    asked.pairing_id = "other pairing";
    assert_eq!(
        verify_approval(bytes, &signature, &asked, &key),
        Err(Refusal::WrongRow)
    );
    assert_eq!(
        verify_approval(bytes, &[], &asked, &key),
        Err(Refusal::BadApproval)
    );
}

#[test]
fn the_recorded_update_approvals_get_the_same_verdict() {
    fn text<'a>(value: &'a Value, member: &str) -> &'a str {
        value[member].as_str().unwrap()
    }
    fn bytes(value: &Value, member: &str) -> Vec<u8> {
        URL_SAFE_NO_PAD.decode(text(value, member)).unwrap()
    }

    let recorded: Value =
        serde_json::from_str(include_str!("../test-vectors/update.json")).unwrap();
    for case in recorded["cases"].as_array().unwrap() {
        let name = text(case, "name");
        let (asked, answer, registered) =
            (&case["asked"], &case["answer"], &case["registered_key"]);
        let statement = bytes(answer, "statement");
        let signature = bytes(answer, "signature_b64url");
        let key = ApprovalKey::parse(&bytes(registered, "public_key_b64url")).unwrap();
        assert_eq!(
            key.kind(),
            match text(registered, "form") {
                "p256_sec1" => KeyKind::P256,
                "rsa2048_spki" => KeyKind::Rsa2048,
                other => panic!("{name}: unknown key form {other}"),
            }
        );
        let asked = Asked::new(
            text(asked, "computer"),
            text(asked, "pairing_id"),
            text(asked, "plan_digest"),
            text(asked, "device_fingerprint"),
            asked["now_ms"].as_u64(),
        );
        let result = verify_approval(&statement, &signature, &asked, &key);
        if case["refusal"].is_null() {
            assert!(case["approval_check_failed"].is_null(), "{name}");
            let approved = result.unwrap_or_else(|err| panic!("{name}: {err:?}"));
            assert_eq!(
                approved.plan_digest,
                text(&case["approved"], "plan_digest"),
                "{name}"
            );
            assert_eq!(
                approved.device_fingerprint,
                text(&case["approved"], "device_fingerprint"),
                "{name}"
            );
            assert_eq!(
                Some(approved.issued_at_ms),
                case["approved"]["issued_at_ms"].as_u64(),
                "{name}"
            );

            let parsed = Statement::parse(&statement).unwrap();
            assert_eq!(parsed.to_bytes(), statement, "{name}");
            let raw: Value = serde_json::from_slice(&statement).unwrap();
            let rows = raw["computers"]
                .as_array()
                .unwrap()
                .iter()
                .rev()
                .map(|row| {
                    Computer::new(
                        text(row, "computer"),
                        text(row, "pairing_id"),
                        text(row, "plan_digest"),
                    )
                    .unwrap()
                })
                .collect();
            let constructed = Statement::new(
                rows,
                text(&raw, "device_fingerprint"),
                text(&raw, "issued_at_ms").parse().unwrap(),
            )
            .unwrap();
            assert_eq!(constructed.to_bytes(), statement, "{name}");
        } else {
            let refusal = match text(case, "refusal") {
                "BadApproval" => Refusal::BadApproval,
                "WrongRow" => Refusal::WrongRow,
                "ApprovalExpired" => Refusal::ApprovalExpired,
                "PlanStale" => Refusal::PlanStale,
                other => panic!("{name}: unknown refusal {other}"),
            };
            assert_eq!(result, Err(refusal), "{name}");
            assert_eq!(
                refusal.code(),
                text(case, "approval_check_failed"),
                "{name}"
            );
            assert!(case["approved"].is_null(), "{name}");
            if name == "noncanonical_statement" {
                assert!(key.verifies(&statement, &signature), "{name}");
            }
        }
    }
}
