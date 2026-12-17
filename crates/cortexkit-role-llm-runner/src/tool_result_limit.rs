//! Provider-result accounting before rendering. Select the measure from the
//! negotiated result format, never from a JSON body's appearance. Late replies
//! use the same measure on their payload, not their late-result envelope.
//! Tool-provider has no runner dependency, so importing its measure shares
//! accounting without introducing a dependency cycle.
//! The limits measure only the tool's own output. Messages the runner delivers
//! riding on a tool result (rides, CONTRACT §9.7), whether rendered as
//! appended text or as system messages, never count in any of these helpers.
//!
//! A runner applies one of two rules (CONTRACT §11.3.1). The current rule
//! cuts a result over [`MAX_MODEL_VISIBLE_BYTES`] or [`MAX_MODEL_VISIBLE_LINES`]
//! once at intake, keeping its start and appending [`cut_note`]: [`cut`],
//! [`cut_legacy`] and [`cut_refusal`]. The earlier rule, which a runner may
//! keep until the providers it serves fit the limits, discards a whole result
//! over [`LEGACY_DISCARD_BYTES`]: [`enforce`] and the other deprecated helpers.

use cortexkit_role_tool_provider::result::{self, ContentPart, ToolResult};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use result::{MAX_MODEL_VISIBLE_BYTES, MAX_MODEL_VISIBLE_LINES};

/// The earlier rule's inclusive limit (65,536 bytes): a runner that hasn't
/// moved to [`cut`] replaces a larger result with a `tool_result_too_large`
/// error. It is not the current model-visible limit, which is
/// [`MAX_MODEL_VISIBLE_BYTES`].
pub const LEGACY_DISCARD_BYTES: usize = 65_536;

pub const OUTPUT_DISCARDED: &str = "The tool ran, but its output exceeded 64 KiB and was discarded. The call must not be repeated just to see the output.";
pub const INTERIM_DISCARDED: &str = "The tool is still pending; its interim output exceeded 64 KiB and was discarded. Its late result will still be collected.";

/// Metadata carried by a native synthetic size-error result under the earlier
/// rule. The renderer chooses its host's error representation, without losing
/// this measurement.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[non_exhaustive]
pub struct SizeError {
    pub reason: String,
    pub bytes: usize,
    pub limit: usize,
}

impl SizeError {
    /// A size error for a result of `bytes`, with `limit`
    /// [`LEGACY_DISCARD_BYTES`].
    pub fn new(bytes: usize) -> Self {
        Self {
            reason: crate::errors::tool_result_reasons::TOOL_RESULT_TOO_LARGE.into(),
            bytes,
            limit: LEGACY_DISCARD_BYTES,
        }
    }
}

fn size_error(bytes: usize) -> Option<SizeError> {
    (bytes > LEGACY_DISCARD_BYTES).then(|| SizeError::new(bytes))
}

/// Replace a negotiated result over [`LEGACY_DISCARD_BYTES`], without changing
/// a held call into a completed call. Returns whether output was discarded.
/// Never dispatches a call; the runner records this result instead of
/// retrying or truncating it.
#[deprecated(
    since = "0.10.40",
    note = "the earlier discard rule; a runner whose providers fit the limits uses `cut` (CONTRACT §11.3.1)"
)]
pub fn enforce(result: &mut ToolResult) -> bool {
    let bytes = result::model_visible_bytes(result);
    if bytes <= LEGACY_DISCARD_BYTES {
        return false;
    }
    let message = if result.held.is_some() {
        INTERIM_DISCARDED
    } else {
        OUTPUT_DISCARDED
    };
    result.content = vec![ContentPart::text(message)];
    result.structured_content = Some(
        serde_json::to_value(SizeError::new(bytes))
            .unwrap()
            .as_object()
            .unwrap()
            .clone(),
    );
    if result.held.is_none() {
        result.is_error = Some(true);
        result.error_code = Some(crate::errors::tool_result_reasons::TOOL_RESULT_TOO_LARGE.into());
    }
    true
}

