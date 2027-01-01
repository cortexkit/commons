use cortexkit_restore::manifest::{EntryRule, How, ManifestError, Replaces, RestoreMember};
use serde_json::{json, Value};

fn base() -> Value {
    json!({
        "how": "command",
        "after": ["example-dep"],
        "replaces": "folder",
        "copies": false
    })
}

#[test]
fn manifest_accepts_good_members_and_applies_defaults() {
    let minimal = RestoreMember::from_value(&json!({"how": "copy"}), "example").unwrap();
    assert_eq!(minimal.how, How::Copy);
    assert_eq!(minimal.how_joined, None);
    assert!(minimal.after.is_empty());
    assert_eq!(minimal.replaces, Replaces::Folder);
    assert!(!minimal.copies);
    assert!(minimal.aside.is_empty());
    assert!(minimal.entries.is_empty());
    assert!(minimal.secrets.is_empty());
    assert!(minimal.keep_settings.is_empty());
    assert!(minimal.extra.is_empty());

    let full = json!({
        "how": "command",
        "how_joined": "running",
        "after": ["example-dep", "example-second"],
        "replaces": "entries",
        "aside": ["cache/index.db", "state/sub"],
        "copies": true,
        "entries": {"example/local-history": "this_computer"},
        "secrets": ["example-service."],
        "keep_settings": ["/port", "/paths/folder", "/escaped~0~1"],
        "future_member": {"nested": [1, 2, 3]}
    });
    let member = RestoreMember::from_value(&full, "example").unwrap();
    assert_eq!(member.how_joined, Some(How::Running));
    assert_eq!(member.replaces, Replaces::Entries);
    assert!(member.copies);
    assert_eq!(member.aside, vec!["cache/index.db", "state/sub"]);
    assert_eq!(
        member.entries.get("example/local-history"),
        Some(&EntryRule::ThisComputer)
    );
    assert_eq!(member.secrets, vec!["example-service."]);
    assert_eq!(member.keep_settings.len(), 3);

    // Unknown members pass and survive a write.
    let encoded = member.to_value().unwrap();
    assert_eq!(encoded["future_member"], json!({"nested": [1, 2, 3]}));
    let again: RestoreMember = serde_json::from_value(encoded).unwrap();
    assert_eq!(again, member);

    let wrapped = json!({"name": "example", "restore": full});
    assert_eq!(
        RestoreMember::from_manifest(&wrapped, "example").unwrap(),
        member
    );
    assert_eq!(
        RestoreMember::from_manifest(&json!({}), "example")
            .unwrap_err()
            .kind(),
        "missing_restore"
    );
}

#[test]
fn manifest_refuses_missing_unknown_or_mistyped_how() {
    assert_eq!(
        RestoreMember::from_value(&json!({}), "example").unwrap_err(),
        ManifestError::MissingHow
    );
    let mut v = base();
    v["how"] = json!("teleport");
    let err = RestoreMember::from_value(&v, "example").unwrap_err();
    assert_eq!(err.kind(), "unknown_how");
    assert!(matches!(
        err,
        ManifestError::UnknownHow { field: "how", .. }
    ));

    for wrong in [json!(5), json!(true), json!(null), json!(["copy"])] {
        let mut v = base();
        v["how"] = wrong;
        assert_eq!(
            RestoreMember::from_value(&v, "example").unwrap_err(),
            ManifestError::WrongType { field: "how" }
        );
    }
    for how in ["copy", "command", "running", "nothing"] {
        let mut v = base();
        v["how"] = json!(how);
        assert!(RestoreMember::from_value(&v, "example").is_ok(), "{how}");
    }
}

#[test]
fn manifest_refuses_unknown_how_joined_and_unknown_replaces() {
    let mut v = base();
    v["how_joined"] = json!("teleport");
    assert_eq!(
        RestoreMember::from_value(&v, "example").unwrap_err().kind(),
        "unknown_how_joined"
    );
    v["how_joined"] = json!(null);
    assert!(matches!(
        RestoreMember::from_value(&v, "example").unwrap_err(),
        ManifestError::WrongType {
            field: "how_joined"
        }
    ));

    let mut v = base();
    v["replaces"] = json!("everything");
    assert_eq!(
        RestoreMember::from_value(&v, "example").unwrap_err(),
        ManifestError::UnknownReplaces {
            value: "everything".to_owned()
        }
    );
    v["replaces"] = json!(false);
    assert!(matches!(
        RestoreMember::from_value(&v, "example").unwrap_err(),
        ManifestError::WrongType { field: "replaces" }
    ));
    for replaces in ["folder", "entries"] {
        let mut v = base();
        v["replaces"] = json!(replaces);
        assert!(RestoreMember::from_value(&v, "example").is_ok());
    }
}

