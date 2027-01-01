use std::path::Path;

use cortexkit_restore::call::{Call, CallKind, USAGE};

#[test]
fn all_four_call_forms_parse_in_any_option_order_with_run_and_json() {
    // --here
    for args in [
        &["--here"][..],
        &["--here", "--json"][..],
        &["--json", "--here", "--run", "rr_abc"][..],
        &["--run", "rr_abc", "--json", "--here"][..],
    ] {
        let call = Call::parse(args).unwrap_or_else(|e| panic!("{args:?}: {e}"));
        assert!(call.is_here());
        assert_eq!(call.kind, CallKind::Here);
        assert_eq!(call.folder(), None);
    }

    // <folder> --check
    for args in [
        &["/backup/f", "--check"][..],
        &["--check", "--json", "/backup/f"][..],
        &["--run", "rr_abc", "/backup/f", "--check", "--json"][..],
    ] {
        let call = Call::parse(args).unwrap();
        assert!(call.is_check());
        assert!(!call.is_here());
        assert_eq!(call.folder(), Some(Path::new("/backup/f")));
        assert!(!call.replace());
        assert_eq!(
            call.run.as_deref(),
            args.windows(2).find(|w| w[0] == "--run").map(|w| w[1])
        );
    }

    // <folder> [--run <id>] [--replace] without --check
    let plain = Call::parse(["/backup/f", "--json"]).unwrap();
    assert_eq!(
        plain.kind,
        CallKind::TakeOver {
            folder: "/backup/f".into(),
            replace: false
        }
    );
    assert!(plain.json);
    assert_eq!(plain.run, None);

    let replace = Call::parse(["--replace", "--json", "/backup/f"]).unwrap();
    assert!(replace.replace());
    assert_eq!(replace.folder(), Some(Path::new("/backup/f")));

    let run_take = Call::parse(["--json", "--run", "rr_9", "/backup/f"]).unwrap();
    assert_eq!(run_take.run.as_deref(), Some("rr_9"));
    assert!(!run_take.replace());

    // --undo <folder> [--run <id>] --json
    for args in [
        &["--undo", "/undo/f", "--json"][..],
        &["--json", "--undo", "/undo/f"][..],
        &["--run", "rr_abc", "--undo", "/undo/f", "--json"][..],
    ] {
        let call = Call::parse(args).unwrap();
        assert!(call.is_undo());
        assert_eq!(call.undo_folder(), Some(Path::new("/undo/f")));
        assert_eq!(call.folder(), None);
    }
}

#[test]
fn json_flag_is_stored_and_not_required_by_parser() {
    let call = Call::parse(["/backup/f"]).unwrap();
    assert!(!call.json);
    let here = Call::parse(["--here", "--run", "rr_1"]).unwrap();
    assert!(!here.json);
    assert_eq!(here.run.as_deref(), Some("rr_1"));
}

#[test]
fn every_wrong_call_has_exit_code_2_reason_and_usage_and_no_answer() {
    let wrong: &[&[&str]] = &[
        &[],
        &["--json"],
        &["/b", "/c"],
        &["restore", "/b"],
        &["--here", "/b"],
        &["--here", "--check"],
        &["--here", "--replace"],
        &["--here", "--undo", "/u"],
        &["--here", "--here"],
        &["--undo", "/u", "/b"],
        &["--undo", "/u", "--check"],
        &["--undo", "/u", "--replace"],
        &["--undo"],
        &["--undo", "--json"],
        &["--undo", ""],
        &["/b", "--replace", "--check"],
        &["/b", "--replace", "--run", "rr_1"],
        &["/b", "--run"],
        &["/b", "--run", "--json"],
        &["/b", "--run", ""],
        &["/b", "--run", "r1", "--run", "r2"],
        &["/b", "--json", "--json"],
        &["/b", "--check", "--check"],
        &["/b", "--replace", "--replace"],
        &["/b", "--from-backup"],
        &["--bogus", "/b"],
        &["-h"],
    ];
    for args in wrong {
        let err = Call::parse(*args).expect_err(args.join(" ").as_str());
        assert_eq!(err.exit_code(), 2, "{args:?}");
        assert!(!err.reason().is_empty(), "{args:?}");
        assert_eq!(err.usage(), USAGE);
        assert_eq!(err.usage().lines().count(), 1, "usage is one line");

        let mut stderr = Vec::new();
        err.write_report(&mut stderr).unwrap();
        let text = String::from_utf8(stderr).unwrap();
        assert_eq!(text.lines().count(), 2, "{text}");
        assert!(text.starts_with("restore: "));
        assert!(text.ends_with(&format!("{USAGE}\n")));
    }
}