/// Legacy results count strings as UTF-8 and other values as canonical JSON.
/// On `true`, store a native error result with [`OUTPUT_DISCARDED`], not a
/// shortened success. A held reply stays pending instead.
#[deprecated(
    since = "0.10.40",
    note = "the earlier discard rule; a runner whose providers fit the limits uses `cut_legacy` (CONTRACT §11.3.1)"
)]
pub fn legacy_oversized(body: &Value) -> bool {
    #[allow(deprecated)]
    legacy_size_error(body).is_some()
}

/// The size error for a legacy body over [`LEGACY_DISCARD_BYTES`].
#[deprecated(
    since = "0.10.40",
    note = "the earlier discard rule; a runner whose providers fit the limits uses `cut_legacy` (CONTRACT §11.3.1)"
)]
pub fn legacy_size_error(body: &Value) -> Option<SizeError> {
    size_error(result::legacy_model_visible_bytes(body))
}

/// Refusals count only their message, remain refusals, and never imply that
/// execution occurred. Replace a message over [`LEGACY_DISCARD_BYTES`] with a
/// size error.
#[deprecated(
    since = "0.10.40",
    note = "the earlier discard rule; a runner whose providers fit the limits uses `cut_refusal` (CONTRACT §11.3.1)"
)]
pub fn refusal_oversized(message: &str) -> bool {
    #[allow(deprecated)]
    refusal_size_error(message).is_some()
}

/// The size error for a refusal message over [`LEGACY_DISCARD_BYTES`].
#[deprecated(
    since = "0.10.40",
    note = "the earlier discard rule; a runner whose providers fit the limits uses `cut_refusal` (CONTRACT §11.3.1)"
)]
pub fn refusal_size_error(message: &str) -> Option<SizeError> {
    size_error(message.len())
}

/// What the runner's cut left out of one result (CONTRACT §11.3.1). The
/// runner stores it with the cut result and serves it as the display tool
/// result's `cut` member, so apps never parse the note.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub struct ResultCut {
    /// The measured line count minus the lines kept; a line cut partway
    /// counts as kept.
    pub lines_omitted: usize,
    /// The measured byte count minus the bytes kept.
    pub bytes_omitted: usize,
}

impl ResultCut {
    pub fn new(lines_omitted: usize, bytes_omitted: usize) -> Self {
        Self {
            lines_omitted,
            bytes_omitted,
        }
    }
}

/// The note the cut appends after every kept part, exactly
/// `[The runner cut this result: 1 more line (<B> bytes) was left out.]` when
/// `lines_omitted` is 1, or
/// `[The runner cut this result: <L> more lines (<B> bytes) were left out.]`
/// otherwise. `<L>` and `<B>` are `lines_omitted` and `bytes_omitted` in
/// plain decimal digits. It names no way to read the rest, and it doesn't count
/// toward the limits.
pub fn cut_note(cut: &ResultCut) -> String {
    let (line, verb) = if cut.lines_omitted == 1 {
        ("line", "was")
    } else {
        ("lines", "were")
    };
    format!(
        "[The runner cut this result: {} more {line} ({} bytes) {verb} left out.]",
        cut.lines_omitted, cut.bytes_omitted
    )
}

/// What remains of the two limits while the cut walks a result's parts.
struct Budget {
    bytes: usize,
    lines: usize,
}

impl Budget {
    fn full() -> Self {
        Self {
            bytes: MAX_MODEL_VISIBLE_BYTES,
            lines: MAX_MODEL_VISIBLE_LINES,
        }
    }

    fn fits(&self, bytes: usize, lines: usize) -> bool {
        bytes <= self.bytes && lines <= self.lines
    }

    fn take(&mut self, bytes: usize, lines: usize) {
        self.bytes -= bytes;
        self.lines -= lines;
    }
}