#[test]
fn manifest_refuses_unknown_values_of_how_joined_replaces_and_entry_rules() {
    let mut v = base();
    v["how_joined"] = json!("other");
    assert!(matches!(
        RestoreMember::from_value(&v, "example").unwrap_err(),
        ManifestError::UnknownHow {
            field: "how_joined",
            ..
        }
    ));

    v = base();
    v["entries"] = json!({"example/history": "always"});
    assert!(matches!(
        RestoreMember::from_value(&v, "example").unwrap_err(),
        ManifestError::InvalidEntryRule { .. }
    ));
    v["entries"] = json!([]);
    assert!(matches!(
        RestoreMember::from_value(&v, "example").unwrap_err(),
        ManifestError::WrongType { field: "entries" }
    ));

    v = base();
    v["copies"] = json!("true");
    assert_eq!(
        RestoreMember::from_value(&v, "example").unwrap_err(),
        ManifestError::WrongType { field: "copies" }
    );
    v = base();
    v["after"] = json!(["example-dep", 7]);
    assert_eq!(
        RestoreMember::from_value(&v, "example").unwrap_err(),
        ManifestError::WrongType { field: "after" }
    );
    assert_eq!(
        RestoreMember::from_value(&json!("command"), "example").unwrap_err(),
        ManifestError::NotAnObject
    );
}

#[test]
fn manifest_enforces_every_count_limit_at_its_exact_boundary() {
    // after: 32 ok, 33 refused
    let mut v = base();
    v["after"] = Value::Array((0..32).map(|i| json!(format!("m{i}"))).collect());
    assert!(RestoreMember::from_value(&v, "example").is_ok());
    v["after"] = Value::Array((0..33).map(|i| json!(format!("m{i}"))).collect());
    assert_eq!(
        RestoreMember::from_value(&v, "example").unwrap_err(),
        ManifestError::TooManyAfter { count: 33 }
    );

    // entries: 256 ok, 257 refused
    let entries_map = |n: usize| {
        let mut map = serde_json::Map::new();
        for i in 0..n {
            map.insert(format!("example/e{i}"), json!("this_computer"));
        }
        Value::Object(map)
    };
    v = base();
    v["entries"] = entries_map(256);
    assert!(RestoreMember::from_value(&v, "example").is_ok());
    v["entries"] = entries_map(257);
    assert_eq!(
        RestoreMember::from_value(&v, "example").unwrap_err(),
        ManifestError::TooManyEntries { count: 257 }
    );

    // secrets: 16 ok, 17 refused
    let prefixes = |n: usize| Value::Array((0..n).map(|i| json!(format!("p{i}."))).collect());
    v = base();
    v["secrets"] = prefixes(16);
    assert!(RestoreMember::from_value(&v, "example").is_ok());
    v["secrets"] = prefixes(17);
    assert_eq!(
        RestoreMember::from_value(&v, "example").unwrap_err(),
        ManifestError::TooManySecrets { count: 17 }
    );

    // aside: 16 ok, 17 refused (with replaces entries)
    v = base();
    v["replaces"] = json!("entries");
    v["aside"] = Value::Array((0..16).map(|i| json!(format!("aside/f{i}"))).collect());
    assert!(RestoreMember::from_value(&v, "example").is_ok());
    v["aside"] = Value::Array((0..17).map(|i| json!(format!("aside/f{i}"))).collect());
    assert_eq!(
        RestoreMember::from_value(&v, "example").unwrap_err(),
        ManifestError::TooManyAside { count: 17 }
    );

    // keep_settings: 64 ok, 65 refused
    v = base();
    v["keep_settings"] = Value::Array((0..64).map(|i| json!(format!("/key{i}"))).collect());
    assert!(RestoreMember::from_value(&v, "example").is_ok());
    v["keep_settings"] = Value::Array((0..65).map(|i| json!(format!("/key{i}"))).collect());
    assert_eq!(
        RestoreMember::from_value(&v, "example").unwrap_err(),
        ManifestError::TooManyKeepSettings { count: 65 }
    );
}

