use std::fs;
use std::path::Path;

use cortexkit_causes::{Cause, Causes};
use cortexkit_restore::answer::codes;
use cortexkit_restore::folder::{
    restore_json_sha256, FolderEntry, FolderError, Handoff, Refusal, Restored, RestoredStatus,
    Undone, DOCUMENT_NAME, FORMAT, MAX_DOCUMENT_BYTES, MAX_ENTRIES, PROGRESS_NAME, REFUSED_NAME,
    RESTORED_NAME, UNDONE_NAME,
};
use cortexkit_restore::plan::{LostComputer, Plan};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

fn good_doc() -> Value {
    json!({
        "format": FORMAT,
        "module": "example",
        "run": "01JTESTACCT00000000000000N",
        "restore_run": "rr_5f0c",
        "undo": "/private/path/undo/example",
        "computer": {"name": "Study", "machine_id": "01JTESTACCT00000000000000M"},
        "made_at_ms": 1798286400000_u64,
        "this_computer": false,
        "entries": [
            {"id": "example/store", "path": "example_store", "read_at_ms": 1798286390000_u64, "to": "store.db", "to_is": "file",
             "formats": {"store.db": 14, "sessions": 3}},
            {"id": "example/files", "path": "custom_files", "to": "files", "to_is": "folder"}
        ]
    })
}

fn write_doc(dir: &Path, value: &Value) {
    fs::create_dir_all(dir).unwrap();
    fs::write(dir.join(DOCUMENT_NAME), serde_json::to_vec(value).unwrap()).unwrap();
}

fn open_value_in_temp(value: &Value) -> (tempfile::TempDir, Result<Handoff, FolderError>) {
    let dir = tempfile::tempdir().unwrap();
    write_doc(dir.path(), value);
    let result = Handoff::open(dir.path(), "example");
    (dir, result)
}

#[test]
fn opens_good_documents_with_missing_optional_members_and_unknown_members() {
    let dir = tempfile::tempdir().unwrap();
    let doc = good_doc();
    write_doc(dir.path(), &doc);
    // Create the entry directories for the realistic case too.
    fs::create_dir_all(dir.path().join("example_store")).unwrap();
    fs::create_dir_all(dir.path().join("custom_files")).unwrap();

    let handoff = Handoff::open(dir.path(), "example").unwrap();
    assert_eq!(handoff.format, FORMAT);
    assert_eq!(handoff.module, "example");
    assert_eq!(handoff.run.as_deref(), Some("01JTESTACCT00000000000000N"));
    assert_eq!(handoff.restore_run.as_deref(), Some("rr_5f0c"));
    assert_eq!(handoff.undo.as_deref(), Some("/private/path/undo/example"));
    assert_eq!(
        handoff.computer.as_ref().and_then(|c| c.name.as_deref()),
        Some("Study")
    );
    assert_eq!(handoff.made_at_ms, Some(1_798_286_400_000));
    assert!(!handoff.this_computer);

    // Path comes from `path`, never built from `id`.
    let files_path = handoff.entry("example/files").unwrap();
    assert!(files_path.is_absolute());
    assert!(files_path.ends_with("custom_files"));
    assert!(!files_path.ends_with("example_files"));
    assert_eq!(
        files_path,
        handoff.root().join("custom_files"),
        "root + entry path"
    );
    assert_eq!(handoff.entries[0].formats.get("store.db"), Some(&14));
    assert_eq!(handoff.entries[0].formats.get("sessions"), Some(&3));
    assert_eq!(handoff.entries[0].to.as_deref(), Some("store.db"));
    assert!(handoff.entries[1].formats.is_empty());

    // Unknown entry id is an error, not guessed from id.
    let unknown = handoff.entry("example/not-there").unwrap_err();
    assert_eq!(unknown.code(), codes::FOLDER_UNREADABLE);

    // Optional members absent, old per-entry `format` and unknown members present.
    let minimal = json!({
        "format": FORMAT,
        "module": "example",
        "entries": [
            {"id": "unrelated/id", "path": "folder_x", "format": 14, "entry_extra": "ok"}
        ],
        "top_extra": [1, 2]
    });
    write_doc(dir.path(), &minimal);
    let opened = Handoff::open(dir.path(), "example").unwrap();
    assert_eq!(opened.run, None);
    assert_eq!(opened.restore_run, None);
    assert_eq!(opened.undo, None);
    assert_eq!(opened.entries[0].to, None);
    assert!(opened.entries[0].formats.is_empty());
    assert_eq!(opened.entries[0].digest, None);
    assert_eq!(opened.entries[0].extra["format"], json!(14));
    assert_eq!(opened.entries[0].extra["entry_extra"], json!("ok"));
    assert_eq!(opened.extra["top_extra"], json!([1, 2]));

    // Write round-trips the document to another folder and opens cleanly.
    let dest = tempfile::tempdir().unwrap();
    opened.write(dest.path()).unwrap();
    let reopened = Handoff::open(dest.path(), "example").unwrap();
    assert_eq!(reopened.entries, opened.entries);
    assert_eq!(reopened.extra, opened.extra);
    assert_eq!(
        reopen_raw_bytes(dest.path()),
        serde_json::to_vec(&opened).unwrap()
    );
}

fn reopen_raw_bytes(dir: &Path) -> Vec<u8> {
    fs::read(dir.join(DOCUMENT_NAME)).unwrap()
}