fn within_limits(bytes: usize, lines: usize) -> bool {
    bytes <= MAX_MODEL_VISIBLE_BYTES && lines <= MAX_MODEL_VISIBLE_LINES
}

/// How many leading bytes of `text`, which doesn't fit whole, the cut keeps:
/// up to the end of the last complete line that fits both budgets (just after
/// its `\n`), or, when not even the first line fits, up to the last UTF-8
/// character boundary within the byte budget. That fallback never ends between
/// the `\r` and `\n` of a CRLF pair, since `\n` is what ends the line. With no
/// line left in the budget nothing is kept, because any kept byte would start
/// a line.
fn text_keep(text: &str, budget: &Budget) -> usize {
    let mut keep = 0;
    for (lines, (at, _)) in text.match_indices('\n').enumerate() {
        let end = at + 1;
        if end > budget.bytes || lines + 1 > budget.lines {
            break;
        }
        keep = end;
    }
    if keep > 0 || budget.lines == 0 {
        return keep;
    }
    let mut end = budget.bytes.min(text.len());
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    if end > 0 && text.as_bytes()[end - 1] == b'\r' && text.as_bytes().get(end) == Some(&b'\n') {
        end -= 1;
    }
    end
}

fn canonical_json_len(value: &Value) -> usize {
    serde_jcs::to_vec(value)
        .expect("a decoded JSON value has a canonical form")
        .len()
}

/// Cut a `tool-result/v1` reply that is over [`MAX_MODEL_VISIBLE_BYTES`] or
/// [`MAX_MODEL_VISIBLE_LINES`] (CONTRACT §11.3.1), once, at intake, before
/// the runner stores it. `None` means the reply is within both limits and is
/// left unchanged.
///
/// The cut keeps the start of the reply. Parts are taken in order: a text part
/// is kept whole while it fits what remains of both budgets, and the first one
/// that doesn't is cut: just after the last complete line that fits, or, when
/// not even its first line fits, at the last UTF-8 character boundary within
/// the byte budget, never between a `\r` and its `\n`; it is dropped when
/// nothing of it fits. A part of an unknown type is kept whole if its
/// canonical JSON fits and is otherwise dropped whole. Every text or unknown
/// part after the cut point is dropped. Image parts stay where they are. The
/// [`cut_note`] is appended as one final text part. `isError`, `errorCode`,
/// `held` and `structuredContent` are never touched, so a failed result stays
/// failed and a held reply stays pending.
pub fn cut(result: &mut ToolResult) -> Option<ResultCut> {
    let bytes = result::model_visible_bytes(result);
    let lines = result::model_visible_lines(result);
    if within_limits(bytes, lines) {
        return None;
    }
    let mut budget = Budget::full();
    let mut past_cut = false;
    let mut kept = Vec::with_capacity(result.content.len() + 1);
    for part in std::mem::take(&mut result.content) {
        match part {
            ContentPart::Image(_) => kept.push(part),
            _ if past_cut => {}
            ContentPart::Text { mut text } => {
                let (part_bytes, part_lines) = (text.len(), result::text_lines(&text));
                if budget.fits(part_bytes, part_lines) {
                    budget.take(part_bytes, part_lines);
                } else {
                    past_cut = true;
                    text.truncate(text_keep(&text, &budget));
                }
                // An empty text block adds nothing a model reads, and some
                // model APIs refuse one.
                if !text.is_empty() || !past_cut {
                    kept.push(ContentPart::text(text));
                }
            }
            ContentPart::Unknown(value) => {
                let part_bytes = canonical_json_len(&value);
                if budget.fits(part_bytes, 1) {
                    budget.take(part_bytes, 1);
                    kept.push(ContentPart::Unknown(value));
                } else {
                    past_cut = true;
                }
            }
            other => {
                // A part kind this crate doesn't know yet: measure it with the
                // shared helpers and keep or drop it whole.
                let alone = ToolResult::new(vec![other]);
                let (part_bytes, part_lines) = (
                    result::model_visible_bytes(&alone),
                    result::model_visible_lines(&alone),
                );
                if budget.fits(part_bytes, part_lines) {
                    budget.take(part_bytes, part_lines);
                    kept.extend(alone.content);
                } else {
                    past_cut = true;
                }
            }
        }
    }
    result.content = kept;
    let cut = ResultCut::new(
        lines - result::model_visible_lines(result),
        bytes - result::model_visible_bytes(result),
    );
    result.content.push(ContentPart::text(cut_note(&cut)));
    Some(cut)
}