#[test]
fn non_utf8_folder_paths_on_unix_are_kept_as_paths() {
    #[cfg(unix)]
    {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;
        let mut bytes = b"/tmp/backup-".to_vec();
        bytes.push(0xff);
        let folder = OsString::from_vec(bytes);
        let call = Call::parse([OsString::from("--check"), folder.clone()]).unwrap();
        assert_eq!(call.folder(), Some(Path::new(&folder)));
    }
}

#[test]
fn since_goes_only_with_here_and_is_a_plain_number() {
    let parse = |args: &[&str]| Call::parse_with_since(args.iter().copied());
    let (call, since) = parse(&["--here", "--since", "1798624069503", "--json"]).unwrap();
    assert_eq!(
        (call.kind, call.json, since),
        (CallKind::Here, true, Some(1_798_624_069_503))
    );
    let (call, since) = parse(&["--here", "--json"]).unwrap();
    assert_eq!((call.kind, since), (CallKind::Here, None));
    for wrong in [
        &["--here", "--since"][..],
        &["--here", "--since", "-1"],
        &["--here", "--since", "+1"],
        &["--here", "--since", "soon"],
        &["--here", "--since", "99999999999999999999"],
        &["--here", "--since", "1", "--since", "1"],
        &["/f", "--check", "--since", "1"],
        &["/f", "--since", "1"],
        &["--undo", "--since", "1"],
    ] {
        assert!(parse(wrong).is_err(), "{wrong:?}");
    }
    // A module that doesn't list the query goes on refusing it.
    assert!(Call::parse(["--here", "--since", "1"]).is_err());
}

#[test]
fn facts_go_only_with_here_and_are_one_json_object() {
    let parse = |args: &[&str]| Call::parse_with_extras(args.iter().copied());
    let facts = r#"{"v":1,"group":null}"#;
    let (call, extras) = parse(&["--here", "--facts", facts, "--since", "7", "--json"]).unwrap();
    assert_eq!((call.kind, call.json), (CallKind::Here, true));
    assert_eq!(extras.since, Some(7));
    let read = extras.facts.unwrap();
    assert_eq!(read["v"], 1);
    assert!(read["group"].is_null());
    let (_, extras) = parse(&["--here", "--json"]).unwrap();
    assert_eq!((extras.since, extras.facts), (None, None));
    // An object without members is a fact file, too.
    let (_, extras) = parse(&["--here", "--facts", "{}"]).unwrap();
    assert_eq!(extras.facts.unwrap().len(), 0);
    for wrong in [
        &["--here", "--facts"][..],
        &["--here", "--facts", "[]"],
        &["--here", "--facts", "{"],
        &["--here", "--facts", "{}", "--facts", "{}"],
        &["/f", "--check", "--facts", "{}"],
        &["--undo", "/f", "--facts", "{}"],
        &["--undo", "--facts", "{}"],
    ] {
        assert!(parse(wrong).is_err(), "{wrong:?}");
    }
    // Whoever doesn't read the facts must not pass them over in silence.
    assert!(Call::parse_with_since(["--here", "--facts", "{}"]).is_err());
}