#[test]
fn document_sha256_matches_raw_file_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let mut text = serde_json::to_string_pretty(&good_doc()).unwrap();
    text.push('\n');
    fs::write(dir.path().join(DOCUMENT_NAME), text.as_bytes()).unwrap();
    let expected = format!("{:x}", Sha256::digest(text.as_bytes()));
    let handoff = Handoff::open(dir.path(), "example").unwrap();
    assert_eq!(handoff.document_sha256().unwrap(), expected);
    assert_eq!(restore_json_sha256(dir.path()).unwrap(), expected);
}

#[test]
fn refuses_another_format() {
    let mut v = good_doc();
    v["format"] = json!("engram-restore/v2");
    let (_dir, res) = open_value_in_temp(&v);
    let err = res.unwrap_err();
    assert_eq!(
        err,
        FolderError::WrongFormat {
            found: Some("engram-restore/v2".into())
        }
    );
    assert_eq!(err.code(), codes::FOLDER_UNREADABLE);

    // Positive control: only format differs from good document.
    assert!(Handoff::from_value(good_doc(), "example").is_ok());
}

#[test]
fn refuses_a_module_that_is_not_its_own() {
    let mut v = good_doc();
    v["module"] = json!("another-module");
    let (_dir, res) = open_value_in_temp(&v);
    let err = res.unwrap_err();
    assert!(matches!(err, FolderError::OtherModule { .. }));
    assert_eq!(err.code(), codes::OTHER_MODULE);

    // Positive control: same document for its own module passes.
    assert_eq!(
        Handoff::from_value(good_doc(), "example").unwrap().module,
        "example"
    );
}

#[test]
fn refuses_missing_or_non_array_entries_member() {
    let mut v = good_doc();
    v.as_object_mut().unwrap().remove("entries");
    let (_dir, res) = open_value_in_temp(&v);
    assert_eq!(res.unwrap_err(), FolderError::MissingEntries);
    assert_eq!(FolderError::MissingEntries.code(), codes::FOLDER_UNREADABLE);

    let mut v = good_doc();
    v["entries"] = json!({"example/store": "example_store"});
    let (_dir, res) = open_value_in_temp(&v);
    let err = res.unwrap_err();
    assert_eq!(err.kind(), "malformed_document");
    assert_eq!(err.code(), codes::FOLDER_UNREADABLE);
}

#[test]
fn refuses_an_entry_id_that_stands_twice() {
    let mut v = good_doc();
    v["entries"] = json!([
        {"id": "example/same", "path": "one"},
        {"id": "example/same", "path": "two"}
    ]);
    let (_dir, res) = open_value_in_temp(&v);
    let err = res.unwrap_err();
    assert_eq!(
        err,
        FolderError::DuplicateEntryId {
            id: "example/same".into()
        }
    );
    assert_eq!(err.code(), codes::FOLDER_UNREADABLE);

    v["entries"] = json!([
        {"id": "example/one", "path": "one"},
        {"id": "example/two", "path": "two"}
    ]);
    assert!(Handoff::from_value(v, "example").is_ok());
}

#[test]
fn refuses_a_path_that_stands_twice_and_a_path_inside_another() {
    // Identical path twice.
    let mut v = good_doc();
    v["entries"] = json!([
        {"id": "example/one", "path": "shared"},
        {"id": "example/two", "path": "shared"}
    ]);
    let err = Handoff::from_value(v.clone(), "example").unwrap_err();
    assert!(matches!(err, FolderError::DuplicateEntryPath { .. }));
    assert_eq!(err.code(), codes::FOLDER_UNREADABLE);

    // Path inside another entry's path, in BOTH orders.
    for paths in [["outer", "outer/inner"], ["outer/inner", "outer"]] {
        v["entries"] = json!([
            {"id": "example/one", "path": paths[0]},
            {"id": "example/two", "path": paths[1]}
        ]);
        let err = Handoff::from_value(v.clone(), "example").unwrap_err();
        assert!(
            matches!(err, FolderError::DuplicateEntryPath { .. }),
            "{paths:?}: {err}"
        );
        assert_eq!(err.code(), codes::FOLDER_UNREADABLE);
    }

    // Sibling names sharing a string prefix (outer vs outer2) are NOT nested.
    v["entries"] = json!([
        {"id": "example/one", "path": "outer"},
        {"id": "example/two", "path": "outer2"},
        {"id": "example/three", "path": "outer2_sub"}
    ]);
    assert!(Handoff::from_value(v, "example").is_ok());
}

#[test]
fn refuses_paths_that_are_absolute_empty_dot_backslash_drive_or_stream() {
    let bad_paths = [
        "",
        "/",
        "/abs/path",
        "\\abs\\path",
        ".",
        "..",
        "a/./b",
        "a/../b",
        "../escape",
        "a//b",
        "a/",
        "a\\b",
        "C:/data",
        "C:data",
        "c:/data",
        "file.txt:stream",
        "a/file.db:sqlite",
        "\\\\server\\share",
    ];
    for path in bad_paths {
        let mut v = good_doc();
        v["entries"] = json!([{"id": "example/x", "path": path}]);
        // Checked by Handoff::open from disk too, not only from_value.
        let (_dir, res) = open_value_in_temp(&v);
        let err = res.unwrap_err();
        assert!(
            matches!(err, FolderError::InvalidEntryPath { .. }),
            "{path:?}: {err:?}"
        );
        assert_eq!(err.code(), codes::FOLDER_UNREADABLE, "{path:?}");
    }

    // Clean relative nested paths with spaces, hyphens, underscores and inner dots pass.
    let mut ok = good_doc();
    ok["entries"] = json!([{"id": "example/x", "path": "my folder-a_1/sub.dir/store.db"}]);
    assert!(Handoff::from_value(ok, "example").is_ok());
}