/// Cut a legacy body over either limit: a JSON string is cut as one text, any
/// other value as its canonical (RFC 8785) JSON text, since that is what the
/// model reads. The returned reply holds the kept text and the [`cut_note`] as
/// two text parts, for the runner to store in place of the body. `None` means
/// the body is within both limits; store it unchanged.
pub fn cut_legacy(body: &Value) -> Option<(ToolResult, ResultCut)> {
    if within_limits(
        result::legacy_model_visible_bytes(body),
        result::legacy_model_visible_lines(body),
    ) {
        return None;
    }
    let text = match body {
        Value::String(text) => text.clone(),
        other => String::from_utf8(
            serde_jcs::to_vec(other).expect("a decoded JSON value has a canonical form"),
        )
        .expect("canonical JSON is UTF-8"),
    };
    let mut reply = ToolResult::new(vec![ContentPart::text(text)]);
    let cut = cut(&mut reply)?;
    Some((reply, cut))
}

/// Cut a refusal's `message` over either limit, keeping the refusal and its
/// code. A message is one text, so the [`cut_note`] follows the kept text on
/// its own line: a `\n` is added first unless the kept text is empty or
/// already ends with `\n`. `None` means the message is within both limits
/// and is unchanged.
pub fn cut_refusal(message: &mut String) -> Option<ResultCut> {
    let bytes = message.len();
    let lines = result::text_lines(message);
    if within_limits(bytes, lines) {
        return None;
    }
    message.truncate(text_keep(message, &Budget::full()));
    let cut = ResultCut::new(lines - result::text_lines(message), bytes - message.len());
    if !message.is_empty() && !message.ends_with('\n') {
        message.push('\n');
    }
    message.push_str(&cut_note(&cut));
    Some(cut)
}

#[cfg(test)]
#[allow(deprecated)]
mod tests {
    use super::*;
    use serde_json::json;

    fn text(text: impl Into<String>) -> ContentPart {
        ContentPart::text(text)
    }

    fn image() -> ContentPart {
        ContentPart::image(result::ImageContent::new("image/png", "AA==", 1, 1))
    }

    fn note(lines: usize, bytes: usize) -> ContentPart {
        text(cut_note(&ResultCut::new(lines, bytes)))
    }

    /// Cut a one-text reply and return what it kept and what it reported.
    fn cut_one(body: String) -> (Vec<ContentPart>, Option<ResultCut>) {
        let mut reply = ToolResult::new(vec![text(body)]);
        let cut = cut(&mut reply);
        (reply.content, cut)
    }

    #[test]
    fn tool_result_limit_is_inclusive_and_discards_whole_output() {
        let mut result = ToolResult::new(vec![ContentPart::text("é".repeat(32_768))]);
        assert!(!enforce(&mut result));
        result.content.push(ContentPart::text("!"));
        assert!(enforce(&mut result));
        assert_eq!(result.content, vec![ContentPart::text(OUTPUT_DISCARDED)]);
        assert_eq!(result.is_error, Some(true));
        assert_eq!(result.structured_content.as_ref().unwrap()["bytes"], 65_537);
        assert_eq!(result.structured_content.as_ref().unwrap()["limit"], 65_536);
        assert!(result.held.is_none());
        assert!(!legacy_oversized(&Value::String("x".repeat(65_536))));
        assert!(legacy_oversized(&Value::String("x".repeat(65_537))));
        assert!(!refusal_oversized(&"x".repeat(65_536)));
        assert!(refusal_oversized(&"x".repeat(65_537)));
    }

