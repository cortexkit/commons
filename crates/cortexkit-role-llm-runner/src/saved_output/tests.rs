use super::*;
use crate::{
    tool_result_limit::{cut_note_saved, ResultCut},
    vectors::saved_output as vectors,
};
use serde_json::Value;

fn load(name: &str) -> Value {
    let (_, text) = vectors::FILES
        .iter()
        .find(|(file, _)| *file == name)
        .unwrap();
    serde_json::from_str(text).unwrap()
}

fn text<'a>(case: &'a Value, member: &str) -> &'a str {
    case[member].as_str().unwrap()
}

#[test]
fn the_samples_have_their_checksums() {
    let sums: Vec<String> = vectors::FILES
        .iter()
        .map(|(name, text)| {
            let digest = crate::content_digest::sha256_hex(text.as_bytes());
            format!("{digest}  {name}")
        })
        .collect();
    let pinned: Vec<&str> = vectors::SHA256SUMS.lines().collect();
    assert_eq!(sums, pinned);
}

#[test]
fn names_match_the_samples() {
    let names = load("names.json");
    let folders = names["session_folders"].as_array().unwrap();
    assert_eq!(folders.len(), 6);
    for case in folders {
        assert_eq!(
            session_folder(text(case, "harness"), text(case, "session")),
            text(case, "folder"),
            "{case}"
        );
    }
    let files = names["file_names"].as_array().unwrap();
    assert_eq!(files.len(), 3);
    for case in files {
        assert_eq!(
            file_name(text(case, "call_key")),
            text(case, "file"),
            "{case}"
        );
    }
}

#[test]
fn notes_match_the_samples() {
    let notes = load("notes.json");
    let notes = notes["notes"].as_array().unwrap();
    assert_eq!(notes.len(), 6);
    for case in notes {
        let count = |member: &str| case[member].as_u64().unwrap();
        let cut = ResultCut::new(
            count("lines_omitted") as usize,
            count("bytes_omitted") as usize,
        );
        let until = UNIX_EPOCH + Duration::from_secs(count("until_unix_s"));
        let long_lines = case["long_lines"].as_bool().unwrap();
        assert_eq!(
            cut_note_saved(&cut, text(case, "path"), until, long_lines),
            text(case, "note")
        );
    }
}

#[test]
fn long_lines_match_the_samples() {
    let samples = load("texts.json");
    let samples = samples["long_lines"].as_array().unwrap();
    assert_eq!(samples.len(), 3);
    for case in samples {
        let count = case["count"].as_u64().unwrap() as usize;
        let sample = text(case, "character").repeat(count) + text(case, "after");
        assert_eq!(
            has_long_line(&sample),
            case["long_lines"].as_bool().unwrap(),
            "{}",
            case["name"]
        );
    }
}

#[test]
fn a_module_id_is_one_plain_folder_name() {
    let data = Path::new("data");
    for good in ["runner-a", "a", "Runner_1.2", &"m".repeat(64)] {
        assert_eq!(
            folder(data, good, "harness-a", "session-1").unwrap(),
            data.join("tool-outputs")
                .join(good)
                .join("e962718be3c94f8e0679f4cfef027e81")
        );
    }
    for bad in [
        "",
        ".",
        "..",
        "a/b",
        "a\\b",
        "a:b",
        "-a",
        "a.",
        "ü",
        "a b",
        &"m".repeat(65),
    ] {
        assert_eq!(folder(data, bad, "harness-a", "session-1"), None, "{bad:?}");
    }
}

#[test]
fn the_longest_path_stays_well_below_260_characters() {
    // The longest name a Windows account can have, in the usual data folder.
    let data = format!("C:\\Users\\{}\\AppData\\Local\\cortexkit", "u".repeat(20));
    let path = folder(Path::new(&data), &"m".repeat(64), "harness", "session")
        .unwrap()
        .join(file_name("call"));
    let length = path.to_str().unwrap().len();
    assert!(length <= 210, "{length}");
}

/// A data folder with one file that a runner saved for `session-1`.
fn data_folder() -> (tempfile::TempDir, PathBuf) {
    let data = tempfile::tempdir().unwrap();
    let session = folder(data.path(), "runner-a", "harness-a", "session-1").unwrap();
    fs::create_dir_all(&session).unwrap();
    let file = session.join(file_name("call-1"));
    fs::write(&file, "text").unwrap();
    (data, file)
}

fn ask(data: &Path, session: &str, path: &Path) -> Opens {
    opens(data, "harness-a", session, path)
}