#[test]
fn refuses_relative_paths_with_platform_aliases_and_control_characters() {
    for path in [
        "sub./entry",
        "sub /entry",
        "sub/entry\t",
        "sub/entry\u{85}",
        "CON",
        "dir/prn.db",
        "aUx.txt",
        "nul",
        "COM1",
        "dir/com9.db",
        "LPT1",
        "Lpt9.",
        "LPT9.txt",
    ] {
        for field in ["path", "to"] {
            let mut doc = good_doc();
            doc["entries"][0][field] = json!(path);
            let (_dir, result) = open_value_in_temp(&doc);
            let err = result.unwrap_err();
            assert!(
                matches!(err, FolderError::InvalidEntryPath { .. }),
                "{field}={path:?}: {err}"
            );
            assert_eq!(err.code(), codes::FOLDER_UNREADABLE);
        }
    }
    for paths in [
        ["Data", "data"],
        ["Parent", "parent/child"],
        ["parent/child", "Parent"],
    ] {
        let mut doc = good_doc();
        doc["entries"][0]["path"] = json!(paths[0]);
        doc["entries"][1]["path"] = json!(paths[1]);
        let (_dir, result) = open_value_in_temp(&doc);
        let err = result.unwrap_err();
        assert!(
            matches!(err, FolderError::DuplicateEntryPath { .. }),
            "{paths:?}: {err}"
        );
        assert_eq!(err.code(), codes::FOLDER_UNREADABLE);
    }
    let mut doc = good_doc();
    doc["entries"][0]["path"] = json!("folder/NUL-data/COM0/auxiliary");
    assert!(Handoff::from_value(doc, "example").is_ok());
}

#[cfg(unix)]
#[test]
fn verifier_and_entry_recheck_components_after_open_and_refuse_a_linked_root() {
    use std::os::unix::fs::symlink;

    let base = tempfile::tempdir().unwrap();
    let doc_root = base.path().join("handoff");
    fs::create_dir_all(doc_root.join("parent/entry")).unwrap();
    let mut doc = good_doc();
    doc["entries"] = json!([{"id":"data", "path":"parent/entry", "digest":"0".repeat(64)}]);
    write_doc(&doc_root, &doc);
    symlink(&doc_root, base.path().join("linked_root")).unwrap();
    assert!(matches!(
        Handoff::open(base.path().join("linked_root/"), "example"),
        Err(FolderError::LinkInPath { .. })
    ));
    let unopened = Handoff::from_value(doc, "example").unwrap();
    assert_eq!(unopened.entry("data").unwrap_err(), FolderError::NotOpened);

    let handoff = Handoff::open(&doc_root, "example").unwrap();
    fs::rename(doc_root.join("parent"), base.path().join("moved")).unwrap();
    symlink(base.path().join("moved"), doc_root.join("parent")).unwrap();
    assert!(matches!(
        handoff.entry("data"),
        Err(FolderError::LinkInPath { .. })
    ));
    assert!(matches!(
        handoff.verify(),
        Err(FolderError::LinkInPath { .. })
    ));
}

#[cfg(unix)]
#[test]
fn refuses_a_path_that_leaves_the_folder_through_a_link() {
    use std::os::unix::fs::symlink;

    // 1. Intermediate component symlink pointing OUTSIDE the handoff folder.
    let outside = tempfile::tempdir().unwrap();
    fs::create_dir_all(outside.path().join("sub")).unwrap();
    fs::write(outside.path().join("sub/data.db"), b"outside").unwrap();

    let dir = tempfile::tempdir().unwrap();
    symlink(outside.path(), dir.path().join("linked_parent")).unwrap();
    let mut doc = good_doc();
    doc["entries"] = json!([{"id": "example/store", "path": "linked_parent/sub"}]);
    write_doc(dir.path(), &doc);
    let err = Handoff::open(dir.path(), "example").unwrap_err();
    assert!(matches!(err, FolderError::LinkInPath { .. }), "{err:?}");
    assert_eq!(err.code(), codes::FOLDER_UNREADABLE);

    // 2. Intermediate component symlink pointing INSIDE the folder is also refused:
    // checking never follows a link.
    fs::create_dir_all(dir.path().join("real_parent/sub")).unwrap();
    symlink(
        dir.path().join("real_parent"),
        dir.path().join("inside_link"),
    )
    .unwrap();
    doc["entries"] = json!([{"id": "example/store", "path": "inside_link/sub"}]);
    write_doc(dir.path(), &doc);
    assert!(matches!(
        Handoff::open(dir.path(), "example").unwrap_err(),
        FolderError::LinkInPath { .. }
    ));

    // 3. Deep chain with a symlink two levels down (path a/b/c where b is symlink).
    symlink(outside.path(), dir.path().join("real_parent/inner_link")).unwrap();
    doc["entries"] = json!([{"id": "example/store", "path": "real_parent/inner_link/sub"}]);
    write_doc(dir.path(), &doc);
    assert!(matches!(
        Handoff::open(dir.path(), "example").unwrap_err(),
        FolderError::LinkInPath { .. }
    ));

    // Positive control: same document without the links opens cleanly.
    let clean = tempfile::tempdir().unwrap();
    fs::create_dir_all(clean.path().join("real_parent/sub")).unwrap();
    let mut clean_doc = good_doc();
    clean_doc["entries"] = json!([{"id": "example/store", "path": "real_parent/sub"}]);
    write_doc(clean.path(), &clean_doc);
    assert!(Handoff::open(clean.path(), "example").is_ok());
}