    #[test]
    fn oversized_interim_output_does_not_complete_a_held_call() {
        let mut result = ToolResult::new(vec![ContentPart::text("x".repeat(65_537))]);
        result.held = Some(result::HeldReply::new("person_wait"));
        assert!(enforce(&mut result));
        assert_eq!(result.content, vec![ContentPart::text(INTERIM_DISCARDED)]);
        assert_eq!(result.held.unwrap().reason, "person_wait");
        assert_eq!(result.is_error, None);
        assert_eq!(result.error_code, None);
    }

    #[test]
    fn the_note_has_exact_bytes() {
        assert_eq!(
            cut_note(&ResultCut::new(0, 1)),
            "[The runner cut this result: 0 more lines (1 bytes) were left out.]"
        );
        assert_eq!(
            cut_note(&ResultCut::new(1, 2)),
            "[The runner cut this result: 1 more line (2 bytes) was left out.]"
        );
        assert_eq!(
            cut_note(&ResultCut::new(2, 4)),
            "[The runner cut this result: 2 more lines (4 bytes) were left out.]"
        );
        assert_eq!(
            cut_note(&ResultCut::new(12, 3456)),
            "[The runner cut this result: 12 more lines (3456 bytes) were left out.]"
        );
        assert_eq!(
            serde_json::to_value(ResultCut::new(1, 2)).unwrap(),
            json!({"lines_omitted": 1, "bytes_omitted": 2})
        );
    }

    #[test]
    fn a_reply_within_both_limits_is_left_unchanged() {
        let mut reply = ToolResult::new(vec![
            text("a\n".repeat(1_998)),
            image(),
            ContentPart::Unknown(json!({"type": "blob"})),
            text("b".repeat(51_200 - 3_996 - 15)),
        ])
        .with_structured_content(json!({"k": "v"}).as_object().unwrap().clone());
        assert_eq!(result::model_visible_bytes(&reply), MAX_MODEL_VISIBLE_BYTES);
        assert_eq!(result::model_visible_lines(&reply), MAX_MODEL_VISIBLE_LINES);
        let before = serde_json::to_vec(&reply).unwrap();
        assert_eq!(cut(&mut reply), None);
        assert_eq!(serde_json::to_vec(&reply).unwrap(), before);
    }

    #[test]
    fn bytes_at_the_limit_stay_and_one_past_is_cut() {
        assert_eq!(cut_one("a".repeat(51_200)).1, None);
        let (kept, cut) = cut_one("a".repeat(51_201));
        assert_eq!(cut, Some(ResultCut::new(0, 1)));
        assert_eq!(kept, vec![text("a".repeat(51_200)), note(0, 1)]);
    }

    #[test]
    fn lines_at_the_limit_stay_and_one_past_is_cut_at_a_line_end() {
        assert_eq!(cut_one("a\n".repeat(2_000)).1, None);
        let (kept, cut) = cut_one("a\n".repeat(2_001));
        assert_eq!(cut, Some(ResultCut::new(1, 2)));
        assert_eq!(kept, vec![text("a\n".repeat(2_000)), note(1, 2)]);
        // A final line without `\n` is a line too.
        let (kept, cut) = cut_one(format!("{}z", "a\n".repeat(2_000)));
        assert_eq!(cut, Some(ResultCut::new(1, 1)));
        assert_eq!(kept[0], text("a\n".repeat(2_000)));
    }