#[test]
fn manifest_refuses_secret_prefixes_that_could_overreach() {
    let valid = ["a.", "a-", "ex_1.", "0123456789abcdefghijklmnopqrstuvwxyz-"];
    for prefix in valid {
        let mut v = base();
        v["secrets"] = json!([prefix]);
        assert!(RestoreMember::from_value(&v, "example").is_ok(), "{prefix}");
    }
    let max_ok = format!("{}.", "a".repeat(127));
    assert_eq!(max_ok.chars().count(), 128);
    let mut v = base();
    v["secrets"] = json!([max_ok]);
    assert!(RestoreMember::from_value(&v, "example").is_ok());

    let too_long = format!("{}.", "a".repeat(128));
    for bad in [
        "a",
        ".",
        "ab",
        "A.",
        "a/b.",
        "a b.",
        "ex:.",
        "ex*",
        too_long.as_str(),
    ] {
        let mut v = base();
        v["secrets"] = json!([bad]);
        assert_eq!(
            RestoreMember::from_value(&v, "example").unwrap_err(),
            ManifestError::InvalidSecretPrefix {
                prefix: bad.to_owned()
            },
            "prefix {bad:?}"
        );
    }
}

#[test]
fn manifest_refuses_a_module_in_its_own_after() {
    let mut v = base();
    v["after"] = json!(["other-module", "example"]);
    assert_eq!(
        RestoreMember::from_value(&v, "example").unwrap_err(),
        ManifestError::SelfInAfter {
            module: "example".to_owned()
        }
    );
    // Self-reference is checked against whichever own_module is passed.
    assert!(RestoreMember::from_value(&v, "other-module").is_err());
    assert!(RestoreMember::from_value(&v, "third-module").is_ok());
}

#[test]
fn manifest_refuses_bad_aside_paths_and_aside_outside_replaces_entries() {
    for path in [
        "",
        "/abs",
        ".",
        "..",
        "a/./b",
        "a/../b",
        "a\\b",
        "C:/x",
        "a/file:stream",
        "a//b",
        "a/",
    ] {
        let mut v = base();
        v["replaces"] = json!("entries");
        v["aside"] = json!([path]);
        assert_eq!(
            RestoreMember::from_value(&v, "example").unwrap_err(),
            ManifestError::InvalidAsidePath {
                path: path.to_owned()
            },
            "aside {path:?}"
        );
    }

    for replaces in [None, Some("folder")] {
        let mut v = base();
        match replaces {
            Some(r) => v["replaces"] = json!(r),
            None => {
                v.as_object_mut().unwrap().remove("replaces");
            }
        }
        v["aside"] = json!(["cache.tmp"]);
        assert_eq!(
            RestoreMember::from_value(&v, "example").unwrap_err(),
            ManifestError::AsideWithoutEntriesReplace
        );
    }

    // Empty aside is fine even when replaces is folder.
    let mut ok = base();
    ok["aside"] = json!([]);
    assert!(RestoreMember::from_value(&ok, "example").is_ok());
}

#[test]
fn manifest_refuses_non_rfc6901_keep_settings_pointers() {
    for bad in ["/a~2b", "/a~", "plain/key", "#/pointer", "no-slash"] {
        let mut v = base();
        v["keep_settings"] = json!([bad]);
        assert_eq!(
            RestoreMember::from_value(&v, "example").unwrap_err(),
            ManifestError::InvalidKeepSettingsPointer {
                pointer: bad.to_owned()
            },
            "pointer {bad:?}"
        );
    }
    for good in ["", "/", "/a/b", "/a~0b~1c", "/é/1"] {
        let mut v = base();
        v["keep_settings"] = json!([good]);
        assert!(
            RestoreMember::from_value(&v, "example").is_ok(),
            "pointer {good:?} should be valid"
        );
    }
}

#[test]
fn only_a_plain_true_asks_for_the_first_check() {
    let member = |value: serde_json::Value| {
        RestoreMember::from_value(&json!({"how": "command", "check_first": value}), "example")
            .unwrap()
    };
    let first = member(json!(true));
    assert!(first.check_first());
    assert_eq!(first.to_value().unwrap()["check_first"], json!(true));
    for other in [json!(false), json!("true"), json!(1), json!(null)] {
        assert!(!member(other).check_first());
    }
}