#[cfg(windows)]
#[test]
fn windows_treats_junction_reparse_points_as_links() {
    use std::os::windows::fs::MetadataExt;
    use std::process::Command;

    fn make_junction(link: &Path, target: &Path) {
        let output = Command::new("cmd")
            .arg("/c")
            .arg("mklink")
            .arg("/J")
            .arg(link)
            .arg(target)
            .output()
            .expect("run mklink /J");
        assert!(
            output.status.success(),
            "mklink /J failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let attrs = fs::symlink_metadata(link).unwrap().file_attributes();
        assert_ne!(
            attrs & 0x0400,
            0,
            "junction must carry FILE_ATTRIBUTE_REPARSE_POINT"
        );
    }

    let outside = tempfile::tempdir().unwrap();
    fs::create_dir_all(outside.path().join("sub")).unwrap();

    // Entry itself is a junction (a reparse point even when not a symlink tag).
    let dir = tempfile::tempdir().unwrap();
    let entry_junction = dir.path().join("entry_junction");
    make_junction(&entry_junction, outside.path());
    let mut doc = good_doc();
    doc["entries"] = json!([{"id": "example/store", "path": "entry_junction"}]);
    write_doc(dir.path(), &doc);
    let err = Handoff::open(dir.path(), "example").unwrap_err();
    assert!(matches!(err, FolderError::EntryLink { .. }), "{err:?}");
    assert_eq!(err.code(), codes::FOLDER_UNREADABLE);

    // Ancestor component is a junction: path leaves the folder through a reparse point.
    let nested_junc = dir.path().join("junc_parent");
    make_junction(&nested_junc, outside.path());
    doc["entries"] = json!([{"id": "example/store", "path": "junc_parent/sub"}]);
    write_doc(dir.path(), &doc);
    let err = Handoff::open(dir.path(), "example").unwrap_err();
    assert!(matches!(err, FolderError::LinkInPath { .. }), "{err:?}");
    assert_eq!(err.code(), codes::FOLDER_UNREADABLE);

    // Positive control: a real folder with the same layout opens fine.
    fs::remove_dir(dir.path().join("junc_parent")).unwrap();
    fs::create_dir_all(dir.path().join("junc_parent/sub")).unwrap();
    assert!(Handoff::open(dir.path(), "example").is_ok());
}

#[cfg(unix)]
#[test]
fn refuses_an_entry_that_is_itself_a_link_even_if_dangling() {
    use std::os::unix::fs::symlink;

    let target = tempfile::tempdir().unwrap();
    let dir = tempfile::tempdir().unwrap();
    symlink(target.path(), dir.path().join("entry_link")).unwrap();
    let mut doc = good_doc();
    doc["entries"] = json!([{"id": "example/store", "path": "entry_link"}]);
    write_doc(dir.path(), &doc);

    let err = Handoff::open(dir.path(), "example").unwrap_err();
    assert!(matches!(err, FolderError::EntryLink { .. }));
    assert_eq!(err.code(), codes::FOLDER_UNREADABLE);

    // Remove target -> dangling symlink: symlink_metadata still sees the link.
    drop(target);
    assert!(matches!(
        Handoff::open(dir.path(), "example").unwrap_err(),
        FolderError::EntryLink { .. }
    ));

    // Positive control: real directory at that path opens.
    fs::remove_file(dir.path().join("entry_link")).unwrap();
    fs::create_dir(dir.path().join("entry_link")).unwrap();
    assert!(Handoff::open(dir.path(), "example").is_ok());
}

#[test]
fn refuses_documents_over_1_mib_at_the_exact_boundary() {
    let mut v = good_doc();
    v["padding"] = json!("");
    let overhead = serde_json::to_vec(&v).unwrap().len();

    // Exactly 1 MiB is allowed ("over 1 MiB" is refused).
    let exact_pad = MAX_DOCUMENT_BYTES - overhead;
    v["padding"] = json!("a".repeat(exact_pad));
    assert_eq!(serde_json::to_vec(&v).unwrap().len(), MAX_DOCUMENT_BYTES);
    let dir = tempfile::tempdir().unwrap();
    write_doc(dir.path(), &v);
    assert!(Handoff::open(dir.path(), "example").is_ok());

    // 1 MiB + 1 byte is refused.
    let over_pad = exact_pad + 1;
    v["padding"] = json!("a".repeat(over_pad));
    assert_eq!(
        serde_json::to_vec(&v).unwrap().len(),
        MAX_DOCUMENT_BYTES + 1
    );
    write_doc(dir.path(), &v);
    let err = Handoff::open(dir.path(), "example").unwrap_err();
    assert_eq!(
        err,
        FolderError::DocumentTooLarge {
            bytes: (MAX_DOCUMENT_BYTES + 1) as u64
        }
    );
    assert_eq!(err.code(), codes::FOLDER_UNREADABLE);
}

#[test]
fn refuses_more_than_4096_entries_at_the_exact_boundary() {
    let make_entries = |n: usize| -> Vec<Value> {
        (0..n)
            .map(|i| json!({"id": format!("example/e{i}"), "path": format!("dir_{i}")}))
            .collect()
    };
    let mut v = good_doc();
    v["entries"] = Value::Array(make_entries(MAX_ENTRIES));
    assert!(Handoff::from_value(v.clone(), "example").is_ok());

    v["entries"] = Value::Array(make_entries(MAX_ENTRIES + 1));
    let (_dir, res) = open_value_in_temp(&v);
    let err = res.unwrap_err();
    assert_eq!(
        err,
        FolderError::TooManyEntries {
            count: MAX_ENTRIES + 1
        }
    );
    assert_eq!(err.code(), codes::FOLDER_UNREADABLE);
}

#[test]
fn run_length_and_charset_bounded_without_demanding_hex_or_ulid_shape() {
    for good in [
        "0123456789abcdef0123456789abcdef".to_owned(), // 32 lowercase hex
        "01JTESTACCT00000000000000N".to_owned(),       // 26 older form
        "r_5f-0c".to_owned(),                          // opaque id for logs
        "A".repeat(64),
    ] {
        let mut v = good_doc();
        v["run"] = json!(good);
        assert!(Handoff::from_value(v, "example").is_ok(), "{good}");
    }
    for bad in ["", "a".repeat(65).as_str(), "run with space", "run/slash"] {
        let mut v = good_doc();
        v["run"] = json!(bad);
        let err = Handoff::from_value(v, "example").unwrap_err();
        assert_eq!(
            err,
            FolderError::InvalidRun {
                value: bad.to_owned()
            }
        );
        assert_eq!(err.code(), codes::FOLDER_UNREADABLE);
    }
}

#[test]
fn malformed_documents_and_missing_folder_are_folder_unreadable() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join(DOCUMENT_NAME), b"{not json").unwrap();
    let err = Handoff::open(dir.path(), "example").unwrap_err();
    assert_eq!(err.kind(), "malformed_document");
    assert_eq!(err.code(), codes::FOLDER_UNREADABLE);

    // No restore.json at all.
    let empty = tempfile::tempdir().unwrap();
    let err = Handoff::open(empty.path(), "example").unwrap_err();
    assert_eq!(err.code(), codes::FOLDER_UNREADABLE);

    // Missing module member.
    let mut no_module = good_doc();
    no_module.as_object_mut().unwrap().remove("module");
    let (_dir, res) = open_value_in_temp(&no_module);
    assert_eq!(res.unwrap_err(), FolderError::MissingModule);

    // Digest present but not 64 lowercase hex.
    let mut bad_digest = good_doc();
    bad_digest["entries"][0]["digest"] = json!("sha256:ABCD");
    let err = Handoff::from_value(bad_digest, "example").unwrap_err();
    assert_eq!(err.kind(), "invalid_digest");
    assert_eq!(err.code(), codes::FOLDER_UNREADABLE);

    // Document path itself being a link is refused.
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let real = tempfile::tempdir().unwrap();
        write_doc(real.path(), &good_doc());
        let holder = tempfile::tempdir().unwrap();
        symlink(
            real.path().join(DOCUMENT_NAME),
            holder.path().join(DOCUMENT_NAME),
        )
        .unwrap();
        let err = Handoff::open(holder.path(), "example").unwrap_err();
        assert_eq!(err.code(), codes::FOLDER_UNREADABLE);
    }
}