    #[test]
    fn a_complete_line_ending_exactly_at_the_byte_limit_is_kept() {
        // 100 short lines, then one line whose `\n` is byte 51,200, then a
        // line that puts the part over the limit.
        let fits = format!("{}{}\n", "a\n".repeat(100), "c".repeat(51_200 - 200 - 1));
        assert_eq!(fits.len(), 51_200);
        let (kept, cut) = cut_one(format!("{fits}dd"));
        assert_eq!(cut, Some(ResultCut::new(1, 2)));
        assert_eq!(kept, vec![text(fits), note(1, 2)]);
    }

    #[test]
    fn crlf_text_is_never_split_between_cr_and_lf() {
        // A lone `\r` ends no line, so these 2,001 CRLF lines are 2,001 lines.
        let (kept, cut) = cut_one("a\r\n".repeat(2_001));
        assert_eq!(cut, Some(ResultCut::new(1, 3)));
        assert_eq!(kept[0], text("a\r\n".repeat(2_000)));
        // One line too long for the bytes whose byte budget ends between its
        // `\r` and `\n`: the cut steps back before the `\r`.
        let (kept, cut) = cut_one(format!("{}\r\n", "x".repeat(51_199)));
        assert_eq!(cut, Some(ResultCut::new(0, 2)));
        assert_eq!(kept[0], text("x".repeat(51_199)));
        // A lone `\r` is an ordinary byte: this text is one line, within
        // both limits.
        assert_eq!(cut_one("a\r".repeat(2_001)).1, None);
    }

    #[test]
    fn one_huge_line_is_cut_at_a_utf8_boundary() {
        let (kept, cut) = cut_one("€".repeat(17_067));
        assert_eq!(cut, Some(ResultCut::new(0, 3)));
        assert_eq!(kept, vec![text("€".repeat(17_066)), note(0, 3)]);
        // A first line too long for the bytes is cut within it even when
        // shorter lines follow.
        let (kept, cut) = cut_one(format!("{}\nshort\n", "é".repeat(30_000)));
        assert_eq!(cut, Some(ResultCut::new(1, 60_007 - 51_200)));
        assert_eq!(kept[0], text("é".repeat(25_600)));
    }

    #[test]
    fn the_second_text_part_is_cut_and_the_third_dropped() {
        let mut reply = ToolResult::new(vec![
            text("a\n".repeat(1_000)),
            text("b\n".repeat(1_500)),
            text("c"),
        ]);
        let cut = cut(&mut reply);
        assert_eq!(cut, Some(ResultCut::new(501, 1_001)));
        assert_eq!(
            reply.content,
            vec![
                text("a\n".repeat(1_000)),
                text("b\n".repeat(1_000)),
                note(501, 1_001)
            ]
        );
    }

    #[test]
    fn a_text_part_with_no_line_left_is_dropped() {
        let mut reply = ToolResult::new(vec![text("a\n".repeat(2_000)), text("b")]);
        assert_eq!(cut(&mut reply), Some(ResultCut::new(1, 1)));
        assert_eq!(reply.content, vec![text("a\n".repeat(2_000)), note(1, 1)]);
    }

    #[test]
    fn an_unknown_part_is_kept_or_dropped_whole() {
        let small = json!({"type": "blob"});
        let large = json!({"type": "blob", "data": "x".repeat(300)});
        let large_bytes = serde_jcs::to_vec(&large).unwrap().len();
        let mut reply = ToolResult::new(vec![
            ContentPart::Unknown(small.clone()),
            text("a".repeat(51_000)),
            ContentPart::Unknown(large),
            text("zzz"),
        ]);
        let cut = cut(&mut reply);
        assert_eq!(cut, Some(ResultCut::new(2, large_bytes + 3)));
        assert_eq!(
            reply.content,
            vec![
                ContentPart::Unknown(small),
                text("a".repeat(51_000)),
                note(2, large_bytes + 3)
            ]
        );
    }

