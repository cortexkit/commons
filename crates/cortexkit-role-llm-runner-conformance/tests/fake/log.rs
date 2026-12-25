//! The fake's record file.
//!
//! The file holds every session's records, one JSON object a line, and most
//! readers want one session's. They find those by each line's `session` and
//! `kind` and decode no other line. A record of a media body is megabytes
//! long, so it lies in a file of its own and its line names that file: a
//! reader then loads it only for the session it belongs to.
use super::*;
use std::borrow::Cow;

/// Records longer than this lie in a file of their own.
const LONG: usize = 64 * 1024;

/// How the line of such a record starts. Its file's name follows, then the
/// record's `kind` and `session`. A record itself starts with another member.
const LONG_LINE: &str = "{\"long\":\"";

/// Append `record` to the log at `path`, and with `sync` wait until it is on
/// disk.
pub fn append(path: &Path, record: &Value, sync: bool) {
    static LONG_FILES: AtomicUsize = AtomicUsize::new(0);
    let mut line = large::encoded(record);
    if line.len() > LONG {
        let name = format!("long-{}.json", LONG_FILES.fetch_add(1, Ordering::SeqCst));
        let mut file = std::fs::File::create(path.with_file_name(&name)).expect("fake log opens");
        file.write_all(line.as_bytes()).expect("fake log writes");
        if sync {
            file.sync_all().expect("fake log syncs");
        }
        let (kind, session) = (&record["kind"], &record["session"]);
        line = format!("{LONG_LINE}{name}\",\"kind\":{kind},\"session\":{session}}}");
    }
    line.push('\n');
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .expect("fake log opens");
    file.write_all(line.as_bytes()).expect("fake log writes");
    if sync {
        file.sync_all().expect("fake log syncs");
    }
}

/// The file of a long record, if `line` names one.
fn long_file(path: &Path, line: &str) -> Option<PathBuf> {
    let (name, _) = line.strip_prefix(LONG_LINE)?.split_once('"')?;
    Some(path.with_file_name(name))
}

/// The record a `line` of the log at `path` stands for.
pub fn record_of<'a>(path: &Path, line: &'a str) -> Cow<'a, str> {
    match long_file(path, line) {
        Some(file) => std::fs::read_to_string(file)
            .expect("a long record's file")
            .into(),
        None => line.into(),
    }
}

/// Every record at `path`, one a line. Empty when there is no log yet.
pub fn all_records(path: &Path) -> std::io::Result<String> {
    let mut all = String::new();
    match std::fs::read_to_string(path) {
        Ok(text) => {
            for line in text.lines() {
                all.push_str(&record_of(path, line));
                all.push('\n');
            }
            Ok(all)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(all),
        Err(error) => Err(error),
    }
}

/// Remove the records `gone` names from disk.
pub fn remove(path: &Path, gone: impl Fn(&Header) -> bool) {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let mut kept = String::with_capacity(text.len());
    for line in text.lines() {
        if !gone(&header(line)) {
            kept.push_str(line);
            kept.push('\n');
        } else if let Some(file) = long_file(path, line) {
            std::fs::remove_file(file).expect("a long record's file");
        }
    }
    std::fs::write(path, kept).unwrap();
}

/// Which session a record line belongs to, and its kind, read from the line
/// itself. Empty when the record has no such text member.
#[derive(Debug, PartialEq, Eq)]
pub struct Header {
    pub session: String,
    pub kind: String,
}

/// The top-level `session` and `kind` of one record. Splitting at quotes
/// steps over long strings at the speed of a byte search, and nothing after
/// the second of the two is looked at.
pub fn header(line: &str) -> Header {
    let mut found = Header {
        session: String::new(),
        kind: String::new(),
    };
    let mut depth = 0i32;
    // The text between the last two quotes outside a string: a string right
    // after `:` is the value of the string before it.
    let mut between = "";
    let mut last_string = "";
    let mut start = 0;
    let mut string_start = None;
    for (at, _) in line.match_indices('"') {
        let Some(open) = string_start else {
            between = &line[start..at];
            for byte in between.bytes() {
                depth += match byte {
                    b'{' | b'[' => 1,
                    b'}' | b']' => -1,
                    _ => 0,
                };
            }
            string_start = Some(at + 1);
            continue;
        };
        let text = &line[open..at];
        let backslashes = text.bytes().rev().take_while(|b| *b == b'\\').count();
        if backslashes % 2 == 1 {
            continue;
        }
        if depth == 1 && between.trim() == ":" {
            let value = match last_string {
                "session" => Some(&mut found.session),
                "kind" => Some(&mut found.kind),
                _ => None,
            };
            if let Some(value) = value {
                *value = serde_json::from_str(&line[open - 1..=at]).unwrap();
                if !found.session.is_empty() && !found.kind.is_empty() {
                    return found;
                }
            }
        }
        last_string = text;
        string_start = None;
        start = at + 1;
    }
    found
}

/// The records `session` has at `path`, unparsed.
pub fn records_of(path: &Path, session: &str) -> Vec<(Header, String)> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .map(|line| (header(line), line))
        .filter(|(header, _)| header.session == session)
        .map(|(header, line)| (header, record_of(path, line).into_owned()))
        .collect()
}

#[test]
fn a_long_record_is_read_and_removed_like_any_other() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("records.jsonl");
    let files = || root.path().read_dir().unwrap().count();
    assert_eq!(all_records(&path).unwrap(), "");
    let long = "\"x".repeat(LONG);
    let records = [
        json!({"at": 1, "kind": "send", "session": "a", "text": long}),
        json!({"at": 2, "kind": "send", "session": "b"}),
        json!({"at": 3, "kind": "result", "session": "b", "text": long}),
    ];
    for record in &records {
        append(&path, record, false);
    }
    assert_eq!(files(), 3);
    let text = |records: &[Value]| {
        let lines: Vec<_> = records.iter().map(|record| format!("{record}\n")).collect();
        lines.concat()
    };
    assert_eq!(all_records(&path).unwrap(), text(&records));
    let of_b: Vec<_> = records_of(&path, "b").into_iter().map(|(_, r)| r).collect();
    assert_eq!(of_b, [records[1].to_string(), records[2].to_string()]);
    remove(&path, |header| {
        header.session == "b" && header.kind == "result"
    });
    assert_eq!(files(), 2);
    assert_eq!(all_records(&path).unwrap(), text(&records[..2]));
}

#[test]
fn a_header_is_the_records_own_session_and_kind() {
    let long = "x\\\"".repeat(9_000);
    for record in [
        json!({"kind": "send", "session": "s-1", "text": long}),
        json!({"at": 1, "body": {"kind": "inner", "session": "other"}, "kind": "step",
               "list": ["session", "wrong", {"session": "wrong"}], "session": "a \"quoted\" \\ name §"}),
        json!({"a": "session", "b": "kind", "kind": "result", "z": {"session": "wrong"}}),
        json!({"kind": null, "session": 3}),
        json!({"kind": "session", "session": "kind", "text": "}{][\":\""}),
        json!({}),
    ] {
        let text = |key: &str| record[key].as_str().unwrap_or_default().to_owned();
        assert_eq!(
            header(&record.to_string()),
            Header {
                session: text("session"),
                kind: text("kind")
            },
            "{record}"
        );
    }
}