#[test]
fn handoff_verify_checks_entry_digests_sorted_by_path_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let entry_dir = dir.path().join("store_entry");
    fs::create_dir_all(entry_dir.join("sub")).unwrap();
    fs::write(entry_dir.join("b.txt"), b"second file\n").unwrap();
    fs::write(entry_dir.join("A.txt"), b"first uppercase\n").unwrap();
    fs::write(entry_dir.join("sub/a.bin"), [0_u8, 1, 2, 255]).unwrap();

    // Compute the expected digest independently from the contract definition.
    let mut items = vec![
        ("A.txt", b"first uppercase\n".to_vec()),
        ("b.txt", b"second file\n".to_vec()),
        ("sub/a.bin", vec![0_u8, 1, 2, 255]),
    ];
    items.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    let mut stream = Vec::new();
    for (path, content) in &items {
        let file_hex = format!("{:x}", Sha256::digest(content));
        stream.extend_from_slice(format!("{file_hex}  {path}\n").as_bytes());
    }
    let digest = format!("{:x}", Sha256::digest(&stream));

    let mut doc = good_doc();
    doc["entries"] = json!([
        {"id": "example/store", "path": "store_entry", "digest": digest},
        {"id": "example/no-digest", "path": "missing_on_disk_and_no_digest"}
    ]);
    write_doc(dir.path(), &doc);

    let handoff = Handoff::open(dir.path(), "example").unwrap();
    handoff.verify().unwrap();

    let mut read = Vec::new();
    handoff.verify_with(|bytes| read.push(bytes)).unwrap();
    let all: u64 = items.iter().map(|(_, content)| content.len() as u64).sum();
    assert_eq!(read.last(), Some(&all));
    assert!(read.windows(2).all(|pair| pair[0] < pair[1]), "{read:?}");

    // Change one byte of one file: verify now refuses with its own variant.
    fs::write(entry_dir.join("b.txt"), b"second file!\n").unwrap();
    let err = handoff.verify().unwrap_err();
    assert!(
        matches!(err, FolderError::DigestMismatch { ref id, .. } if id == "example/store"),
        "{err:?}"
    );
    assert_eq!(err.code(), codes::FOLDER_UNREADABLE);

    // Restore content -> passes again (proves content check, not state).
    fs::write(entry_dir.join("b.txt"), b"second file\n").unwrap();
    handoff.verify().unwrap();

    // An entry with a digest whose folder is missing fails verify, and verify
    // is callable on a freshly opened Handoff (docs say when to call it).
    let mut doc2 = good_doc();
    doc2["entries"] = json!([
        {"id": "example/missing", "path": "absent_entry", "digest": "0".repeat(64)}
    ]);
    write_doc(dir.path(), &doc2);
    let h2 = Handoff::open(dir.path(), "example").unwrap();
    assert_eq!(h2.verify().unwrap_err().code(), codes::FOLDER_UNREADABLE);
}

