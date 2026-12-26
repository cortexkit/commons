use super::*;
use cortexkit_role_tool_provider::result::{RefusedBy, RefusedReply};
use serde_json::{json, Value};
use std::{
    path::{Path, PathBuf},
    time::{Duration, UNIX_EPOCH},
};

/// 1.5 MB in lines of 100 bytes.
const LINES: usize = 15_000;

fn line(index: usize) -> String {
    format!("{index:099}\n")
}

fn big() -> String {
    (0..LINES).map(line).collect()
}

fn reply(texts: &[&str]) -> ToolResult {
    ToolResult::new(texts.iter().copied().map(ContentPart::text).collect())
}

fn texts(result: &ToolResult) -> Vec<&str> {
    result
        .content
        .iter()
        .filter_map(|part| match part {
            ContentPart::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

fn image() -> ImageContent {
    ImageContent::new("image/png", "AA==", 1, 1)
        .with_alt("a picture of key-123")
        .with_id("picture-1")
}

fn unknown(text: &str) -> ContentPart {
    ContentPart::Unknown(json!({"type": "note", "body": text}))
}

fn json_bytes(blocks: &[String]) -> usize {
    serde_json::to_vec(blocks).unwrap().len()
}

#[test]
fn without_hooks_every_finish_is_the_plain_cut() {
    let crlf = "ab\r\n".repeat(2_001);
    let long = "x".repeat(51_201);
    let error_lines = "e\u{1F600}\n".repeat(4_000);
    let mut mixed = reply(&["first", &long, "last"]);
    mixed.content.insert(1, ContentPart::image(image()));
    mixed.content.push(unknown("data"));
    let data = json!({"key": "value"}).as_object().unwrap().clone();
    let samples = [
        reply(&["short"]),
        reply(&[""]),
        reply(&["", &long]),
        reply(&[&crlf]),
        reply(&[&long]).with_structured_content(data),
        reply(&[&error_lines, "tail"]).with_error("scripted"),
        mixed,
    ];
    let host = &CLAUDE_CODE_TEXT_ERROR_LIMIT;
    let success = HostErrorLimit::new(HostUnit::Utf8Bytes, 10_240, "\n");
    for sample in samples {
        let mut expected = sample.clone();
        let cut = cut(&mut expected);
        let finished = HookedResult::new(sample.clone()).finish();
        assert_eq!((finished.result, finished.cut), (expected, cut));
        assert!(!finished.replaced && finished.fits_host);

        let mut expected = sample.clone();
        let cut = cut_for_host_limits(&mut expected, Some(host), Some(&success));
        let finished = HookedResult::new(sample).finish_for_host(Some(host), Some(&success));
        assert_eq!((finished.result, finished.cut), (expected, cut));
        assert!(finished.fits_host);
    }
    let render = |message: &str| json!({"message": message}).to_string();
    for message in ["short", "", &crlf, &long, &error_lines] {
        let mut expected = message.to_owned();
        let cut = cut_refusal(&mut expected);
        let finished = HookedResult::refusal(message).finish();
        assert_eq!((finished.cut, finished.into_message()), (cut, expected));

        let mut expected = message.to_owned();
        let cut = cut_refusal_for_host(&mut expected, host);
        let finished = HookedResult::refusal(message).finish_for_host(Some(host), None);
        assert_eq!((finished.cut, finished.into_message()), (cut, expected));

        let mut expected = message.to_owned();
        let cut = cut_refusal_for_host_rendered(&mut expected, host, render);
        let finished = HookedResult::refusal(message).finish_refusal_rendered(host, render);
        assert_eq!((finished.cut, finished.into_message()), (cut, expected));
    }
}

#[test]
fn blocks_are_measured_as_compact_json() {
    let every_ascii: String = (0u8..=0x7f).map(char::from).collect();
    for blocks in [
        vec![],
        vec![String::new()],
        vec![every_ascii, "\u{80}é€\u{2028}\u{1F600}".to_owned()],
        vec!["a\r\n".to_owned(), "\"\\\u{0}".to_owned(), "z".to_owned()],
    ] {
        assert_eq!(
            hook_blocks_bytes(&blocks),
            json_bytes(&blocks),
            "{blocks:?}"
        );
    }
}

#[test]
fn the_hook_bound_is_inclusive_and_keeps_whole_lines() {
    let exact = "x".repeat(HOOK_BLOCKS_MAX_BYTES - 4);
    let mut fits = reply(&[&exact]);
    assert_eq!(cut_for_hook(&mut fits), None);
    assert_eq!(fits, reply(&[&exact]));
    let mut over = reply(&[&format!("{exact}y")]);
    assert_eq!(cut_for_hook(&mut over), Some(ResultCut::new(0, 1)));
    assert_eq!(over, reply(&[&exact]));

    // More lines than the model's limit allows stay, and escapes count.
    let text = "\"q\"\t\r\n".repeat(200_000);
    let mut lines = reply(&["head", &text, "tail"]);
    let cut = cut_for_hook(&mut lines).unwrap();
    let kept = texts(&lines);
    assert_eq!((kept.len(), kept[0]), (2, "head"));
    assert!(kept[1].ends_with('\n') && text.starts_with(kept[1]));
    let blocks: Vec<String> = kept.iter().map(|text| (*text).to_owned()).collect();
    let length = json_bytes(&blocks);
    assert!(length <= HOOK_BLOCKS_MAX_BYTES && length + 11 > HOOK_BLOCKS_MAX_BYTES);
    assert_eq!(cut.bytes_omitted, text.len() - kept[1].len() + "tail".len());
    assert_eq!(
        cut.lines_omitted,
        200_000 - kept[1].matches('\n').count() + 1
    );
    assert_eq!(lines.content.len(), 2, "no note");
}

#[test]
fn a_bounded_result_counts_against_the_tools_whole_text() {
    let big = big();
    let mut hooked = HookedResult::new(reply(&[&big]));
    let sent = hooked.blocks_for_hook().unwrap();
    assert!(json_bytes(&sent.blocks) <= HOOK_BLOCKS_MAX_BYTES);
    let missing = sent.cut.unwrap();
    assert_eq!(missing.bytes_omitted, big.len() - sent.blocks[0].len());
    // Asking again, for a second hook, leaves nothing more out.
    assert_eq!(hooked.blocks_for_hook().unwrap(), sent);

    let finished = hooked.finish();
    let mut plain = reply(&[&big]);
    let cut = cut(&mut plain);
    assert_eq!((finished.result, finished.cut), (plain, cut));
}

#[test]
fn the_bound_holds_for_every_hook_of_a_chain() {
    let big = big();
    let mut hooked = HookedResult::new(reply(&[&big]));
    let first = hooked.blocks_for_hook().unwrap();
    let added = "\"added\"\n".repeat(20_000);
    hooked.append(0, &added).unwrap();
    let second = hooked.blocks_for_hook().unwrap();
    assert!(json_bytes(&second.blocks) <= HOOK_BLOCKS_MAX_BYTES);
    assert!(second.blocks[0].ends_with(&added), "added text stays whole");
    let own = second.blocks[0].len() - added.len();
    assert!(own < first.blocks[0].len());
    assert_eq!(second.cut.unwrap().bytes_omitted, big.len() - own);

    let finished = hooked.finish();
    assert_eq!(
        finished.cut,
        Some(ResultCut::new(LINES - 512, big.len() - 51_200))
    );
    let text = texts(&finished.result).concat();
    assert_eq!(
        text,
        format!(
            "{}{added}{}",
            &big[..51_200],
            cut_note(&finished.cut.unwrap())
        )
    );
}

#[test]
fn a_hook_is_unavailable_when_added_text_alone_is_over_the_bound() {
    let mut hooked = HookedResult::new(reply(&["one", "two"]));
    hooked
        .append(1, &"\n".repeat(HOOK_BLOCKS_MAX_BYTES / 2))
        .unwrap();
    let mut before = hooked.clone();
    assert_eq!(
        hooked.blocks_for_hook(),
        Err(AddedTextTooLong {
            bytes: HOOK_BLOCKS_MAX_BYTES + 4
        })
    );
    // Only the mark that a hook wasn't asked is new.
    before.hook_skipped = true;
    assert_eq!(hooked, before);
    // With room for the added text alone, only that is left of the blocks.
    let mut hooked = HookedResult::new(reply(&["one", "two"]));
    hooked
        .append(1, &"x".repeat(HOOK_BLOCKS_MAX_BYTES - 4))
        .unwrap();
    let sent = hooked.blocks_for_hook().unwrap();
    assert_eq!(sent.blocks, ["x".repeat(HOOK_BLOCKS_MAX_BYTES - 4)]);
    assert_eq!(sent.cut, Some(ResultCut::new(2, 6)));
}

#[test]
fn added_text_is_never_cut_and_never_counts() {
    let long = "0123456789\n".repeat(5_000);
    let mut plain = reply(&[&long, "second", "third"]);
    let expected = cut(&mut plain).unwrap();
    let mut hooked = HookedResult::new(reply(&[&long, "second", "third"]));
    hooked.prepend(0, "inner ").unwrap();
    hooked.prepend(0, "outer ").unwrap();
    hooked.append(0, &"tag ".repeat(20_000)).unwrap();
    hooked.append(2, "[reviewed]").unwrap();
    hooked.append(2, "").unwrap();
    let finished = hooked.finish();
    assert_eq!(finished.cut, Some(expected));
    assert_eq!(
        texts(&finished.result),
        [
            format!("outer inner {}{}", texts(&plain)[0], "tag ".repeat(20_000)).as_str(),
            "[reviewed]",
            &format!("\n{}", cut_note(&expected)),
        ],
        "a dropped block stays as its added text, and the note starts its own line"
    );
}

#[test]
fn replaced_text_is_the_blocks_own() {
    // Shorter than the limits: no note and no counts.
    let long = "x".repeat(60_000);
    let mut hooked = HookedResult::new(reply(&[&long]));
    hooked.replace(0, "short").unwrap();
    let finished = hooked.finish();
    assert_eq!((finished.result, finished.cut), (reply(&["short"]), None));
    assert!(finished.replaced);

    // Longer: it's cut, with what an earlier hook had added.
    let mut hooked = HookedResult::new(reply(&["short"]));
    hooked.append(0, "tail").unwrap();
    hooked.replace(0, format!("{long}tail")).unwrap();
    let finished = hooked.finish();
    assert_eq!(finished.cut, Some(ResultCut::new(0, 8_804)));
    assert!(!texts(&finished.result)[0].contains("tail"));
}

#[test]
fn a_replace_that_returns_the_same_text_changes_nothing() {
    let data = json!({"key": "value"}).as_object().unwrap().clone();
    let mut hooked = HookedResult::new(reply(&["text"]).with_structured_content(data));
    hooked.append(0, " tag").unwrap();
    hooked.replace(0, "text tag").unwrap();
    assert!(!hooked.replaced());
    assert!(hooked.finish().result.structured_content.is_some());
}

fn data(value: Value) -> Map<String, Value> {
    value.as_object().unwrap().clone()
}

#[test]
fn a_hook_that_reads_the_data_gets_it_and_its_change_is_stored() {
    let tools = data(json!({"token": "key", "found": 1}));
    let hidden = data(json!({"token": "[hidden]", "found": 1}));
    let mut hooked = HookedResult::new(reply(&["key"]).with_structured_content(tools.clone()));
    let sent = hooked.request_with_data().unwrap();
    assert_eq!(
        (sent.structured, sent.structured_omitted),
        (Some(tools), false)
    );
    hooked.replace(0, "[hidden]").unwrap();
    hooked.replace_structured(Some(hidden.clone())).unwrap();
    // The next one gets what the first left.
    let sent = hooked.request_with_data().unwrap();
    assert_eq!(sent.structured, Some(hidden.clone()));
    let finished = hooked.clone().finish();
    assert_eq!(finished.result.structured_content, Some(hidden));
    assert!(finished.replaced && finished.data_changed && finished.data_checked);

    hooked.replace_structured(None).unwrap();
    assert_eq!(hooked.finish().result.structured_content, None);
}

#[test]
fn a_hook_that_doesnt_read_the_data_gets_none_and_its_replace_removes_it() {
    let tools = data(json!({"token": "key"}));
    let own = reply(&["key"]).with_structured_content(tools.clone());
    let mut hooked = HookedResult::new(own.clone());
    let sent = hooked.blocks_for_hook().unwrap();
    assert_eq!((sent.structured, sent.structured_omitted), (None, false));
    assert_eq!(hooked.replace_structured(None), Err(NoStructuredData));
    let finished = hooked.clone().finish();
    assert_eq!(finished.result.structured_content, Some(tools.clone()));
    assert!(!finished.data_changed && !finished.data_checked);

    hooked.replace(0, "[hidden]").unwrap();
    // It is gone at once: a later hook can't bring it back.
    let sent = hooked.request_with_data().unwrap();
    assert_eq!((sent.structured, sent.structured_omitted), (None, false));
    assert_eq!(
        hooked.replace_structured(Some(tools)),
        Err(NoStructuredData)
    );
    let finished = hooked.finish();
    assert_eq!(finished.result.structured_content, None);
    assert!(finished.data_changed);
}

#[test]
fn a_replace_by_a_hook_that_saw_the_data_keeps_it_and_nothing_else() {
    let tools = data(json!({"found": 1}));
    let mut result = reply(&["key"]).with_structured_content(tools.clone());
    let mut image = image();
    image.alt = Some("key".into());
    result.content.push(ContentPart::image(image));
    let mut hooked = HookedResult::new(result);
    hooked.request_with_data().unwrap();
    hooked.replace(0, "[hidden]").unwrap();
    hooked.hook_unavailable();
    let finished = hooked.finish();
    assert_eq!(finished.result.structured_content, Some(tools));
    assert!(!finished.data_changed && !finished.data_checked);
    let ContentPart::Image(kept) = &finished.result.content[1] else {
        panic!("the image stays");
    };
    assert_eq!(kept.alt, None);
}

#[test]
fn data_that_doesnt_fit_beside_the_text_is_left_out_whole_and_for_good() {
    let text = "x".repeat(600_000);
    // `["x…"]` and `{"d":"y…"}` around their letters.
    let room = HOOK_BLOCKS_MAX_BYTES - (text.len() + 4) - 8;
    for (letters, fits) in [(room, true), (room + 1, false)] {
        let tools = data(json!({"d": "y".repeat(letters)}));
        let mut hooked = HookedResult::new(reply(&[&text]).with_structured_content(tools));
        let sent = hooked.request_with_data().unwrap();
        assert_eq!(sent.blocks[0].len(), text.len(), "the text comes first");
        assert_eq!(
            (sent.structured.is_some(), sent.structured_omitted),
            (fits, !fits)
        );
        assert_eq!(hooked.data_given(), fits);
        let finished = hooked.finish();
        assert_eq!(finished.result.structured_content.is_some(), fits);
        assert_eq!(finished.data_changed, !fits);
    }
}

#[test]
fn an_unknown_block_changes_nothing() {
    let mut hooked = HookedResult::new(ToolResult::new(vec![
        ContentPart::image(image()),
        ContentPart::text("only"),
    ]));
    assert_eq!(hooked.block_count(), 1);
    let before = hooked.clone();
    assert_eq!(hooked.prepend(1, "x"), Err(NoSuchBlock));
    assert_eq!(hooked.append(1, "x"), Err(NoSuchBlock));
    assert_eq!(hooked.replace(1, "x"), Err(NoSuchBlock));
    assert_eq!(hooked, before);
}

#[test]
fn debug_output_names_no_text() {
    let mut hooked = HookedResult::new(reply(&["secret-own"]));
    hooked.append(0, "secret-added").unwrap();
    assert!(!format!("{hooked:?}").contains("secret"));
}

#[test]
fn added_text_counts_toward_a_hosts_limit() {
    let host = &CLAUDE_CODE_TEXT_ERROR_LIMIT;
    let long = "0123456789\n".repeat(2_000);
    let added = "\u{1F600}".repeat(1_000);
    let mut hooked = HookedResult::new(reply(&[&long, "end"]).with_error("scripted"));
    hooked.append(0, &added).unwrap();
    hooked.append(1, "kept").unwrap();
    let finished = hooked.finish_for_host(Some(host), None);
    let stored = texts(&finished.result);
    let received = stored.join("\n");
    assert!(finished.fits_host);
    let length = host.unit.measure(&received);
    assert!(length <= host.max && length + 11 > host.max, "{length}");
    assert!(stored[0].ends_with(&added));
    assert_eq!(stored[1], "kept");
    let own = stored[0].len() - added.len();
    let cut = finished.cut.unwrap();
    assert_eq!(cut.bytes_omitted, long.len() + 3 - own);
    assert_eq!(cut.lines_omitted, 2_001 - own / 11);
}

#[test]
fn added_text_over_a_hosts_limit_stays_whole_and_is_reported() {
    let host = &CLAUDE_CODE_TEXT_ERROR_LIMIT;
    let added = "a".repeat(12_000);
    let note = format!("\n{}", cut_note(&ResultCut::new(1, 4)));
    let mut hooked = HookedResult::new(reply(&["text"]).with_error("scripted"));
    hooked.append(0, &added).unwrap();
    let finished = hooked.finish_for_host(Some(host), None);
    assert!(!finished.fits_host);
    assert_eq!(texts(&finished.result), [added.as_str(), &note]);

    let render = |message: &str| json!({"message": message}).to_string();
    for rendered in [false, true] {
        let mut hooked = HookedResult::refusal("text");
        hooked.append(0, &added).unwrap();
        let finished = if rendered {
            hooked.finish_refusal_rendered(host, render)
        } else {
            hooked.finish_for_host(Some(host), None)
        };
        assert!(!finished.fits_host);
        assert_eq!(finished.into_message(), format!("{added}{note}"));
    }
}

#[test]
fn a_refusal_keeps_added_text_and_ends_with_the_note() {
    let host = &CLAUDE_CODE_TEXT_ERROR_LIMIT;
    let render = |message: &str| json!({"message": message}).to_string();
    let long = "a \"quoted\" line\n".repeat(1_000);
    let mut hooked = HookedResult::refusal(long.as_str());
    hooked.prepend(0, "before\n").unwrap();
    hooked.append(0, "after").unwrap();
    let finished = hooked.clone().finish_refusal_rendered(host, render);
    let cut = finished.cut.unwrap();
    assert!(finished.fits_host);
    let own = long.len() - cut.bytes_omitted;
    assert_eq!(cut.lines_omitted, 1_000 - own / 16);
    let message = finished.into_message();
    assert_eq!(
        message,
        format!("before\n{}after\n{}", &long[..own], cut_note(&cut))
    );
    let length = host.unit.measure(&render(&message));
    assert!(length <= host.max && length + 20 > host.max, "{length}");

    // Within every limit: no note.
    let mut short = HookedResult::refusal("denied");
    short.append(0, " (see policy)").unwrap();
    let finished = short.finish_refusal_rendered(host, render);
    assert_eq!((finished.cut, finished.fits_host), (None, true));
    assert_eq!(finished.into_message(), "denied (see policy)");
}

/// The members of a struct whose [`Debug`] is derived, `None` ones included.
fn members(value: &impl std::fmt::Debug) -> Vec<String> {
    format!("{value:#?}")
        .lines()
        .filter_map(|line| line.strip_prefix("    "))
        .filter(|line| !line.starts_with([' ', '}', ']', ')']))
        .map(|line| line.split(':').next().unwrap().to_owned())
        .collect()
}

/// Every member of a result is either kept or left out after a `replace`.
/// When this fails because a type gained a member: decide whether text that a
/// hook removed can stand in it. If it can, or if you can't tell, name it
/// under "left out" here and in [`without_second_version`]'s documentation,
/// which already drops it. If it can't, copy it there and name it under
/// "kept". CONTRACT §11.3.1, "A replaced result has no second version", lists
/// them, too.
#[test]
fn every_member_of_a_result_is_kept_or_left_out_on_purpose() {
    let data = json!({"key": "key-123"}).as_object().unwrap().clone();
    let mut held = HeldReply::new("running").with_detail(data.clone());
    held.yielded = Some(true);
    let mut full = ToolResult::new(vec![
        ContentPart::text("the hook saw this"),
        ContentPart::image(image()),
        unknown("key-123"),
    ])
    .with_structured_content(data)
    .with_error("scripted");
    full.held = Some(held.clone());
    full.refused = Some(RefusedReply::new(RefusedBy::Policy));

    let kept = without_second_version(full.clone(), true);
    let mut expected = ToolResult::new(vec![
        ContentPart::text("the hook saw this"),
        ContentPart::image(ImageContent::new("image/png", "AA==", 1, 1).with_id("picture-1")),
    ])
    .with_error("scripted");
    expected.held = Some(HeldReply::new("running").with_yielded());
    expected.refused = Some(RefusedReply::new(RefusedBy::Policy));
    assert_eq!(kept, expected);
    assert!(!serde_json::to_string(&kept).unwrap().contains("key-123"));
    assert_eq!(without_second_version(full.clone(), false), full);

    for (found, kept, left_out) in [
        (
            members(&full),
            &["content", "is_error", "error_code", "held", "refused"][..],
            &["structured_content"][..],
        ),
        (members(&held), &["reason", "yielded"], &["detail"]),
        (
            members(&image()),
            &["mime_type", "data", "width", "height", "id"],
            &["alt"],
        ),
    ] {
        let mut found = found;
        found.sort_unstable();
        let mut decided = [kept, left_out].concat();
        decided.sort_unstable();
        assert_eq!(found, decided, "a member nobody has decided about");
    }
}

#[test]
fn a_replace_drops_the_second_version_before_the_cut() {
    let long = "x".repeat(51_000);
    let data = json!({"key": "key-123"}).as_object().unwrap().clone();
    let mut hooked = HookedResult::new(
        ToolResult::new(vec![
            unknown(&"key-123".repeat(100)),
            ContentPart::image(image()),
            ContentPart::text("key-123"),
            ContentPart::text(long.as_str()),
        ])
        .with_structured_content(data),
    );
    hooked.replace(0, "[hidden]").unwrap();
    hooked.append(1, "!").unwrap();
    let finished = hooked.finish();
    assert_eq!(finished.cut, None, "what was dropped takes no room");
    assert_eq!(texts(&finished.result), ["[hidden]", &format!("{long}!")]);
    assert!(!serde_json::to_string(&finished.result)
        .unwrap()
        .contains("key-123"));
}

/// Stands for a runner's writer: one file in a folder of its own.
struct Files {
    folder: tempfile::TempDir,
}

impl Files {
    fn new() -> Self {
        Self {
            folder: tempfile::tempdir().unwrap(),
        }
    }

    fn path(&self) -> PathBuf {
        self.folder.path().join("whole.txt")
    }

    fn save(&self, text: &str) -> Option<SavedOutput> {
        std::fs::write(self.path(), text).unwrap();
        SavedOutput::new(self.path(), UNIX_EPOCH + Duration::from_secs(86_400))
    }

    fn whole(&self) -> String {
        std::fs::read_to_string(self.path()).unwrap()
    }

    fn note(&self, cut: &ResultCut, long_lines: bool) -> String {
        let until = UNIX_EPOCH + Duration::from_secs(8 * 86_400);
        cut_note_saved(cut, self.path().to_str().unwrap(), until, long_lines)
    }
}

fn never(_: &str) -> Option<SavedOutput> {
    panic!("nothing may be saved")
}

#[test]
fn the_files_text_matches_the_samples() {
    let (_, samples) = crate::vectors::saved_output::FILES
        .iter()
        .find(|(name, _)| *name == "texts.json")
        .unwrap();
    let samples: Value = serde_json::from_str(samples).unwrap();
    let samples = samples["texts"].as_array().unwrap();
    assert_eq!(samples.len(), 4);
    for case in samples {
        let parts: Vec<&str> = case["parts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|part| part.as_str().unwrap())
            .collect();
        assert_eq!(whole_text(&reply(&parts).content, &[]), case["text"]);
    }
}

#[test]
fn a_cut_result_is_saved_whole_with_what_hooks_left_and_added() {
    let files = Files::new();
    let long = "0123456789\n".repeat(5_000);
    let mut sample = reply(&["the key is key-123", &long, "end"]);
    sample.content.insert(1, ContentPart::image(image()));
    sample.content.push(unknown("data"));
    let mut hooked = HookedResult::new(sample);
    hooked.replace(0, "the key is [hidden]").unwrap();
    hooked.append(2, " [reviewed]").unwrap();
    let plain = hooked.clone().finish();
    let finished = hooked.finish_saving(|text| files.save(text));

    assert_eq!(
        files.whole(),
        format!("the key is [hidden]\n{long}end [reviewed]")
    );
    let saved = finished.saved.unwrap();
    assert_eq!(Path::new(&saved.path), files.path());
    let cut = finished.cut.unwrap();
    assert_eq!(finished.cut, plain.cut, "under the shared limits");
    let mut expected = plain.result;
    *expected.content.last_mut().unwrap() =
        ContentPart::text(format!("\n{}", files.note(&cut, false)));
    assert_eq!(finished.result, expected, "only the note differs");
}

#[test]
fn nothing_is_saved_when_no_text_is_missing() {
    let finished = HookedResult::new(reply(&["short"])).finish_saving(never);
    assert_eq!((finished.cut, finished.saved), (None, None));

    // The cut drops a part that isn't text, which a file wouldn't hold.
    let mut sample = reply(&["short"]);
    sample.content.push(unknown(&"x".repeat(60_000)));
    let finished = HookedResult::new(sample.clone()).finish_saving(never);
    assert_eq!(finished, HookedResult::new(sample).finish());
    assert!(finished.cut.is_some());

    let host = &CLAUDE_CODE_TEXT_ERROR_LIMIT;
    let render = |message: &str| json!({"message": message}).to_string();
    let finished =
        HookedResult::refusal("denied").finish_refusal_rendered_saving(host, render, never);
    assert_eq!(finished.into_message(), "denied");
}

#[test]
fn nothing_is_saved_when_a_hook_didnt_see_all_of_it() {
    // The hook bound cut the text.
    let big = big();
    let mut hooked = HookedResult::new(reply(&[&big]));
    assert!(hooked.blocks_for_hook().unwrap().cut.is_some());
    assert_eq!(hooked.clone().finish_saving(never), hooked.finish());

    // The text an earlier hook added left the next one no room.
    let long = "x".repeat(60_000);
    let mut hooked = HookedResult::new(reply(&[&long]));
    hooked.blocks_for_hook().unwrap();
    hooked
        .append(0, &"\n".repeat(HOOK_BLOCKS_MAX_BYTES / 2))
        .unwrap();
    hooked.blocks_for_hook().unwrap_err();
    assert_eq!(hooked.clone().finish_saving(never), hooked.finish());

    let host = &CLAUDE_CODE_TEXT_ERROR_LIMIT;
    let render = |message: &str| json!({"message": message}).to_string();
    let mut hooked = HookedResult::refusal(big);
    hooked.blocks_for_hook().unwrap();
    assert_eq!(
        hooked
            .clone()
            .finish_refusal_rendered_saving(host, render, never),
        hooked.finish_refusal_rendered(host, render)
    );
}

#[test]
fn a_failed_save_gives_the_result_without_a_file() {
    let host = &CLAUDE_CODE_TEXT_ERROR_LIMIT;
    let render = |message: &str| json!({"message": message}).to_string();
    let long = "e\u{1F600}\n".repeat(20_000);
    let hooked = HookedResult::new(reply(&[&long, "tail"]).with_error("scripted"));
    assert_eq!(
        hooked.clone().finish_saving(|_| None),
        hooked.clone().finish()
    );
    assert_eq!(
        hooked
            .clone()
            .finish_for_host_saving(Some(host), None, |_| None),
        hooked.finish_for_host(Some(host), None)
    );
    let refusal = HookedResult::refusal(long);
    assert_eq!(
        refusal
            .clone()
            .finish_refusal_rendered_saving(host, render, |_| None),
        refusal.finish_refusal_rendered(host, render)
    );
}

#[test]
fn the_longer_note_counts_toward_a_hosts_limit() {
    let host = &CLAUDE_CODE_TEXT_ERROR_LIMIT;
    let render = |message: &str| json!({"message": message}).to_string();
    // One long line, so the cut keeps as many characters as fit.
    let long = "e".repeat(20_000);

    let files = Files::new();
    let finished = HookedResult::new(reply(&[&long, "tail"]).with_error("scripted"))
        .finish_for_host_saving(Some(host), None, |text| files.save(text));
    let cut = finished.cut.unwrap();
    assert!(finished.fits_host && finished.saved.is_some());
    let received = texts(&finished.result).join("\n");
    assert_eq!(received.len(), host.max, "no room is wasted");
    assert!(received.ends_with(&format!("e\n\n{}", files.note(&cut, true))));
    assert_eq!(files.whole(), format!("{long}\ntail"));

    for rendered in [false, true] {
        let files = Files::new();
        let mut hooked = HookedResult::refusal(long.as_str());
        hooked.append(0, " (added)").unwrap();
        let save = |text: &str| files.save(text);
        let finished = if rendered {
            hooked.finish_refusal_rendered_saving(host, render, save)
        } else {
            hooked.finish_for_host_saving(Some(host), None, save)
        };
        let cut = finished.cut.unwrap();
        assert!(finished.fits_host && finished.saved.is_some());
        let message = finished.into_message();
        assert!(message.ends_with(&format!(" (added)\n{}", files.note(&cut, true))));
        let received = if rendered { render(&message) } else { message };
        assert_eq!(received.len(), host.max, "no room is wasted");
        assert_eq!(files.whole(), format!("{long} (added)"));
    }
}

#[test]
fn a_note_that_doesnt_fit_the_host_leaves_no_file() {
    let render = |message: &str| json!({"message": message}).to_string();
    let long = "e".repeat(20_000);
    // Room for the short note and little more.
    let tight = &HostErrorLimit::new(HostUnit::Utf8Bytes, 120, "\n");
    let files = Files::new();
    let save = |text: &str| files.save(text);

    let reply = HookedResult::new(reply(&[&long]).with_error("scripted"));
    let refusal = HookedResult::refusal(long.as_str());
    for (saving, plain) in [
        (
            reply
                .clone()
                .finish_for_host_saving(Some(tight), None, save),
            reply.finish_for_host(Some(tight), None),
        ),
        (
            refusal
                .clone()
                .finish_refusal_rendered_saving(tight, render, save),
            refusal.finish_refusal_rendered(tight, render),
        ),
    ] {
        assert!(plain.fits_host && plain.cut.is_some());
        assert_eq!(saving, plain, "byte for byte the result without a file");
    }
    assert!(!files.path().exists());
}