#[test]
fn only_the_same_harness_and_session_opens_a_file() {
    let (data, file) = data_folder();
    let data = data.path();
    assert_eq!(ask(data, "session-1", &file), Opens::Yes);
    assert_eq!(ask(data, "session-2", &file), Opens::OtherSession);
    assert_eq!(
        opens(data, "harness-b", "session-1", &file),
        Opens::OtherSession
    );
    // Any runner's folder counts, and a file that is gone keeps its answer.
    for module in ["runner-a", "runner-b"] {
        let gone = folder(data, module, "harness-a", "session-1")
            .unwrap()
            .join(file_name("call-2"));
        assert_eq!(ask(data, "session-1", &gone), Opens::Yes);
        assert_eq!(ask(data, "session-2", &gone), Opens::OtherSession);
    }
}

#[test]
fn everything_else_below_the_folder_is_refused() {
    let (data, file) = data_folder();
    let data = data.path();
    let session = file.parent().unwrap();
    for refused in [
        data.join(FOLDER),
        data.join(FOLDER).join("runner-a"),
        session.to_path_buf(),
        session.join("notes.txt"),
        session.join("1-2-3.part"),
        session.join(file.file_name().unwrap().to_str().unwrap().to_uppercase() + "x"),
        session.join("deeper").join(file_name("call-1")),
        file.join(file_name("call-1")),
        data.join(FOLDER).join(file_name("call-1")),
    ] {
        assert_eq!(
            ask(data, "session-1", &refused),
            Opens::OtherSession,
            "{}",
            refused.display()
        );
    }
}

#[test]
fn a_path_elsewhere_is_not_a_saved_output() {
    let (data, _) = data_folder();
    let data = data.path();
    for other in [
        data.join("run").join("file.txt"),
        data.join("tool-outputs-old").join("file.txt"),
        data.join(FOLDER).join("..").join("file.txt"),
        data.to_path_buf(),
    ] {
        assert_eq!(
            ask(data, "session-1", &other),
            Opens::NotSaved,
            "{}",
            other.display()
        );
    }
    // Nothing was ever saved here.
    let empty = tempfile::tempdir().unwrap();
    let path = empty.path().join("file.txt");
    assert_eq!(ask(empty.path(), "session-1", &path), Opens::NotSaved);
}

#[test]
fn dots_in_a_path_lead_to_no_other_session() {
    let (data, file) = data_folder();
    let data = data.path();
    let other = data
        .join(FOLDER)
        .join("runner-a")
        .join(session_folder("harness-a", "session-2"));
    fs::create_dir(&other).unwrap();
    let around = other
        .join("..")
        .join(file.parent().unwrap().file_name().unwrap())
        .join(file.file_name().unwrap());
    assert_eq!(ask(data, "session-1", &around), Opens::Yes);
    assert_eq!(ask(data, "session-2", &around), Opens::OtherSession);
}

#[cfg(unix)]
#[test]
fn links_change_no_answer() {
    use std::os::unix::fs::symlink;

    let (data, file) = data_folder();
    let data = data.path();
    // From outside to a file, and another spelling of the data folder.
    let outside = tempfile::tempdir().unwrap();
    let to_file = outside.path().join("innocent.txt");
    symlink(&file, &to_file).unwrap();
    let to_data = outside.path().join("data");
    symlink(data, &to_data).unwrap();
    let respelled = to_data.join(file.strip_prefix(data).unwrap());
    for path in [&to_file, &respelled] {
        assert_eq!(ask(data, "session-1", path), Opens::Yes);
        assert_eq!(ask(data, "session-2", path), Opens::OtherSession);
        assert_eq!(ask(&to_data, "session-2", path), Opens::OtherSession);
    }
    // From a session's folder to a file outside.
    let secret = outside.path().join("secret");
    fs::write(&secret, "secret").unwrap();
    let out = file.with_file_name(file_name("call-9"));
    symlink(&secret, &out).unwrap();
    assert_eq!(ask(data, "session-1", &out), Opens::OtherSession);
    assert_eq!(ask(data, "session-1", &secret), Opens::NotSaved);
}

#[test]
fn a_file_the_note_cant_name_is_none() {
    assert_eq!(
        SavedOutput::new(PathBuf::from("relative.txt"), UNIX_EPOCH),
        None
    );
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        let path = PathBuf::from(OsString::from_vec(b"/data/\xff.txt".to_vec()));
        assert_eq!(SavedOutput::new(path, UNIX_EPOCH), None);
        let saved = SavedOutput::new(PathBuf::from("/data/a.txt"), UNIX_EPOCH).unwrap();
        assert_eq!(saved.until, UNIX_EPOCH + Duration::from_secs(604_800));
    }
}