#[cfg(unix)]
#[test]
fn verify_refuses_line_breaks_and_links_inside_entry() {
    use std::os::unix::fs::symlink;

    let dir = tempfile::tempdir().unwrap();
    let entry_dir = dir.path().join("store_entry");
    fs::create_dir_all(&entry_dir).unwrap();
    fs::write(entry_dir.join("bad\nname.txt"), b"x").unwrap();
    let mut doc = good_doc();
    doc["entries"] = json!([
        {"id": "example/store", "path": "store_entry", "digest": "0".repeat(64)}
    ]);
    write_doc(dir.path(), &doc);
    let h = Handoff::open(dir.path(), "example").unwrap();
    let err = h.verify().unwrap_err();
    assert_eq!(err.kind(), "invalid_file_name");
    assert_eq!(err.code(), codes::FOLDER_UNREADABLE);

    fs::remove_file(entry_dir.join("bad\nname.txt")).unwrap();
    fs::write(entry_dir.join("ok.txt"), b"ok").unwrap();
    symlink("/etc/passwd", entry_dir.join("escape-link")).unwrap();
    assert_eq!(h.verify().unwrap_err().kind(), "link_inside_entry");
}

// Some filesystems (including APFS) refuse to create a non-UTF-8 name.
#[cfg(target_os = "linux")]
#[test]
fn verify_refuses_non_utf8_file_names() {
    use std::os::unix::ffi::OsStrExt;

    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("files");
    fs::create_dir(&entry).unwrap();
    fs::write(
        entry.join(std::ffi::OsStr::from_bytes(b"bad-\xff-name")),
        b"file",
    )
    .unwrap();
    let mut doc = good_doc();
    doc["entries"] = json!([{"id":"example/files", "path":"files", "digest":"0".repeat(64)}]);
    write_doc(dir.path(), &doc);
    let h = Handoff::open(dir.path(), "example").unwrap();
    let err = h.verify().unwrap_err();
    assert_eq!(err.kind(), "invalid_file_name");
    assert_eq!(err.code(), codes::FOLDER_UNREADABLE);
}

#[test]
fn a_document_that_cant_be_read_is_refused_too() {
    let dir = tempfile::tempdir().unwrap();
    let document = dir.path().join("restored.json");
    std::fs::write(&document, r#"{"format":"engram-restore/v2"}"#).unwrap();
    assert!(Restored::take(dir.path()).is_err());
    assert!(matches!(
        Restored::refuse_in(dir.path(), "Not a code"),
        Err(FolderError::InvalidRefusalCode { .. })
    ));
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    Restored::refuse_in(dir.path(), "update_required").unwrap();
    assert!(document.exists());
    let refusal: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.path().join("restored-refused.json")).unwrap())
            .unwrap();
    assert_eq!(refusal, json!({"code": "update_required"}));
    assert_eq!(
        format!("{:?}", Restored::status(dir.path()).unwrap()),
        r#"Refused { code: "update_required" }"#
    );
}

#[test]
fn a_start_can_say_why_it_refuses_the_data() {
    let dir = tempfile::tempdir().unwrap();
    let handoff = Handoff::from_value(good_doc(), "example").unwrap();
    Restored::write(dir.path(), &handoff, 1_798_290_000_000).unwrap();
    let taken = Restored::take(dir.path()).unwrap().expect("present");
    let causes = Causes::new(vec![Cause::new("chat_key_unreadable", "permission")]).unwrap();
    let refusal = Refusal::new("chat_key_unreadable")
        .with_value("chats", 3)
        .with_causes(&causes);
    taken.refuse_with(&refusal).unwrap();

    assert_eq!(Restored::refusal(dir.path()).unwrap(), Some(refusal));
    // Whoever only knows the code still has it.
    assert_eq!(
        taken.already_refused().unwrap().as_deref(),
        Some("chat_key_unreadable")
    );
    assert_eq!(
        Restored::status(dir.path()).unwrap(),
        RestoredStatus::Refused {
            code: "chat_key_unreadable".into()
        }
    );

    // What a newer version writes there never hides the code.
    std::fs::write(
        dir.path().join(REFUSED_NAME),
        r#"{"code":"no_room","values":[1],"later":[1]}"#,
    )
    .unwrap();
    assert_eq!(
        Restored::refusal(dir.path()).unwrap(),
        Some(Refusal::new("no_room"))
    );
}