    #[test]
    fn image_parts_stay_in_place_after_the_cut_point() {
        let mut reply =
            ToolResult::new(vec![image(), text("a".repeat(51_201)), image(), text("b")]);
        assert_eq!(cut(&mut reply), Some(ResultCut::new(1, 2)));
        assert_eq!(
            reply.content,
            vec![image(), text("a".repeat(51_200)), image(), note(1, 2)]
        );
    }

    #[test]
    fn a_held_reply_stays_held_and_an_error_keeps_its_code() {
        let structured = json!({"rows": 3}).as_object().unwrap().clone();
        let mut held = ToolResult::new(vec![text("x".repeat(51_201))])
            .with_held(result::HeldReply::new("running"))
            .with_structured_content(structured.clone());
        assert!(cut(&mut held).is_some());
        assert_eq!(held.held, Some(result::HeldReply::new("running")));
        assert_eq!(held.is_error, None);
        assert_eq!(held.error_code, None);
        assert_eq!(held.structured_content, Some(structured.clone()));

        let mut failed = ToolResult::new(vec![text("e\n".repeat(2_001))])
            .with_error("tool_failed")
            .with_structured_content(structured.clone());
        assert_eq!(cut(&mut failed), Some(ResultCut::new(1, 2)));
        assert_eq!(failed.is_error, Some(true));
        assert_eq!(failed.error_code.as_deref(), Some("tool_failed"));
        assert_eq!(failed.structured_content, Some(structured));
        assert!(failed.held.is_none());
    }

    #[test]
    fn a_refusal_message_is_cut_with_the_note_on_its_own_line() {
        let mut within = "x".repeat(51_200);
        assert_eq!(cut_refusal(&mut within), None);
        assert_eq!(within, "x".repeat(51_200));

        let mut long_line = "x".repeat(51_201);
        assert_eq!(cut_refusal(&mut long_line), Some(ResultCut::new(0, 1)));
        assert_eq!(
            long_line,
            format!(
                "{}\n{}",
                "x".repeat(51_200),
                cut_note(&ResultCut::new(0, 1))
            )
        );

        let mut many_lines = "r\n".repeat(2_001);
        assert_eq!(cut_refusal(&mut many_lines), Some(ResultCut::new(1, 2)));
        assert_eq!(
            many_lines,
            format!("{}{}", "r\n".repeat(2_000), cut_note(&ResultCut::new(1, 2)))
        );
    }

    #[test]
    fn legacy_bodies_are_cut_as_their_text() {
        assert!(cut_legacy(&json!("a\n".repeat(2_000))).is_none());
        let (reply, cut) = cut_legacy(&json!("a\n".repeat(2_001))).unwrap();
        assert_eq!(cut, ResultCut::new(1, 2));
        assert_eq!(reply.content, vec![text("a\n".repeat(2_000)), note(1, 2)]);

        // An object is one line of canonical JSON, `{"k":"` then the value.
        let body = json!({"k": "x".repeat(51_200)});
        assert!(cut_legacy(&json!({"k": "x".repeat(51_192)})).is_none());
        let (reply, cut) = cut_legacy(&body).unwrap();
        assert_eq!(cut, ResultCut::new(0, 8));
        assert_eq!(
            reply.content,
            vec![
                text(format!("{{\"k\":\"{}", "x".repeat(51_194))),
                note(0, 8)
            ]
        );
    }

    #[test]
    fn the_display_part_carries_the_cut_only_when_there_was_one() {
        let part = crate::display::ToolResultPart::new("0", "call", false, "kept", vec![], None);
        assert!(serde_json::to_value(&part).unwrap().get("cut").is_none());
        let part = part.with_cut(ResultCut::new(3, 40));
        let value = serde_json::to_value(&part).unwrap();
        assert_eq!(
            value["cut"],
            json!({"lines_omitted": 3, "bytes_omitted": 40})
        );
        let back: crate::display::ToolResultPart = serde_json::from_value(value).unwrap();
        assert_eq!(back, part);
    }
}