#[test]
fn restored_take_done_refuse_progress_and_status_for_ck() {
    let data = tempfile::tempdir().unwrap();

    // No restored.json yet.
    assert_eq!(
        Restored::status(data.path()).unwrap(),
        RestoredStatus::TakenOver
    );
    assert!(Restored::take(data.path()).unwrap().is_none());

    // ck writes restored.json = document + restored_at_ms.
    let handoff = Handoff::from_value(good_doc(), "example").unwrap();
    Restored::write(data.path(), &handoff, 1_798_290_000_000).unwrap();

    assert_eq!(
        Restored::status(data.path()).unwrap(),
        RestoredStatus::Pending { progress: None }
    );
    let taken = Restored::take(data.path()).unwrap().expect("present");
    assert_eq!(taken.restored_at_ms, 1_798_290_000_000);
    assert_eq!(taken.already_refused().unwrap(), None);
    assert_eq!(taken.handoff.module, "example");

    // Module needs longer: writes progress -> status Pending with progress.
    taken.write_progress(1, None, "chats").unwrap();
    match Restored::status(data.path()).unwrap() {
        RestoredStatus::Pending { progress: Some(p) } => {
            assert_eq!(p.done, 1);
            assert_eq!(p.total, None);
            assert_eq!(p.what.as_str(), "chats");
        }
        other => panic!("expected pending with progress, got {other:?}"),
    }

    // Refuse: leaves restored.json and writes restored-refused.json; ck sees Refused first.
    taken.refuse("update_required").unwrap();
    assert!(
        data.path().join(RESTORED_NAME).exists(),
        "restored.json left in place"
    );
    let raw_refusal: Value =
        serde_json::from_slice(&fs::read(data.path().join(REFUSED_NAME)).unwrap()).unwrap();
    assert_eq!(raw_refusal, json!({"code": "update_required"}));
    assert_eq!(
        Restored::status(data.path()).unwrap(),
        RestoredStatus::Refused {
            code: "update_required".into()
        }
    );

    // The service may start the module once more: that start finds the refusal
    // and doesn't take the data over after all.
    let started_again = Restored::take(data.path()).unwrap().expect("present");
    assert_eq!(
        started_again.already_refused().unwrap().as_deref(),
        Some("update_required")
    );

    // Invalid refusal codes are refused and never overwrite a good refusal.
    for bad in ["", "Bad", "1x", "a b"] {
        assert!(matches!(
            taken.refuse(bad),
            Err(FolderError::InvalidRefusalCode { .. })
        ));
    }
    assert_eq!(
        Restored::status(data.path()).unwrap(),
        RestoredStatus::Refused {
            code: "update_required".into()
        }
    );

    // Second scenario: module takes data over -> done() deletes restored.json.
    Restored::write(data.path(), &handoff, 1_798_290_000_001).unwrap();
    fs::remove_file(data.path().join(REFUSED_NAME)).unwrap();
    let taken = Restored::take(data.path()).unwrap().unwrap();
    taken.done().unwrap();
    assert!(!data.path().join(RESTORED_NAME).exists());
    assert_eq!(
        Restored::status(data.path()).unwrap(),
        RestoredStatus::TakenOver
    );
    assert!(Restored::take(data.path()).unwrap().is_none());
    // done() is idempotent.
    taken.done().unwrap();

    // Module-specific refusal code also works for `ck`.
    let taken2 = {
        Restored::write(data.path(), &handoff, 1_798_290_000_002).unwrap();
        Restored::take(data.path()).unwrap().unwrap()
    };
    taken2.refuse("module_cannot_open_store").unwrap();
    assert_eq!(
        RestoredStatus::read(data.path()).unwrap(),
        RestoredStatus::Refused {
            code: "module_cannot_open_store".into()
        }
    );
}

#[test]
fn status_replaces_files_atomically_while_readers_poll_without_sleep() {
    use std::io::Read;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Barrier;

    let data = tempfile::tempdir().unwrap();
    let path = data.path();
    let handoff = Handoff::from_value(good_doc(), "example").unwrap();
    Restored::write(path, &handoff, 1).unwrap();
    let restored = Restored::take(path).unwrap().unwrap();

    // A previous interrupted writer must not block a new publication.
    let leftover = path.join(".restore-abandoned");
    fs::write(&leftover, b"unfinished JSON").unwrap();
    restored.refuse("initial").unwrap();
    restored.write_progress(0, None, "initial").unwrap();

    let files = [REFUSED_NAME, PROGRESS_NAME];
    let mut old = files.map(|name| fs::File::open(path.join(name)).unwrap());
    let started = Barrier::new(2);
    let done = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let reader = scope.spawn(|| {
            let mut reads = 0;
            let poll = || {
                let refusal: Value =
                    serde_json::from_slice(&fs::read(path.join(REFUSED_NAME)).unwrap()).unwrap();
                assert!(refusal["code"]
                    .as_str()
                    .is_some_and(|code| matches!(code, "initial" | "still_busy")));
                let progress: Value =
                    serde_json::from_slice(&fs::read(path.join(PROGRESS_NAME)).unwrap()).unwrap();
                let what = progress["progress"]["what"].as_str().unwrap();
                assert!(what == "initial" || what.len() == 32_000);
                assert!(progress["progress"]["done"].is_u64());
            };
            started.wait();
            loop {
                poll();
                reads += 1;
                if done.load(Ordering::Acquire) {
                    break;
                }
            }
            reads
        });
        started.wait();
        let write = || -> Result<(), FolderError> {
            let what = "x".repeat(32_000);
            for step in 1..=64 {
                restored.refuse("still_busy")?;
                restored.write_progress(step, None, what.as_str())?;
            }
            Ok(())
        };
        let written = write();
        done.store(true, Ordering::Release);
        assert!(reader.join().unwrap() > 0);
        written.unwrap();
    });
    // An open handle still reads the old complete file. This also distinguishes
    // replacement from in-place truncation even if polling hit no partial write.
    for (file, expected) in old.iter_mut().zip([
        json!({"code":"initial"}),
        json!({"progress":{"done":0,"what":"initial"}}),
    ]) {
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).unwrap();
        assert_eq!(serde_json::from_slice::<Value>(&bytes).unwrap(), expected);
    }
    assert_eq!(fs::read(leftover).unwrap(), b"unfinished JSON");
}

#[test]
fn a_destination_is_named_completely_or_not_at_all() {
    use cortexkit_restore::folder::Destination;

    let entry = |to: Option<&str>, to_is: Option<&str>| {
        let mut entry = FolderEntry::new("example/store", "example_store");
        entry.to = to.map(Into::into);
        entry.to_is = to_is.map(Into::into);
        entry
    };
    assert_eq!(
        entry(Some("store.db"), Some("file")).destination(),
        Some(Destination::File("store.db"))
    );
    assert_eq!(
        entry(Some("files"), Some("folder")).destination(),
        Some(Destination::Folder("files"))
    );
    for (to, to_is) in [
        (Some("store.db"), None),
        (None, Some("file")),
        (Some("store.db"), Some("socket")),
        (None, None),
    ] {
        assert_eq!(entry(to, to_is).destination(), None, "{to:?} {to_is:?}");
    }
}

#[test]
fn a_folder_has_to_be_from_the_computer_that_the_plan_names() {
    let folder = |this_computer: bool, machine_id: Option<&str>| {
        let mut document = json!({
            "format": "engram-restore/v1", "module": "demo",
            "this_computer": this_computer, "entries": [],
        });
        if let Some(id) = machine_id {
            document["computer"] = json!({ "machine_id": id, "name": "Study" });
        }
        Handoff::from_value(document, "demo").unwrap()
    };
    let plan = |this_computer: bool, machine_id: Option<&str>| {
        let mut plan = Plan::default();
        plan.this_computer = this_computer;
        plan.lost = machine_id.map(|id| LostComputer {
            machine_id: id.to_owned(),
            ..LostComputer::default()
        });
        plan
    };
    // Whether both say "this computer", the folder's id, the plan's id, and the answer.
    for (words, folder_id, plan_id, agrees) in [
        ((false, false), Some("old"), Some("old"), true),
        ((false, false), None, None, true),
        ((false, false), Some("other"), Some("old"), false),
        ((false, false), Some("old"), None, false),
        ((false, false), None, Some("old"), false),
        ((true, true), Some("here"), None, true),
        // This computer stands in the account a second time.
        ((true, true), Some("here"), Some("old"), true),
        ((true, false), Some("old"), Some("old"), false),
        ((false, true), Some("old"), Some("old"), false),
        ((true, false), None, None, false),
    ] {
        let answer = folder(words.0, folder_id).check_source(&plan(words.1, plan_id));
        let case = format!("{words:?} {folder_id:?} {plan_id:?}");
        assert_eq!(answer.is_ok(), agrees, "{case}");
        if let Err(error) = answer {
            assert_eq!(error.code(), codes::FOLDER_UNREADABLE, "{case}");
        }
    }
}

#[test]
fn an_undo_leaves_a_sign_until_the_module_has_moved_its_due_times() {
    let data = tempfile::tempdir().unwrap();
    assert!(Undone::take(data.path()).unwrap().is_none());

    Undone::write(data.path(), "rr_5f0c", 1_798_290_000_000, 1_798_380_000_000).unwrap();
    let path = data.path().join(UNDONE_NAME);
    let written: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(
        written,
        json!({"v": 1, "restore_run": "rr_5f0c", "restored_at_ms": 1_798_290_000_000_u64, "undone_at_ms": 1_798_380_000_000_u64})
    );

    let undone = Undone::take(data.path()).unwrap().expect("present");
    assert_eq!(undone.restore_run, "rr_5f0c");
    assert_eq!(undone.restored_at_ms, 1_798_290_000_000);
    assert_eq!(undone.undone_at_ms, 1_798_380_000_000);
    undone.done().unwrap();
    undone.done().unwrap();
    assert!(!path.exists());

    for unreadable in [
        "{",
        r#"{"v":2,"restore_run":"r","restored_at_ms":1,"undone_at_ms":2}"#,
    ] {
        fs::write(&path, unreadable).unwrap();
        assert!(Undone::take(data.path()).is_err(), "{unreadable}");
    }
}
