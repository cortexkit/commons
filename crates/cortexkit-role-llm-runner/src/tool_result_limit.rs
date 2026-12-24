//! Provider-result accounting before rendering. Negotiation selects the
//! decoder; then only the selected model parts count. Late replies use the
//! same selection and measure on their payload, not their late-result envelope.
//! Tool-provider has no runner dependency, so importing its measure shares
//! accounting without introducing a dependency cycle.
//! The limits measure only the tool's own output. Messages the runner delivers
//! riding on a tool result (rides, CONTRACT §9.7), whether rendered as
//! appended text or as system messages, never count in any of these helpers.
//!
//! A runner applies one of two rules (CONTRACT §11.3.1). The current rule
//! cuts a result over [`MAX_MODEL_VISIBLE_BYTES`] or [`MAX_MODEL_VISIBLE_LINES`]
//! once at intake, keeping its start and appending [`cut_note`]: [`cut`],
//! [`cut_legacy`] and [`cut_refusal`]. For a host that shortens failed results
//! below those limits, [`cut_for_host`], [`cut_legacy_for_host`],
//! [`cut_refusal_for_host`] and [`cut_refusal_for_host_rendered`] cut a
//! failed result to the host's [`HostErrorLimit`] the same way. For a host
//! that also shortens successful results below the shared limits,
//! [`cut_for_host_limits`] and [`cut_legacy_for_host`] cut a successful result
//! to that host limit the same way. The earlier
//! rule, which a runner may keep until the providers it serves fit the limits,
//! discards a whole result over [`LEGACY_DISCARD_BYTES`]: [`enforce`] and the
//! other deprecated helpers.
//!
//! A runner that calls `post_tool` hooks shows them the whole text first and
//! cuts what they return: it holds the result in a [`HookedResult`], whose
//! `finish` functions make this same cut around the text the hooks added. Its
//! `finish_*_saving` functions also save the whole text in a file and name the
//! file in the note.
//!
//! Render only the parts from [`project`] or [`project_legacy`] when a result
//! fits. A cut returning `None` never authorizes forwarding the raw body.

use cortexkit_role_tool_provider::result::{self, ContentPart, ToolResult};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{borrow::Cow, time::SystemTime};

use crate::saved_output::{self, SavedOutput};

mod hooked;

pub use hooked::{
    cut_for_hook, hook_blocks_bytes, without_second_version, AddedTextTooLong, FinishedResult,
    HookBlocks, HookedResult, NoSuchBlock, HOOK_BLOCKS_MAX_BYTES,
};
pub use result::{
    LegacyModelProjection, MAX_MODEL_VISIBLE_BYTES, MAX_MODEL_VISIBLE_LINES,
    NO_MODEL_FACING_CONTENT,
};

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

/// Size metadata for the earlier whole-result discard rule. Read this before
/// calling [`enforce`]; the synthetic metadata is not provider program data.
#[allow(deprecated)]
pub fn typed_size_error(result: &ToolResult) -> Option<SizeError> {
    size_error(result::model_visible_bytes(result))
}

/// Replace a negotiated result over [`LEGACY_DISCARD_BYTES`], without changing
/// a held call into a completed call. Returns whether output was discarded.
/// Never dispatches a call; the runner records this result instead of
/// retrying or truncating it. Leaves program data unchanged; obtain discard
/// metadata separately via [`typed_size_error`] before calling this helper.
#[deprecated(
    since = "0.10.40",
    note = "the earlier discard rule; a runner whose providers fit the limits uses `cut` (CONTRACT §11.3.1)"
)]
pub fn enforce(result: &mut ToolResult) -> bool {
    if typed_size_error(result).is_none() {
        return false;
    }
    let message = if result.held.is_some() {
        INTERIM_DISCARDED
    } else {
        OUTPUT_DISCARDED
    };
    result.content = vec![ContentPart::text(message)];
    if result.held.is_none() {
        result.is_error = Some(true);
        result.error_code = Some(crate::errors::tool_result_reasons::TOOL_RESULT_TOO_LARGE.into());
    }
    true
}

/// Legacy results count only the [selected payload](result::legacy_model_content).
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

    /// The counts of two cuts of one result, one after the other.
    fn plus(self, later: Self) -> Self {
        Self::new(
            self.lines_omitted + later.lines_omitted,
            self.bytes_omitted + later.bytes_omitted,
        )
    }
}

/// The note line the cut appends after every kept part, exactly
/// `[The runner cut this result: 1 more line (<B>) was left out.]` when
/// `lines_omitted` is 1, or
/// `[The runner cut this result: <L> more lines (<B>) were left out.]`
/// otherwise, 0 included. `<B>` is `1 byte` when `bytes_omitted` is 1 and
/// `<n> bytes` otherwise, 0 included, where `<n>` is `bytes_omitted`; `<L>` is
/// `lines_omitted`; every number is in plain decimal digits. It names no way
/// to read the rest; [`cut_note_saved`] does. The cut puts a `\n` before it
/// when the kept text doesn't already end a line, so the note starts its own
/// line. Neither the note nor that `\n` counts toward the shared limits; both
/// count toward a host's own limit ([`cut_for_host`],
/// [`cut_refusal_for_host`]).
pub fn cut_note(cut: &ResultCut) -> String {
    let (line, verb) = if cut.lines_omitted == 1 {
        ("line", "was")
    } else {
        ("lines", "were")
    };
    let byte = if cut.bytes_omitted == 1 {
        "byte"
    } else {
        "bytes"
    };
    format!(
        "[The runner cut this result: {} more {line} ({} {byte}) {verb} left out.]",
        cut.lines_omitted, cut.bytes_omitted
    )
}

/// The note of a cut result whose whole text the runner saved (CONTRACT
/// §11.3.1, "The saved output"): the line of [`cut_note`] with one more
/// sentence before its `]`, `The output is saved in <path> until <date> at the
/// latest; read it with a line range.` When `long_lines` is `true`
/// ([`saved_output::has_long_line`]), the last half reads `it has very long
/// lines, so search it or cut it with a command.` `<date>` is the day of
/// `until` in UTC, as `YYYY-MM-DD`.
pub fn cut_note_saved(cut: &ResultCut, path: &str, until: SystemTime, long_lines: bool) -> String {
    let note = cut_note(cut);
    let advice = if long_lines {
        "it has very long lines, so search it or cut it with a command."
    } else {
        "read it with a line range."
    };
    format!(
        "{} The output is saved in {path} until {} at the latest; {advice}]",
        note.strip_suffix(']').unwrap_or(&note),
        saved_output::utc_day(until),
    )
}

/// Which note a cut appends, given what it leaves out: [`cut_note`] or
/// [`cut_note_saved`]. The two differ by the same text for every cut, so the
/// search for the largest fitting cut works with either.
type Note<'a> = &'a dyn Fn(&ResultCut) -> String;

/// Saves the whole text and says where. `None` means that there is no file.
type Save<'a> = &'a mut dyn FnMut(&str) -> Option<SavedOutput>;

/// The text that follows `kept` so that `note` starts its own line: the
/// note alone when `kept` is empty or already ends with `\n`, and otherwise a
/// `\n` and the note. `kept` is the last text the cut keeps: a refusal's kept
/// message, or a reply's last kept text part, ignoring any image or unknown
/// part after it. Apps join a reply's text parts without a separator, so the
/// note part carries its own line break.
fn note_after(kept: &str, note: String) -> String {
    if kept.is_empty() || kept.ends_with('\n') {
        note
    } else {
        format!("\n{note}")
    }
}

/// The unit a host counts its own limit in (CONTRACT §11.3.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum HostUnit {
    /// UTF-16 code units, as JavaScript's `String.length` counts them: one for
    /// a character in the Basic Multilingual Plane, and two (a surrogate pair)
    /// for any other character, such as most emoji.
    Utf16CodeUnits,
    /// UTF-8 bytes, as Rust's `str::len` counts them: one to four for each
    /// character.
    Utf8Bytes,
}

impl HostUnit {
    /// The length of `text` in this unit.
    pub fn measure(self, text: &str) -> usize {
        match self {
            Self::Utf16CodeUnits => text.encode_utf16().count(),
            Self::Utf8Bytes => text.len(),
        }
    }

    fn char_len(self, ch: char) -> usize {
        match self {
            Self::Utf16CodeUnits => ch.len_utf16(),
            Self::Utf8Bytes => ch.len_utf8(),
        }
    }
}

/// A host's own limit for failed results (CONTRACT §11.3.1). Such a host
/// shortens a failed result (an `isError` reply or a refusal) whose text is
/// longer than `max`, counted in `unit`, with its text parts joined by
/// `joiner`, even when the result is within the shared limits.
/// [`cut_for_host`] and [`cut_refusal_for_host`] cut a failed result to fit,
/// so the host passes it on unchanged and the model sees one accurate note.
/// A limit describes failed results made only of text, the only kind its
/// host's behaviour was measured for. A host that also shortens successful
/// results has a second value of this type for them, passed to
/// [`cut_for_host_limits`] as its `succeeded` limit.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct HostErrorLimit {
    /// The unit the host counts in.
    pub unit: HostUnit,
    /// The longest failed result the host passes on unchanged, inclusive.
    pub max: usize,
    /// What the host puts between a result's text parts when it joins them.
    pub joiner: Cow<'static, str>,
}

impl HostErrorLimit {
    pub fn new(unit: HostUnit, max: usize, joiner: impl Into<Cow<'static, str>>) -> Self {
        Self {
            unit,
            max,
            joiner: joiner.into(),
        }
    }
}

/// Claude Code's limit for failed results made only of text parts, measured
/// in Claude Code 2.1.352. It joins the text parts with one `\n` and counts
/// UTF-16 code units, so a character outside the Basic Multilingual Plane,
/// such as most emoji, counts two. A failed result of 11,024 units passes
/// unchanged; one of 11,025 units is shortened. It was not measured for
/// failed results with an image or any other part that isn't text, which
/// [`cut_for_host`] leaves to the shared limits. A runner moves to a new
/// limit when the host's behaviour changes.
pub const CLAUDE_CODE_TEXT_ERROR_LIMIT: HostErrorLimit = HostErrorLimit {
    unit: HostUnit::Utf16CodeUnits,
    max: 11_024,
    joiner: Cow::Borrowed("\n"),
};

/// What a cut counts beside bytes and lines: a host's unit, or the length of
/// a text inside a compact JSON string, which bounds what a hook is sent.
#[derive(Clone, Copy)]
enum Unit {
    Host(HostUnit),
    Json,
}

impl Unit {
    fn measure(self, text: &str) -> usize {
        match self {
            Self::Host(unit) => unit.measure(text),
            Self::Json => text.chars().map(hooked::json_char_len).sum(),
        }
    }

    fn char_len(self, ch: char) -> usize {
        match self {
            Self::Host(unit) => unit.char_len(ch),
            Self::Json => hooked::json_char_len(ch),
        }
    }
}

/// Text that hooks put around one part (CONTRACT §11.3.1, "What hooks add
/// isn't cut away"). It is never cut and never counts toward the shared
/// limits.
#[derive(Clone, Debug, Default, PartialEq)]
struct Added {
    before: String,
    after: String,
}

impl Added {
    fn is_empty(&self) -> bool {
        self.before.is_empty() && self.after.is_empty()
    }

    fn measure(&self, unit: Unit) -> usize {
        unit.measure(&self.before) + unit.measure(&self.after)
    }

    /// The part's text as it is stored: `own` with the added text around it.
    fn around(&self, own: &str) -> String {
        [&self.before, own, &self.after].concat()
    }
}

/// What remains of the limits while the cut walks a result's parts.
struct Budget {
    bytes: usize,
    lines: usize,
    /// The limit counted in another [`Unit`], when the cut has one.
    room: Option<Room>,
}

impl Budget {
    /// The shared limits alone.
    fn shared() -> Self {
        Self {
            bytes: MAX_MODEL_VISIBLE_BYTES,
            lines: MAX_MODEL_VISIBLE_LINES,
            room: None,
        }
    }

    fn with_room(mut self, room: Room) -> Self {
        self.room = Some(room);
        self
    }

    fn fits(&self, size: &PartSize) -> bool {
        let room_fits = match &self.room {
            Some(room) => size.units + size.overhead <= room.left,
            None => true,
        };
        size.bytes <= self.bytes && size.lines <= self.lines && room_fits
    }

    fn take(&mut self, size: &PartSize) {
        self.bytes -= size.bytes;
        self.lines -= size.lines;
        if let Some(room) = &mut self.room {
            room.left -= size.units + size.overhead;
        }
    }
}

/// What remains of a host's limit, or of the hook bound, in its own unit.
///
/// A host's room starts without what the note's text takes, the `\n` before
/// it included when the cut needs one ([`fit_note`] holds back exactly what
/// the final note text takes), and without the text hooks added. A reply's
/// host text is its kept parts and then the note part, joined by the host's
/// joiner, so each kept part also pays for one joiner
/// ([`PartSize::overhead`]): the first for the one before the note part, each
/// later one for the one before itself. A refusal's message is one text, so
/// its kept text pays no joiner. When nothing is kept, the note stands alone.
struct Room {
    unit: Unit,
    left: usize,
}

impl Room {
    fn for_host(limit: &HostErrorLimit, held_back: usize) -> Self {
        Self {
            unit: Unit::Host(limit.unit),
            left: limit.max.saturating_sub(held_back),
        }
    }
}

/// One part's measures: UTF-8 bytes and lines for the shared limits, and its
/// length in the cut's other unit (0 when it has none).
struct PartSize {
    bytes: usize,
    lines: usize,
    units: usize,
    /// What keeping the part costs in the other unit on top of `units`: a
    /// host's joiner, or a JSON string's quotes and comma. 0 for a part with
    /// added text, which stays, and pays this, whatever the cut keeps of it.
    overhead: usize,
}

/// Measure each part. [`cut_for_host`] applies a host's limit only to results
/// made only of text; any other part is given its byte length in a host's
/// unit, which is never less than its length in any [`HostUnit`]. A part that
/// isn't text is not among a hook's `blocks`, so it takes no room there.
/// `overhead` is what keeping a part costs beyond its text ([`PartSize`]).
fn part_sizes(
    content: &[ContentPart],
    added: &[Added],
    unit: Option<Unit>,
    overhead: usize,
) -> Vec<PartSize> {
    let other_units = |bytes: usize| match unit {
        Some(Unit::Json) => (0, 0),
        _ => (bytes, overhead),
    };
    content
        .iter()
        .enumerate()
        .map(|(index, part)| match part {
            ContentPart::Text { text } => PartSize {
                bytes: text.len(),
                lines: result::text_lines(text),
                units: unit.map_or(0, |unit| unit.measure(text)),
                overhead: match added.get(index) {
                    Some(added) if !added.is_empty() => 0,
                    _ => overhead,
                },
            },
            ContentPart::Image(_) => PartSize {
                bytes: 0,
                lines: 0,
                units: 0,
                overhead: 0,
            },
            ContentPart::Unknown(value) => {
                let bytes = canonical_json_len(value);
                let (units, overhead) = other_units(bytes);
                PartSize {
                    bytes,
                    lines: 1,
                    units,
                    overhead,
                }
            }
            other => {
                // A part kind this crate doesn't know yet: measure it with the
                // shared helpers.
                let alone = ToolResult::new(vec![other.clone()]);
                let bytes = result::model_visible_bytes(&alone);
                let (units, overhead) = other_units(bytes);
                PartSize {
                    bytes,
                    lines: result::model_visible_lines(&alone),
                    units,
                    overhead,
                }
            }
        })
        .collect()
}

/// What a result's added texts take in `unit` whatever the cut keeps, each
/// part that has one paying `overhead` once.
fn added_units(added: &[Added], unit: Unit, overhead: usize) -> usize {
    added
        .iter()
        .filter(|added| !added.is_empty())
        .map(|added| added.measure(unit) + overhead)
        .sum()
}

/// The length of a result's parts, images left out and added text included,
/// joined by the host's joiner: what the host measures when nothing is cut.
fn joined_units(content: &[ContentPart], limit: &HostErrorLimit) -> usize {
    let unit = Unit::Host(limit.unit);
    let sizes = part_sizes(content, &[], Some(unit), 0);
    let joined: Vec<usize> = content
        .iter()
        .zip(sizes)
        .filter(|(part, _)| !matches!(part, ContentPart::Image(_)))
        .map(|(_, size)| size.units)
        .collect();
    joined.iter().sum::<usize>() + joined.len().saturating_sub(1) * unit.measure(&limit.joiner)
}

fn within_limits(bytes: usize, lines: usize) -> bool {
    bytes <= MAX_MODEL_VISIBLE_BYTES && lines <= MAX_MODEL_VISIBLE_LINES
}

/// How many leading bytes of `text`, which doesn't fit whole, the cut keeps:
/// up to the end of the last complete line that fits every budget (just after
/// its `\n`), or, when not even the first line fits, up to the last character
/// boundary that fits, each character counted in the host's unit when a
/// host's limit applies. A character is never split, so neither is a UTF-16
/// surrogate pair nor a UTF-8 sequence. That fallback never ends between the
/// `\r` and `\n` of a CRLF pair, since `\n` is what ends the line. With no
/// line left in the budget nothing is kept, because any kept byte would start
/// a line. `overhead` is what keeping any of it costs ([`PartSize`]).
fn text_keep(text: &str, budget: &Budget, overhead: usize) -> usize {
    let room = budget.room.as_ref();
    let mut keep = 0;
    let mut keep_units = 0;
    for (lines, (at, _)) in text.match_indices('\n').enumerate() {
        let end = at + 1;
        if end > budget.bytes || lines + 1 > budget.lines {
            break;
        }
        if let Some(room) = room {
            let units = keep_units + room.unit.measure(&text[keep..end]);
            if units + overhead > room.left {
                break;
            }
            keep_units = units;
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
    if let Some(room) = room {
        let mut units = 0;
        let mut fits = 0;
        for (at, ch) in text[..end].char_indices() {
            units += room.unit.char_len(ch);
            if units + overhead > room.left {
                break;
            }
            fits = at + ch.len_utf8();
        }
        end = fits;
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

/// What the cut does with one part.
#[derive(Clone, Copy)]
enum Keep {
    Whole,
    /// A text part's first bytes; none means the part is dropped.
    Prefix(usize),
    Drop,
}

/// Walk the parts in order and decide what the cut keeps of each.
fn plan_cut(content: &[ContentPart], sizes: &[PartSize], mut budget: Budget) -> Vec<Keep> {
    let mut past_cut = false;
    let mut plan = Vec::with_capacity(content.len());
    for (part, size) in content.iter().zip(sizes) {
        let keep = match part {
            ContentPart::Image(_) => Keep::Whole,
            _ if past_cut => Keep::Drop,
            _ if budget.fits(size) => {
                budget.take(size);
                Keep::Whole
            }
            ContentPart::Text { text } => {
                past_cut = true;
                Keep::Prefix(text_keep(text, &budget, size.overhead))
            }
            // A part of any other kind is kept or dropped whole.
            _ => {
                past_cut = true;
                Keep::Drop
            }
        };
        plan.push(keep);
    }
    plan
}

/// What a plan leaves out of a result measured at `bytes` and `lines`.
fn plan_omits(
    content: &[ContentPart],
    sizes: &[PartSize],
    plan: &[Keep],
    bytes: usize,
    lines: usize,
) -> ResultCut {
    let (mut kept_bytes, mut kept_lines) = (0, 0);
    for ((part, size), keep) in content.iter().zip(sizes).zip(plan) {
        match (keep, part) {
            (Keep::Whole, _) => {
                kept_bytes += size.bytes;
                kept_lines += size.lines;
            }
            (Keep::Prefix(end), ContentPart::Text { text }) => {
                kept_bytes += end;
                kept_lines += result::text_lines(&text[..*end]);
            }
            _ => {}
        }
    }
    ResultCut::new(lines - kept_lines, bytes - kept_bytes)
}

/// The note text a plan's cut appends as its final part: [`note_after`] the
/// last text part the plan leaves, the text hooks added to it included. Image
/// and unknown parts are skipped, so an image after the last kept text doesn't
/// change whether the note needs its own `\n`.
fn plan_note(content: &[ContentPart], added: &[Added], plan: &[Keep], note: String) -> String {
    let last_text = content
        .iter()
        .zip(plan)
        .enumerate()
        .rev()
        .find_map(|(index, (part, keep))| {
            let ContentPart::Text { text } = part else {
                return None;
            };
            let own = match keep {
                Keep::Whole => Some(text.as_str()),
                Keep::Prefix(end) if *end > 0 => Some(&text[..*end]),
                _ => None,
            };
            let added = added.get(index).filter(|added| !added.is_empty());
            match (own, added) {
                (own, None) => own,
                (_, Some(added)) if !added.after.is_empty() => Some(&added.after),
                (Some(own), Some(_)) if !own.is_empty() => Some(own),
                (_, Some(added)) => Some(&added.before),
            }
        })
        .unwrap_or("");
    note_after(last_text, note)
}

/// Whether a plan leaves out any of the result's text. A cut that only drops a
/// part of another kind leaves nothing out that a saved text would hold.
fn omits_text(content: &[ContentPart], plan: &[Keep]) -> bool {
    content.iter().zip(plan).any(|(part, keep)| match part {
        ContentPart::Text { text } => match keep {
            Keep::Whole => false,
            Keep::Prefix(end) => *end < text.len(),
            Keep::Drop => !text.is_empty(),
        },
        _ => false,
    })
}

/// The whole text of a result as a file holds it (CONTRACT §11.3.1, "The saved
/// output"): the text parts in order with what hooks added, each on a new
/// line. A part already starts on one when the text before it ends with `\n`.
fn whole_text(content: &[ContentPart], added: &[Added]) -> String {
    let mut whole = String::new();
    for (index, part) in content.iter().enumerate() {
        let ContentPart::Text { text } = part else {
            continue;
        };
        let (before, after) = added
            .get(index)
            .map_or(("", ""), |added| (&added.before, &added.after));
        if before.is_empty() && text.is_empty() && after.is_empty() {
            continue;
        }
        if !whole.is_empty() && !whole.ends_with('\n') {
            whole.push('\n');
        }
        whole.extend([before, text, after]);
    }
    whole
}

/// What a plan leaves of a result's parts, each with the text hooks added to
/// it. A part of which nothing is kept stays only when it has added text.
fn apply_plan(
    content: Vec<ContentPart>,
    added: Vec<Added>,
    plan: Vec<Keep>,
) -> (Vec<ContentPart>, Vec<Added>) {
    content
        .into_iter()
        .zip(added.into_iter().chain(std::iter::repeat(Added::default())))
        .zip(plan)
        .filter_map(|((part, added), keep)| match (keep, part) {
            (Keep::Whole, part) => Some((part, added)),
            // An empty text block adds nothing a model reads, and some model
            // APIs refuse one.
            (Keep::Prefix(end), ContentPart::Text { mut text }) if end > 0 || !added.is_empty() => {
                text.truncate(end);
                Some((ContentPart::text(text), added))
            }
            (Keep::Drop, ContentPart::Text { .. }) if !added.is_empty() => {
                Some((ContentPart::text(""), added))
            }
            _ => None,
        })
        .unzip()
}

/// The parts as they are stored: every text part with the text hooks added.
fn merge_added(content: Vec<ContentPart>, added: Vec<Added>) -> Vec<ContentPart> {
    content
        .into_iter()
        .zip(added.into_iter().chain(std::iter::repeat(Added::default())))
        .map(|(part, added)| match part {
            ContentPart::Text { text } if !added.is_empty() => {
                ContentPart::text(added.around(&text))
            }
            part => part,
        })
        .collect()
}

/// Fit a cut and its note within a host's limit. The note's text depends on
/// the cut: its counts on what the cut leaves out, and its leading `\n` on
/// whether the kept text ends a line. The cut depends on the room held back
/// for the note. So `attempt` cuts with each room the note can need, shortest
/// first, and returns the plan, its cut and the note text it would append,
/// `\n` included. The first cut whose note text fits the room held back for
/// it is taken: less room for the note leaves more for the result, so that
/// cut keeps the most.
fn fit_note<P>(
    limit: &HostErrorLimit,
    bytes: usize,
    lines: usize,
    note: Note<'_>,
    mut attempt: impl FnMut(usize) -> (P, ResultCut, String),
) -> (P, ResultCut, String) {
    let note_units = |cut: &ResultCut| limit.unit.measure(&note(cut));
    // The shortest note has one-digit counts and the singular wording, with
    // no `\n` before it; the longest leaves out every line and byte, in the
    // plural wording, after a `\n`.
    let shortest = note_units(&ResultCut::new(1, 1));
    let longest =
        limit.unit.measure("\n") + note_units(&ResultCut::new(lines.max(2), bytes.max(2)));
    for room in shortest..longest {
        let tried = attempt(room);
        if limit.unit.measure(&tried.2) <= room {
            return tried;
        }
    }
    attempt(longest)
}

/// Cut a `tool-result/v1` reply that is over [`MAX_MODEL_VISIBLE_BYTES`] or
/// [`MAX_MODEL_VISIBLE_LINES`] (CONTRACT §11.3.1), once, at intake, before
/// the runner stores it. `None` means the reply is within both limits and is
/// left unchanged. Render only [`project`] on either path, not the reply.
///
/// The cut keeps the start of the reply. Parts are taken in order: a text part
/// is kept whole while it fits what remains of both budgets, and the first one
/// that doesn't is cut: just after the last complete line that fits, or, when
/// not even its first line fits, at the last UTF-8 character boundary within
/// the byte budget, never between a `\r` and its `\n`; it is dropped when
/// nothing of it fits. A part of an unknown type is kept whole if its
/// canonical JSON fits and is otherwise dropped whole. Every text or unknown
/// part after the cut point is dropped. Image parts stay where they are. The
/// [`cut_note`] is appended as one final text part, after a `\n` in that part
/// when the last kept text part is not empty and doesn't end with `\n`, so
/// the note starts its own line even where parts are joined without a
/// separator. Neither the note nor that `\n` counts toward the shared limits.
/// `isError`, `errorCode`, `held` and `structuredContent` are never touched,
/// so a failed result stays failed and a held reply stays pending.
pub fn cut(result: &mut ToolResult) -> Option<ResultCut> {
    cut_content(result, None)
}

/// Cut a `tool-result/v1` reply at intake for a host with its own limit for
/// failed results (CONTRACT §11.3.1). A failed reply (`isError: true`) made
/// only of text parts is cut once, as [`cut`] cuts, to whichever is smaller
/// of `limit` and the shared limits. The host's measure is the kept text
/// parts and the note part joined by `limit.joiner`, counted in `limit.unit`,
/// the note part's leading `\n` included when the cut adds one; it stays
/// within `limit.max`. The note part and the cut facts are the same as
/// [`cut`]'s, counted in lines and UTF-8 bytes of the measured reply; the
/// note and its `\n` still don't count toward the shared limits.
///
/// Any other reply keeps the shared limits and goes to [`cut`] unchanged: a
/// successful or held reply that isn't an error, and a failed reply with an
/// image or any other part that isn't text, since a host's limit was measured
/// only for failed results made only of text. So a runner can call this for
/// every reply. `None` means the reply fits every limit that applies and is
/// left unchanged. `isError`, `errorCode`, `held` and `structuredContent` are
/// never touched.
///
/// A `limit.max` shorter than the note keeps nothing of the reply but the
/// note.
pub fn cut_for_host(result: &mut ToolResult, limit: &HostErrorLimit) -> Option<ResultCut> {
    cut_for_host_limits(result, Some(limit), None)
}

/// Cut a `tool-result/v1` reply at intake for a host with its own limit for
/// failed results, for successful results, or both (CONTRACT §11.3.1). A
/// failed reply (`isError: true`) is fitted to `failed` and any other reply,
/// held replies included, to `succeeded`, each exactly as [`cut_for_host`]
/// fits a failed reply: only a reply made only of text parts, cut once to
/// whichever is smaller of the host's limit and the shared limits, with the
/// same note and cut facts. A reply with no host limit of its kind, or with an
/// image or any other part that isn't text, keeps the shared limits and goes
/// to [`cut`] unchanged, so a runner can call this for every reply. A host's
/// [`HostErrorLimit`] value describes either kind of limit; the name is kept
/// from when only failed results had one.
pub fn cut_for_host_limits(
    result: &mut ToolResult,
    failed: Option<&HostErrorLimit>,
    succeeded: Option<&HostErrorLimit>,
) -> Option<ResultCut> {
    let only_text = result
        .content
        .iter()
        .all(|part| matches!(part, ContentPart::Text { .. }));
    let limit = if result.is_error == Some(true) {
        failed
    } else {
        succeeded
    };
    match limit {
        Some(limit) if only_text => cut_content(result, Some(limit)),
        _ => cut(result),
    }
}

fn cut_content(result: &mut ToolResult, host: Option<&HostErrorLimit>) -> Option<ResultCut> {
    cut_around(result, Vec::new(), None, host, false, None).cut
}

/// What [`cut_around`] did.
struct Outcome {
    cut: Option<ResultCut>,
    /// `false` only when the added text and the note alone are over the host's
    /// limit.
    fits_host: bool,
    /// The file that the note names.
    saved: Option<SavedOutput>,
}

/// The cut of a result around the text hooks `added`, one entry per part (or
/// none at all): only the result's own text is measured against the shared
/// limits and cut, a host's limit also counts the added text, and `earlier`
/// holds what a cut before a hook call left out already, which the note and
/// the counts include. The note is a part of its own, or, for a `refusal`,
/// the end of its one text.
///
/// With `save`, a cut that leaves out text saves the whole text and names the
/// file in its note. When the result doesn't fit `host` with that longer
/// note, the file is removed again and the result is the one without `save`.
fn cut_around(
    result: &mut ToolResult,
    added: Vec<Added>,
    earlier: Option<ResultCut>,
    host: Option<&HostErrorLimit>,
    refusal: bool,
    save: Option<Save<'_>>,
) -> Outcome {
    let bytes = result::model_visible_bytes(result);
    let lines = result::model_visible_lines(result);
    let fits_host = |content: &[ContentPart]| {
        host.is_none_or(|limit| joined_units(content, limit) <= limit.max)
    };
    let content = std::mem::take(&mut result.content);
    if earlier.is_none() && within_limits(bytes, lines) {
        // Without a cut nothing is copied unless hooks added text.
        let whole = if added.iter().all(Added::is_empty) {
            Cow::Borrowed(&content)
        } else {
            Cow::Owned(merge_added(content.clone(), added.clone()))
        };
        if fits_host(&whole) {
            let whole = match whole {
                Cow::Borrowed(_) => None,
                Cow::Owned(whole) => Some(whole),
            };
            result.content = whole.unwrap_or(content);
            return Outcome {
                cut: None,
                fits_host: true,
                saved: None,
            };
        }
    }

    let joiner = match host {
        Some(limit) if !refusal => limit.unit.measure(&limit.joiner),
        _ => 0,
    };
    let unit = host.map(|limit| Unit::Host(limit.unit));
    let sizes = part_sizes(&content, &added, unit, joiner);
    let earlier = earlier.unwrap_or(ResultCut::new(0, 0));
    let cut_with = |note: Note<'_>| {
        let attempt = |budget: Budget| {
            let plan = plan_cut(&content, &sizes, budget);
            let cut = earlier.plus(plan_omits(&content, &sizes, &plan, bytes, lines));
            let note = plan_note(&content, &added, &plan, note(&cut));
            (plan, cut, note)
        };
        match host {
            Some(limit) => {
                let taken = added_units(&added, Unit::Host(limit.unit), joiner);
                let all = earlier.plus(ResultCut::new(lines, bytes));
                fit_note(
                    limit,
                    all.bytes_omitted,
                    all.lines_omitted,
                    note,
                    |note_room| {
                        let room = Room::for_host(limit, note_room + taken);
                        attempt(Budget::shared().with_room(room))
                    },
                )
            }
            None => attempt(Budget::shared()),
        }
    };
    let assemble = |content, added, plan, note: String| {
        let (content, added) = apply_plan(content, added, plan);
        let mut parts = merge_added(content, added);
        match parts.last_mut() {
            Some(ContentPart::Text { text }) if refusal => text.push_str(&note),
            _ => parts.push(ContentPart::text(note)),
        }
        parts
    };

    let (plan, cut, note) = cut_with(&cut_note);
    if let Some(save) = save.filter(|_| omits_text(&content, &plan)) {
        let whole = whole_text(&content, &added);
        if let Some(saved) = save(&whole) {
            let long_lines = saved_output::has_long_line(&whole);
            let (plan, cut, note) =
                cut_with(&|cut| cut_note_saved(cut, &saved.path, saved.until, long_lines));
            let parts = assemble(content.clone(), added.clone(), plan, note);
            if fits_host(&parts) {
                result.content = parts;
                return Outcome {
                    cut: Some(cut),
                    fits_host: true,
                    saved: Some(saved),
                };
            }
            // No note names the file. If removing it fails, the runner's next
            // cleaning still finds it.
            let _ = saved.remove();
        }
    }
    result.content = assemble(content, added, plan, note);
    Outcome {
        cut: Some(cut),
        fits_host: fits_host(&result.content),
        saved: None,
    }
}

/// Borrow just the model-facing parts of a decoded `tool-result/v1` reply,
/// cut or uncut. Keep the reply's program data and execution metadata separate.
pub fn project(reply: &ToolResult) -> &[ContentPart] {
    &reply.content
}

/// Project the same legacy payload [`cut_legacy`] and [`cut_legacy_for_host`]
/// measure. Render only this projection when there is no cut; never forward
/// the raw body. An adapter that already selects a legacy `output` string
/// first passes that string, never as a fallback for malformed `content`.
/// An adapter expecting an envelope uses [`project_legacy_envelope`] instead
/// so missing envelope fields cannot select a standalone JSON fallback.
///
/// For [`LegacyModelProjection::MissingOrMalformed`], render the runner's
/// fixed [`NO_MODEL_FACING_CONTENT`] error subject to the host's limits.
/// For [`LegacyModelProjection::AdapterMediaRequired`], use the legacy media
/// adapter before limiting the resulting text and media parts.
pub fn project_legacy(body: &Value) -> LegacyModelProjection {
    result::legacy_model_content(body).into_projection()
}

/// Project a legacy body that the adapter expects to be an envelope. Missing
/// `content` is an error even in `{}` or in an object with no reserved members.
/// Use this projection when [`cut_legacy_envelope`] returns `None`.
pub fn project_legacy_envelope(body: &Value) -> LegacyModelProjection {
    result::legacy_envelope_model_content(body).into_projection()
}

/// Cut the selected legacy payload over either shared limit. The returned
/// reply carries just the kept model parts and the note, not the original
/// envelope or execution state. Keep program data and call state separately.
///
/// `None` means no cut was produced, not that the raw body is safe to forward.
/// Use [`project_legacy`] for a fitting, malformed or adapter-media payload.
pub fn cut_legacy(body: &Value) -> Option<(ToolResult, ResultCut)> {
    cut_legacy_selection(result::legacy_model_content(body), None)
}

/// Cut the selected legacy payload using a host's limit as well as the shared
/// limits. The host limit applies to text-only payloads as in
/// [`cut_for_host_limits`]; images keep the shared limits. The cut facts count
/// decoded text, not the wrapper or its JSON escapes.
///
/// Call this with the limit for the original call outcome. As with
/// [`cut_legacy`], the returned reply carries no execution state and `None`
/// requires [`project_legacy`], never forwarding the raw body.
pub fn cut_legacy_for_host(
    body: &Value,
    limit: &HostErrorLimit,
) -> Option<(ToolResult, ResultCut)> {
    cut_legacy_selection(result::legacy_model_content(body), Some(limit))
}

/// Cut an explicitly expected legacy envelope, with the host's additional
/// text-only limit when supplied. If there is no cut, use
/// [`project_legacy_envelope`] even if the body looks like standalone JSON.
pub fn cut_legacy_envelope(
    body: &Value,
    host: Option<&HostErrorLimit>,
) -> Option<(ToolResult, ResultCut)> {
    cut_legacy_selection(result::legacy_envelope_model_content(body), host)
}

fn cut_legacy_selection(
    selected: result::LegacyModelContent<'_>,
    host: Option<&HostErrorLimit>,
) -> Option<(ToolResult, ResultCut)> {
    if let Some(text_parts) = selected.text_parts() {
        // Check the borrowed text before copying any part. A standalone JSON
        // value is rendered at most once, even when the host limit applies.
        let text_parts: Vec<_> = text_parts.collect();
        let bytes = text_parts.iter().map(|text| text.len()).sum();
        let lines = text_parts.iter().map(|text| result::text_lines(text)).sum();
        let fits_host = host.is_none_or(|limit| {
            let units: usize = text_parts.iter().map(|text| limit.unit.measure(text)).sum();
            units + text_parts.len().saturating_sub(1) * limit.unit.measure(&limit.joiner)
                <= limit.max
        });
        if within_limits(bytes, lines) && fits_host {
            return None;
        }
        let mut reply = ToolResult::new(text_parts.into_iter().map(ContentPart::text).collect());
        let cut = cut_content(&mut reply, host)?;
        return Some((reply, cut));
    }

    if within_limits(selected.bytes(), selected.lines()) {
        return None;
    }
    let LegacyModelProjection::Parts(parts) = selected.into_projection() else {
        // The adapter must capture dimensionless media and limit all the
        // resulting parts together. A typed cut cannot preserve that media.
        return None;
    };
    let mut reply = ToolResult::new(parts);
    let cut = cut(&mut reply)?;
    Some((reply, cut))
}

/// Cut a refusal's `message` over either limit, keeping the refusal and its
/// code. A message is one text, so the [`cut_note`] follows the kept text on
/// its own line: a `\n` is added first unless the kept text is empty or
/// already ends with `\n`. Neither the note nor that `\n` counts toward the
/// shared limits. `None` means the message is within both limits and is
/// unchanged.
pub fn cut_refusal(message: &mut String) -> Option<ResultCut> {
    let (bytes, lines) = (message.len(), result::text_lines(message));
    if within_limits(bytes, lines) {
        return None;
    }
    let keep = text_keep(message, &Budget::shared(), 0);
    let cut = refusal_omits(message, keep, bytes, lines);
    Some(finish_refusal(message, keep, cut))
}

/// Cut a refusal's `message` at intake for a host with its own limit for
/// failed results (CONTRACT §11.3.1). A refusal is always a failed result, so
/// the message is cut once, as [`cut_refusal`] cuts, to whichever is smaller
/// of `limit` and the shared limits. The host's measure is the final message,
/// the [`cut_note`] and the `\n` before it included, counted in `limit.unit`;
/// it stays within `limit.max`. `None` means the message fits every limit
/// and is unchanged.
pub fn cut_refusal_for_host(message: &mut String, limit: &HostErrorLimit) -> Option<ResultCut> {
    if within_limits(message.len(), result::text_lines(message))
        && limit.unit.measure(message) <= limit.max
    {
        return None;
    }
    Some(cut_refusal_to_host(message, limit))
}

/// The fixed message [`cut_refusal_for_host_rendered`] stores, followed by
/// the note on its own line, when no cut of a refusal's message fits the
/// host's limit once rendered (CONTRACT §11.3.1).
pub const REFUSAL_TOO_LONG: &str = "The tool's error message was too long to show.";

/// Keep the same probe budget after the whole-message check when the envelope
/// leaves no room for even the shortest possible note.
const RENDERED_REFUSAL_ATTEMPTS: usize = 4;

/// Cut a refusal's `message` at intake for a host with its own limit for
/// failed results, when the runner hands the refusal to the host rendered
/// (CONTRACT §11.3.1): `render` turns a message into the text the host
/// receives, for example a JSON object holding the refusal's code and the
/// message, which escaping and the object around it make longer than the
/// message. The host's limit applies to that rendered text, counted in
/// `limit.unit`; the shared limits apply to the message itself, as for
/// [`cut_refusal_for_host`]. `None` means the rendered message fits
/// `limit.max` and the message fits the shared limits; it is unchanged.
///
/// See [`cut_refusal_for_host_rendered_checked`] for the cut and fallback
/// rules. Use that function when the host limit must also be checked for
/// the fixed fallback. The refusal's code is the caller's and never changes.
pub fn cut_refusal_for_host_rendered(
    message: &mut String,
    limit: &HostErrorLimit,
    render: impl Fn(&str) -> String,
) -> Option<ResultCut> {
    cut_refusal_for_host_rendered_checked(message, limit, render).0
}

/// Cut a refusal as [`cut_refusal_for_host_rendered`] does and also report
/// whether the final stored message fits `limit.max` once rendered.
///
/// For plain text and deterministic compact JSON with the message in a string
/// field, the cut keeps the longest fitting whole-line prefix, or, if none
/// fits, the longest fitting character prefix. It never splits UTF-8 or a
/// CRLF pair. The shared limits apply to the prefix; the host limit counts the
/// exact rendered candidate, including the note and its line break.
///
/// If neither a prefix with its note nor the note alone fits, the message
/// becomes [`REFUSAL_TOO_LONG`] followed by a newline and the note counting
/// every original line and byte.
/// If the rendered fallback is over the limit, the boolean is `false`. The
/// caller must not send that rendering to the host and may render again
/// without optional detail. This function only changes the message.
pub fn cut_refusal_for_host_rendered_checked(
    message: &mut String,
    limit: &HostErrorLimit,
    render: impl Fn(&str) -> String,
) -> (Option<ResultCut>, bool) {
    let all = ResultCut::new(result::text_lines(message), message.len());
    let rendered = |text: &str| limit.unit.measure(&render(text));
    if within_limits(all.bytes_omitted, all.lines_omitted) && rendered(message) <= limit.max {
        return (None, true);
    }

    let note = cut_note(&all);
    let fallback = || format!("{REFUSAL_TOO_LONG}\n{note}");
    let shortest_note = cut_note(&ResultCut::new(1, 1)).len();
    if rendered("").saturating_add(shortest_note) > limit.max {
        // Even a minimal note exceeds the available room. Use the remaining
        // probes on the small fallback, not on prefixes that cannot fit.
        let fallback = fallback();
        let fits = (1..RENDERED_REFUSAL_ATTEMPTS).any(|_| rendered(&fallback) <= limit.max);
        *message = fallback;
        return (Some(all), fits);
    }

    if let Some((keep, cut)) = rendered_refusal_prefix(message, all, |kept, cut| {
        rendered(&[kept, &note_after(kept, cut_note(cut))].concat()) <= limit.max
    }) {
        return (Some(finish_refusal(message, keep, cut)), true);
    }
    if rendered(&note) <= limit.max {
        *message = note;
        return (Some(all), true);
    }
    *message = fallback();
    (Some(all), rendered(message) <= limit.max)
}

/// The longest prefix of `message` that is within the shared limits and for
/// which `rendered_fits`, given the prefix and what the cut then leaves out,
/// accepts the rendered text. `all` counts everything as left out.
fn rendered_refusal_prefix(
    message: &str,
    all: ResultCut,
    rendered_fits: impl Fn(&str, &ResultCut) -> bool,
) -> Option<(usize, ResultCut)> {
    // The full message has already failed one of the limits. Cap the
    // candidate scan before collecting any prefix boundaries.
    let end =
        message.floor_char_boundary(MAX_MODEL_VISIBLE_BYTES.min(message.len().saturating_sub(1)));
    let bounded = &message[..end];
    let fits = |keep: usize, cut: &ResultCut| rendered_fits(&message[..keep], cut);

    let mut prefixes: Vec<_> = bounded
        .match_indices('\n')
        .take(MAX_MODEL_VISIBLE_LINES)
        .enumerate()
        .map(|(index, (at, _))| (at + 1, index + 1))
        .collect();
    if let Some(prefix) = longest_rendered_refusal_prefix(&prefixes, all, fits) {
        return Some(prefix);
    }

    let partial = if prefixes.len() == MAX_MODEL_VISIBLE_LINES {
        &bounded[..prefixes[MAX_MODEL_VISIBLE_LINES - 1].0]
    } else {
        bounded
    };
    prefixes.clear();
    let mut line = 1;
    for (at, ch) in partial.char_indices() {
        let end = at + ch.len_utf8();
        if ch == '\n' {
            line += 1;
        } else if ch != '\r' || message.as_bytes().get(end) != Some(&b'\n') {
            prefixes.push((end, line));
        }
    }
    longest_rendered_refusal_prefix(&prefixes, all, fits)
}

/// Each search uses either whole lines or partial lines, so its candidates
/// agree on whether a newline is added before the note.
fn longest_rendered_refusal_prefix(
    prefixes: &[(usize, usize)],
    all: ResultCut,
    fits: impl Fn(usize, &ResultCut) -> bool,
) -> Option<(usize, ResultCut)> {
    let candidate = |index: usize| {
        let (bytes, lines) = prefixes[index];
        (
            bytes,
            ResultCut::new(all.lines_omitted - lines, all.bytes_omitted - bytes),
        )
    };
    let (mut low, mut high) = (0, prefixes.len());
    while low < high {
        let mid = low + (high - low) / 2;
        let (keep, cut) = candidate(mid);
        if fits(keep, &cut) {
            low = mid + 1;
        } else {
            high = mid;
        }
    }

    if low < prefixes.len() {
        // The candidate at `low` failed. Each further boundary adds at least
        // one rendered unit in plain text and compact JSON. Only a shorter
        // ASCII note can recover those units: its counts can lose digits, or
        // switch to singular wording. Bound the edge checks by the maximum
        // possible shrink, even if a line count of zero widens the note again.
        let (_, failed) = candidate(low);
        let (_, last) = candidate(prefixes.len() - 1);
        let min_lines = if last.lines_omitted == 0 && failed.lines_omitted > 0 {
            1
        } else {
            last.lines_omitted
        };
        let min_width = cut_note(&ResultCut::new(min_lines, last.bytes_omitted)).len();
        let width = cut_note(&failed).len();
        let edge = (low + (width - min_width)).min(prefixes.len());
        for index in (low + 1..edge).rev() {
            let (keep, cut) = candidate(index);
            if cut_note(&cut).len() + (index - low) < width && fits(keep, &cut) {
                return Some((keep, cut));
            }
        }
    }
    low.checked_sub(1).map(candidate)
}

/// Cut `message` to whichever is smaller of `limit` and the shared limits,
/// the note and the `\n` before it counted toward `limit`, whether or not it
/// already fits.
fn cut_refusal_to_host(message: &mut String, limit: &HostErrorLimit) -> ResultCut {
    let (bytes, lines) = (message.len(), result::text_lines(message));
    let (keep, cut, _) = fit_note(limit, bytes, lines, &cut_note, |note_room| {
        let budget = Budget::shared().with_room(Room::for_host(limit, note_room));
        let keep = text_keep(message, &budget, 0);
        let cut = refusal_omits(message, keep, bytes, lines);
        (keep, cut, note_after(&message[..keep], cut_note(&cut)))
    });
    finish_refusal(message, keep, cut)
}

fn refusal_omits(message: &str, keep: usize, bytes: usize, lines: usize) -> ResultCut {
    ResultCut::new(lines - result::text_lines(&message[..keep]), bytes - keep)
}

fn finish_refusal(message: &mut String, keep: usize, cut: ResultCut) -> ResultCut {
    message.truncate(keep);
    let note = note_after(message, cut_note(&cut));
    message.push_str(&note);
    cut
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

    /// The note part after kept text that doesn't end a line: the note on a
    /// line of its own.
    fn note_line(lines: usize, bytes: usize) -> ContentPart {
        text(format!("\n{}", cut_note(&ResultCut::new(lines, bytes))))
    }

    /// Cut a one-text reply and return what it kept and what it reported.
    fn cut_one(body: String) -> (Vec<ContentPart>, Option<ResultCut>) {
        let mut reply = ToolResult::new(vec![text(body)]);
        let cut = cut(&mut reply);
        (reply.content, cut)
    }

    fn model_payload_vectors() -> Value {
        serde_json::from_str(include_str!(
            "../test-vectors/llm-runner-v1/tool-result-model-payload.json"
        ))
        .unwrap()
    }

    fn legacy_envelope(text: &str, program: Option<&Value>, failed: bool) -> Value {
        let mut body = json!({
            "content": [{"type": "text", "text": text}],
            "isError": failed,
        });
        if let Some(program) = program {
            body["structuredContent"] = program.clone();
        }
        if failed {
            body["errorCode"] = json!("tool_failed");
        }
        body
    }

    fn legacy_model_output(
        body: &Value,
        limit: Option<&HostErrorLimit>,
    ) -> (Vec<ContentPart>, Option<ResultCut>) {
        let cut = match limit {
            Some(limit) => cut_legacy_for_host(body, limit),
            None => cut_legacy(body),
        };
        match cut {
            Some((reply, cut)) => {
                assert_eq!(reply.structured_content, None);
                (reply.content, Some(cut))
            }
            None => match project_legacy(body) {
                LegacyModelProjection::Parts(parts) => (parts, None),
                other => panic!("expected model parts, got {other:?}"),
            },
        }
    }

    #[test]
    fn model_payload_excludes_program_data_on_typed_and_legacy_success_and_failure() {
        let vectors = model_payload_vectors();
        let visible = vectors["short_text"].as_str().unwrap();
        assert_eq!(visible.len(), 11);
        let marker = vectors["marker"].as_str().unwrap();
        let long =
            marker.repeat(3_000)[..vectors["program_bytes"].as_u64().unwrap() as usize].to_owned();
        assert_eq!(long.len(), 60 * 1024);
        let small = json!({"rows": [marker]});
        let large = json!({"rows": [long]});
        let changed = json!({"different": {"rows": [marker, 2, null]}});
        let expected = vec![text(visible)];

        for program in [None, Some(&small), Some(&large), Some(&changed)] {
            for failed in [false, true] {
                let body = legacy_envelope(visible, program, failed);
                let original = body.clone();
                let mut typed: ToolResult = serde_json::from_value(body.clone()).unwrap();
                assert_eq!(result::model_visible_bytes(&typed), 11);
                assert_eq!(result::legacy_model_visible_bytes(&body), 11);
                assert_eq!(legacy_size_error(&body), None);

                let utf8 = byte_host();
                let (failure_limit, success_limit) = (Some(&CLAUDE_CODE), Some(&utf8));
                let limit = if failed { failure_limit } else { success_limit };
                assert_eq!(
                    cut_for_host_limits(&mut typed, failure_limit, success_limit),
                    None
                );
                assert_eq!(typed.is_error, Some(failed));
                assert_eq!(typed.error_code.as_deref(), failed.then_some("tool_failed"));
                assert_eq!(
                    typed.structured_content.as_ref(),
                    program.and_then(Value::as_object)
                );
                let (legacy, cut) = legacy_model_output(&body, limit);
                assert_eq!(cut, None);
                assert_eq!(project(&typed), expected);
                assert_eq!(legacy, expected);
                assert!(!serde_json::to_string(project(&typed))
                    .unwrap()
                    .contains(marker));
                assert!(!serde_json::to_string(&legacy).unwrap().contains(marker));
                assert_eq!(body, original);
            }
        }

        // The same marker explicitly returned in `content` must be observable.
        let body = legacy_envelope(marker, Some(&large), false);
        assert_eq!(legacy_model_output(&body, None).0, [text(marker)]);
    }

    #[test]
    fn model_payload_cuts_only_decoded_provider_text_at_shared_boundaries() {
        let vectors = model_payload_vectors();
        let marker = vectors["marker"].as_str().unwrap();
        let program = json!({"private": marker.repeat(2_000)});
        for case in vectors["boundaries"].as_array().unwrap() {
            let unit = case["unit"].as_str().unwrap();
            let model_text = unit.repeat(case["repeat"].as_u64().unwrap() as usize);
            let expected_cut: Option<ResultCut> =
                serde_json::from_value(case["omitted"].clone()).unwrap();
            let kept = unit.repeat(case["kept"].as_u64().unwrap() as usize);
            let mut expected = vec![text(&kept)];
            if let Some(omitted) = expected_cut {
                expected.push(text(note_after(&kept, cut_note(&omitted))));
            }
            for program in [None, Some(&program)] {
                let body = legacy_envelope(&model_text, program, false);
                let mut typed: ToolResult = serde_json::from_value(body.clone()).unwrap();
                assert_eq!(cut(&mut typed), expected_cut);
                assert_eq!(project(&typed), expected);
                assert_eq!(
                    typed.structured_content.as_ref(),
                    program.and_then(Value::as_object)
                );
                assert_eq!(
                    legacy_model_output(&body, None),
                    (expected.clone(), expected_cut)
                );
                assert_eq!(body.get("structuredContent"), program);
            }
        }
    }

    #[test]
    fn model_payload_cuts_legacy_and_typed_text_to_the_outcomes_host_limit() {
        let failure = HostErrorLimit::new(HostUnit::Utf16CodeUnits, 100, "\n");
        let success = HostErrorLimit::new(HostUnit::Utf8Bytes, 120, "\n");
        let visible = "é".repeat(130);
        let program = json!({"private": "p".repeat(60 * 1024)});
        for (failed, limit, kept, omitted_bytes) in
            [(true, &failure, 29, 202), (false, &success, 24, 212)]
        {
            let expected = vec![text("é".repeat(kept)), note_line(0, omitted_bytes)];
            for program in [None, Some(&program)] {
                let body = legacy_envelope(&visible, program, failed);
                let mut typed: ToolResult = serde_json::from_value(body.clone()).unwrap();
                let cut = cut_for_host_limits(&mut typed, Some(&failure), Some(&success));
                let (legacy, legacy_cut) = legacy_model_output(&body, Some(limit));
                assert_eq!(cut, Some(ResultCut::new(0, omitted_bytes)));
                assert_eq!(legacy_cut, cut);
                assert_eq!(project(&typed), expected);
                assert_eq!(legacy, expected);
                assert_eq!(
                    limit.unit.measure(&host_text(&typed)),
                    limit.max - usize::from(!failed)
                );
                assert_eq!(typed.is_error, Some(failed));
                assert_eq!(typed.error_code.as_deref(), failed.then_some("tool_failed"));
                assert_eq!(
                    typed.structured_content.as_ref(),
                    program.and_then(Value::as_object)
                );
            }
        }
    }

    #[test]
    fn model_payload_legacy_projection_preserves_empty_and_media_and_rejects_bad_payloads() {
        assert_eq!(
            NO_MODEL_FACING_CONTENT,
            "Tool returned no model-facing content."
        );
        let vectors = model_payload_vectors();
        for case in vectors["legacy"].as_array().unwrap() {
            let body = &case["body"];
            let expected = match case["status"].as_str() {
                Some("missing_or_malformed") => LegacyModelProjection::MissingOrMalformed,
                Some("adapter_media_required") => LegacyModelProjection::AdapterMediaRequired,
                None => LegacyModelProjection::Parts(
                    serde_json::from_value(case["parts"].clone()).unwrap(),
                ),
                _ => panic!("unknown projection status in {}", case["name"]),
            };
            assert_eq!(project_legacy(body), expected, "{}", case["name"]);
            assert_eq!(cut_legacy(body), None, "{}", case["name"]);
            assert_eq!(
                cut_legacy_for_host(body, &CLAUDE_CODE),
                None,
                "{}",
                case["name"]
            );
        }

        let mut mixed = legacy_envelope(&"x".repeat(65_537), None, false);
        mixed["content"]
            .as_array_mut()
            .unwrap()
            .push(json!({"type": "image", "mimeType": "image/png", "data": "AA=="}));
        assert_eq!(
            project_legacy(&mixed),
            LegacyModelProjection::AdapterMediaRequired
        );
        assert_eq!(legacy_size_error(&mixed), Some(SizeError::new(65_537)));
    }

    #[test]
    fn model_payload_uses_held_content_and_the_late_result_payload_only() {
        use cortexkit_role_tool_provider::late_results::LateEntry;

        let held = result::HeldReply::new("running").with_detail(
            json!({"continuation": "never model text"})
                .as_object()
                .unwrap()
                .clone(),
        );
        let program = json!({"rows": ["private".repeat(10_000)]});
        let mut interim: ToolResult =
            serde_json::from_value(legacy_envelope("working", Some(&program), false)).unwrap();
        interim.held = Some(held.clone());
        assert_eq!(cut(&mut interim), None);
        assert_eq!(project(&interim), [text("working")]);
        assert_eq!(interim.held.as_ref(), Some(&held));
        assert_eq!(interim.structured_content.as_ref(), program.as_object());

        let payload = legacy_envelope(&"done\n".repeat(2_001), Some(&program), true);
        let entry = LateEntry::new("result", "owner", "scope", 1, "provider", "key", "evt", 2)
            .with_result(payload);
        let payload = entry.result.as_ref().unwrap();
        let expected = vec![text("done\n".repeat(2_000)), note(1, 5)];
        let mut typed: ToolResult = serde_json::from_value(payload.clone()).unwrap();
        assert_eq!(cut(&mut typed), Some(ResultCut::new(1, 5)));
        assert_eq!(project(&typed), expected);
        assert_eq!(typed.error_code.as_deref(), Some("tool_failed"));
        assert_eq!(typed.structured_content.as_ref(), program.as_object());
        assert_eq!(
            legacy_model_output(payload, None),
            (expected, Some(ResultCut::new(1, 5)))
        );
        assert_eq!(payload.get("structuredContent"), Some(&program));
    }

    #[test]
    fn model_payload_envelope_only_path_never_forwards_missing_content() {
        let vectors = model_payload_vectors();
        for body in vectors["envelope_only_invalid"].as_array().unwrap() {
            assert_eq!(
                project_legacy_envelope(body),
                LegacyModelProjection::MissingOrMalformed
            );
            assert_eq!(cut_legacy_envelope(body, Some(&CLAUDE_CODE)), None);
        }
        assert_eq!(
            project_legacy(&json!({})),
            LegacyModelProjection::Parts(vec![text("{}")])
        );

        let standalone = json!({"rows": "x".repeat(60 * 1024)});
        assert!(cut_legacy(&standalone).is_some());
        assert_eq!(cut_legacy_envelope(&standalone, None), None);
        assert_eq!(
            project_legacy_envelope(&standalone),
            LegacyModelProjection::MissingOrMalformed
        );

        let body = legacy_envelope(&"x".repeat(51_201), Some(&standalone), true);
        let (reply, omitted) = cut_legacy_envelope(&body, None).unwrap();
        assert_eq!(omitted, ResultCut::new(0, 1));
        assert_eq!(project(&reply), [text("x".repeat(51_200)), note_line(0, 1)]);
        assert_eq!(project_legacy_envelope(&body), project_legacy(&body));
    }

    #[test]
    fn tool_result_limit_is_inclusive_and_discards_whole_output() {
        let mut result = ToolResult::new(vec![ContentPart::text("é".repeat(32_768))]);
        assert_eq!(typed_size_error(&result), None);
        assert!(!enforce(&mut result));
        result.content.push(ContentPart::text("!"));
        let error = typed_size_error(&result).unwrap();
        assert_eq!(error.reason, "tool_result_too_large");
        assert_eq!(error.bytes, 65_537);
        assert_eq!(error.limit, 65_536);
        assert!(enforce(&mut result));
        assert_eq!(result.content, vec![ContentPart::text(OUTPUT_DISCARDED)]);
        assert_eq!(result.is_error, Some(true));
        assert_eq!(result.structured_content, None);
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
    fn deprecated_typed_discard_preserves_program_data() {
        for held in [None, Some(result::HeldReply::new("running"))] {
            for program in [
                None,
                Some(json!({"rows": [1, 2]}).as_object().unwrap().clone()),
            ] {
                let mut reply = ToolResult::new(vec![text("x".repeat(65_537))]);
                reply.held = held.clone();
                reply.structured_content = program.clone();
                assert_eq!(typed_size_error(&reply), Some(SizeError::new(65_537)));
                assert!(enforce(&mut reply));
                assert_eq!(reply.structured_content, program);
                assert_eq!(reply.held, held);
            }
        }
    }

    #[test]
    fn the_note_has_exact_bytes() {
        assert_eq!(
            cut_note(&ResultCut::new(0, 1)),
            "[The runner cut this result: 0 more lines (1 byte) were left out.]"
        );
        assert_eq!(
            cut_note(&ResultCut::new(1, 1)),
            "[The runner cut this result: 1 more line (1 byte) was left out.]"
        );
        assert_eq!(
            cut_note(&ResultCut::new(3, 0)),
            "[The runner cut this result: 3 more lines (0 bytes) were left out.]"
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
        assert_eq!(kept, vec![text("a".repeat(51_200)), note_line(0, 1)]);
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
        assert_eq!(kept, vec![text("€".repeat(17_066)), note_line(0, 3)]);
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
                note_line(2, large_bytes + 3)
            ]
        );
    }

    #[test]
    fn image_parts_stay_in_place_after_the_cut_point() {
        let mut reply =
            ToolResult::new(vec![image(), text("a".repeat(51_201)), image(), text("b")]);
        assert_eq!(cut(&mut reply), Some(ResultCut::new(1, 2)));
        // The note starts its own line after the last kept text part, even
        // with an image between them.
        assert_eq!(
            reply.content,
            vec![image(), text("a".repeat(51_200)), image(), note_line(1, 2)]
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
                note_line(0, 8)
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

    const CLAUDE_CODE: HostErrorLimit = CLAUDE_CODE_TEXT_ERROR_LIMIT;

    fn failed(parts: Vec<ContentPart>) -> ToolResult {
        ToolResult::new(parts).with_error("tool_failed")
    }

    /// The text Claude Code measures: the text parts joined by one `\n`.
    fn host_text(reply: &ToolResult) -> String {
        reply
            .content
            .iter()
            .filter_map(|part| match part {
                ContentPart::Text { text } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn utf16_len(text: &str) -> usize {
        text.encode_utf16().count()
    }

    /// Cut a failed reply for Claude Code, check that what Claude Code then
    /// measures is within its limit, and return the reply and the cut.
    fn host_cut(parts: Vec<ContentPart>) -> (ToolResult, Option<ResultCut>) {
        let mut reply = failed(parts);
        let cut = cut_for_host(&mut reply, &CLAUDE_CODE);
        assert!(utf16_len(&host_text(&reply)) <= 11_024);
        (reply, cut)
    }

    #[test]
    fn claude_code_limit_is_measured_in_claude_code_units() {
        assert_eq!(CLAUDE_CODE.unit, HostUnit::Utf16CodeUnits);
        assert_eq!(CLAUDE_CODE.max, 11_024);
        assert_eq!(CLAUDE_CODE.joiner, "\n");
        assert_eq!(
            HostErrorLimit::new(HostUnit::Utf16CodeUnits, 11_024, "\n"),
            CLAUDE_CODE
        );
        assert_eq!(HostUnit::Utf16CodeUnits.measure("a中😀"), 4);
    }

    #[test]
    fn a_failed_result_at_the_host_limit_stays_and_one_unit_over_is_cut() {
        // "中" is three UTF-8 bytes but one UTF-16 unit.
        for body in ["x".repeat(11_023), "x".repeat(11_024), "中".repeat(11_024)] {
            let (reply, cut) = host_cut(vec![text(body.clone())]);
            assert_eq!(cut, None);
            assert_eq!(reply, failed(vec![text(body.clone())]));
            assert_eq!(utf16_len(&host_text(&reply)), utf16_len(&body));
        }
        // The kept text, the joining `\n`, the note part's own `\n` and the
        // 68-unit note "... 0 more lines (71 bytes) were left out.]" fill the
        // limit exactly; one more kept character would not fit.
        let (reply, cut) = host_cut(vec![text("x".repeat(11_025))]);
        assert_eq!(cut, Some(ResultCut::new(0, 71)));
        assert_eq!(
            reply.content,
            vec![text("x".repeat(10_954)), note_line(0, 71)]
        );
        assert_eq!(utf16_len(&host_text(&reply)), 11_024);
    }

    #[test]
    fn a_failed_result_is_cut_at_the_end_of_the_last_line_that_fits() {
        // 111 lines of 100 units. With 109 lines the note is 69 units and the
        // total 10,970; with 110 lines it would be 11,068.
        let line = format!("{}\n", "e".repeat(99));
        let (reply, cut) = host_cut(vec![text(line.repeat(111))]);
        assert_eq!(cut, Some(ResultCut::new(2, 200)));
        assert_eq!(reply.content, vec![text(line.repeat(109)), note(2, 200)]);
        assert_eq!(utf16_len(&host_text(&reply)), 10_970);

        // The joiner before the note part counts even after a kept line end:
        // the first line (10,957 units) with the joining `\n` and the 67-unit
        // note would be 11,025, so the line is cut within instead, where the
        // note needs its own `\n` too.
        let body = format!("{}\n{}", "x".repeat(10_956), "y".repeat(200));
        let (reply, cut) = host_cut(vec![text(body)]);
        assert_eq!(cut, Some(ResultCut::new(1, 202)));
        assert_eq!(
            reply.content,
            vec![text("x".repeat(10_955)), note_line(1, 202)]
        );
        assert_eq!(utf16_len(&host_text(&reply)), 11_024);
    }

    #[test]
    fn the_hosts_joiner_between_text_parts_counts() {
        // 5,000 + 6,023 units of text, plus one joining `\n`, is exactly the
        // limit.
        let (reply, cut) = host_cut(vec![text("a".repeat(5_000)), text("b".repeat(6_023))]);
        assert_eq!(cut, None);
        assert_eq!(utf16_len(&host_text(&reply)), 11_024);

        // 5,000 + 6,024 units of text alone are 11,024, but joined they are
        // one over, so the second part is cut.
        let (reply, cut) = host_cut(vec![text("a".repeat(5_000)), text("b".repeat(6_024))]);
        assert_eq!(cut, Some(ResultCut::new(0, 71)));
        assert_eq!(
            reply.content,
            vec![
                text("a".repeat(5_000)),
                text("b".repeat(5_953)),
                note_line(0, 71)
            ]
        );
        assert_eq!(utf16_len(&host_text(&reply)), 11_024);

        // A text part after the cut point is dropped and its line counted.
        let (reply, cut) = host_cut(vec![
            text("a".repeat(5_000)),
            text("b".repeat(6_024)),
            text("c"),
        ]);
        assert_eq!(cut, Some(ResultCut::new(1, 70)));
        assert_eq!(
            reply.content,
            vec![
                text("a".repeat(5_000)),
                text("b".repeat(5_955)),
                note_line(1, 70)
            ]
        );
        assert_eq!(utf16_len(&host_text(&reply)), 11_024);
    }

    #[test]
    fn a_failed_result_with_a_part_other_than_text_keeps_the_shared_limits() {
        // The host's limit was measured only for failed results made only of
        // text, so these are left to the shared cut.
        for parts in [
            vec![image(), text("x".repeat(20_000))],
            vec![
                text("x".repeat(20_000)),
                ContentPart::Unknown(json!({"type": "blob"})),
            ],
        ] {
            let mut reply = failed(parts);
            let before = reply.clone();
            assert_eq!(cut_for_host(&mut reply, &CLAUDE_CODE), None);
            assert_eq!(reply, before);
        }
        let mut reply = failed(vec![text("x".repeat(51_201)), image()]);
        assert_eq!(
            cut_for_host(&mut reply, &CLAUDE_CODE),
            Some(ResultCut::new(0, 1))
        );
        assert_eq!(
            reply.content,
            vec![text("x".repeat(51_200)), image(), note_line(0, 1)]
        );
    }

    #[test]
    fn a_character_outside_the_bmp_is_never_split_at_the_host_limit() {
        // Each emoji is two UTF-16 units (a surrogate pair) and four bytes.
        // 10,953 units are left for the kept text: after "xx", 5,475 emoji
        // fill 10,952, and the last unit would be half an emoji.
        let (reply, cut) = host_cut(vec![text(format!("xx{}", "😀".repeat(5_600)))]);
        assert_eq!(cut, Some(ResultCut::new(0, 4 * 125)));
        assert_eq!(
            reply.content,
            vec![text(format!("xx{}", "😀".repeat(5_475))), note_line(0, 500)]
        );
        assert_eq!(utf16_len(&host_text(&reply)), 11_023);
    }

    #[test]
    fn a_crlf_pair_is_never_split_at_the_host_limit() {
        // The whole first line doesn't fit. Its `\r` is never kept without
        // its `\n`: the cut ends before it, and the note starts its own line.
        let body = format!("{}\r\n{}", "x".repeat(10_955), "y".repeat(200));
        let (reply, cut) = host_cut(vec![text(body)]);
        assert_eq!(cut, Some(ResultCut::new(1, 202)));
        assert_eq!(
            reply.content,
            vec![text("x".repeat(10_955)), note_line(1, 202)]
        );
        assert_eq!(utf16_len(&host_text(&reply)), 11_024);
    }

    #[test]
    fn the_notes_own_length_is_part_of_the_fit() {
        // Leaving out 99 bytes takes a 68-unit note and keeps 10,954 units;
        // one byte more and keeping 10,954 would leave out 100 bytes, whose
        // 69-unit note no longer fits, so 10,953 are kept.
        let (reply, cut) = host_cut(vec![text("x".repeat(11_053))]);
        assert_eq!(cut, Some(ResultCut::new(0, 99)));
        assert_eq!(reply.content[0], text("x".repeat(10_954)));
        assert_eq!(utf16_len(&host_text(&reply)), 11_024);

        let (reply, cut) = host_cut(vec![text("x".repeat(11_054))]);
        assert_eq!(cut, Some(ResultCut::new(0, 101)));
        assert_eq!(reply.content[0], text("x".repeat(10_953)));
        assert_eq!(utf16_len(&host_text(&reply)), 11_024);
    }

    #[test]
    fn a_failed_result_over_both_budgets_is_cut_once_to_the_smaller() {
        // Over the shared byte limit; the host's limit is the smaller budget.
        let (reply, cut) = host_cut(vec![text("x".repeat(60_000))]);
        assert_eq!(cut, Some(ResultCut::new(0, 49_049)));
        assert_eq!(
            reply.content,
            vec![text("x".repeat(10_951)), note_line(0, 49_049)]
        );
        assert_eq!(utf16_len(&host_text(&reply)), 11_024);

        // Over the shared line limit, which is the smaller budget here: the
        // cut is the shared cut.
        let (reply, cut) = host_cut(vec![text("a\n".repeat(3_000))]);
        let mut shared = failed(vec![text("a\n".repeat(3_000))]);
        assert_eq!(cut, self::cut(&mut shared));
        assert_eq!(cut, Some(ResultCut::new(1_000, 2_000)));
        assert_eq!(reply, shared);
        assert_eq!(utf16_len(&host_text(&reply)), 4_000 + 1 + 73);
    }

    #[test]
    fn a_successful_result_keeps_the_shared_limits() {
        for is_error in [None, Some(false)] {
            let mut reply = ToolResult::new(vec![text("x".repeat(20_000))]);
            reply.is_error = is_error;
            let before = reply.clone();
            assert_eq!(cut_for_host(&mut reply, &CLAUDE_CODE), None);
            assert_eq!(reply, before);
        }
        let mut reply = ToolResult::new(vec![text("x".repeat(51_201))]);
        assert_eq!(
            cut_for_host(&mut reply, &CLAUDE_CODE),
            Some(ResultCut::new(0, 1))
        );
        assert_eq!(
            reply.content,
            vec![text("x".repeat(51_200)), note_line(0, 1)]
        );
    }

    #[test]
    fn the_host_cut_keeps_the_error_its_code_held_and_structured_content() {
        let structured = json!({"rows": 3}).as_object().unwrap().clone();
        let mut reply = failed(vec![text("x".repeat(11_025))])
            .with_held(result::HeldReply::new("running"))
            .with_structured_content(structured.clone());
        assert!(cut_for_host(&mut reply, &CLAUDE_CODE).is_some());
        assert_eq!(reply.is_error, Some(true));
        assert_eq!(reply.error_code.as_deref(), Some("tool_failed"));
        assert_eq!(reply.held, Some(result::HeldReply::new("running")));
        assert_eq!(reply.structured_content, Some(structured));
    }

    #[test]
    fn a_refusal_is_cut_to_the_host_limit() {
        let mut within = "中".repeat(11_024);
        assert_eq!(cut_refusal_for_host(&mut within, &CLAUDE_CODE), None);
        assert_eq!(within, "中".repeat(11_024));

        let mut long_line = "x".repeat(11_025);
        assert_eq!(
            cut_refusal_for_host(&mut long_line, &CLAUDE_CODE),
            Some(ResultCut::new(0, 70))
        );
        assert_eq!(
            long_line,
            format!(
                "{}\n{}",
                "x".repeat(10_955),
                cut_note(&ResultCut::new(0, 70))
            )
        );
        assert_eq!(utf16_len(&long_line), 11_024);

        // A message adds no `\n` before the note when its kept text ends with
        // one, so this whole first line still fits with the 67-unit note.
        let mut lines = format!("{}\n{}", "x".repeat(10_956), "y".repeat(200));
        assert_eq!(
            cut_refusal_for_host(&mut lines, &CLAUDE_CODE),
            Some(ResultCut::new(1, 200))
        );
        assert_eq!(
            lines,
            format!(
                "{}\n{}",
                "x".repeat(10_956),
                cut_note(&ResultCut::new(1, 200))
            )
        );
        assert_eq!(utf16_len(&lines), 11_024);

        // Over the shared limits too, cut once to the smaller budget.
        let mut huge = "x".repeat(60_000);
        assert_eq!(
            cut_refusal_for_host(&mut huge, &CLAUDE_CODE),
            Some(ResultCut::new(0, 49_048))
        );
        assert_eq!(utf16_len(&huge), 11_024);
    }

    /// What Claude Code measures for a cut refusal: the message itself.
    fn host_refusal(message: String) -> (String, Option<ResultCut>) {
        let mut message = message;
        let cut = cut_refusal_for_host(&mut message, &CLAUDE_CODE);
        assert!(utf16_len(&message) <= 11_024);
        (message, cut)
    }

    #[test]
    fn the_notes_line_break_counts_toward_the_host_limit_only_when_the_cut_adds_it() {
        // Kept text that doesn't end a line: the kept text, the joining `\n`,
        // the note part's own `\n` and the 70-unit note fill the limit
        // exactly.
        let (reply, cut) = host_cut(vec![text("x".repeat(20_000))]);
        assert_eq!(cut, Some(ResultCut::new(0, 9_048)));
        assert_eq!(
            reply.content,
            vec![text("x".repeat(10_952)), note_line(0, 9_048)]
        );
        assert_eq!(utf16_len(&host_text(&reply)), 11_024);

        // Kept text that ends a line: the note part has no `\n` of its own and
        // none is held back for it, so this whole first line (10,954 units),
        // the joining `\n` and the 69-unit note fill the limit exactly.
        let first = format!("{}\n", "a".repeat(10_953));
        let (reply, cut) = host_cut(vec![text(format!("{first}{}", "b".repeat(20_000)))]);
        assert_eq!(cut, Some(ResultCut::new(1, 20_000)));
        assert_eq!(reply.content, vec![text(first), note(1, 20_000)]);
        assert_eq!(utf16_len(&host_text(&reply)), 11_024);

        // One unit longer, the first line no longer fits; it is cut within,
        // where the note needs its own `\n` again.
        let body = format!("{}\n{}", "a".repeat(10_954), "b".repeat(20_000));
        let (reply, cut) = host_cut(vec![text(body)]);
        assert_eq!(cut, Some(ResultCut::new(1, 20_002)));
        assert_eq!(
            reply.content,
            vec![text("a".repeat(10_953)), note_line(1, 20_002)]
        );
        assert_eq!(utf16_len(&host_text(&reply)), 11_024);

        // A refusal's message is one text, with no joiner: the kept text, the
        // `\n` and the 70-unit note fill the limit exactly.
        let (message, cut) = host_refusal("x".repeat(20_000));
        assert_eq!(cut, Some(ResultCut::new(0, 9_047)));
        assert_eq!(
            message,
            format!(
                "{}\n{}",
                "x".repeat(10_953),
                cut_note(&ResultCut::new(0, 9_047))
            )
        );
        assert_eq!(utf16_len(&message), 11_024);

        // Its whole first line (10,955 units) and the 69-unit note fill the
        // limit exactly; one unit longer, the line is cut within.
        let first = format!("{}\n", "a".repeat(10_954));
        let (message, cut) = host_refusal(format!("{first}{}", "b".repeat(20_000)));
        assert_eq!(cut, Some(ResultCut::new(1, 20_000)));
        assert_eq!(
            message,
            format!("{first}{}", cut_note(&ResultCut::new(1, 20_000)))
        );
        assert_eq!(utf16_len(&message), 11_024);

        let (message, cut) =
            host_refusal(format!("{}\n{}", "a".repeat(10_955), "b".repeat(20_000)));
        assert_eq!(cut, Some(ResultCut::new(1, 20_002)));
        assert_eq!(
            message,
            format!(
                "{}\n{}",
                "a".repeat(10_954),
                cut_note(&ResultCut::new(1, 20_002))
            )
        );
        assert_eq!(utf16_len(&message), 11_024);
    }

    #[test]
    fn the_note_part_starts_its_own_line_after_the_last_kept_text_part() {
        let huge = ContentPart::Unknown(json!({"type": "blob", "data": "x".repeat(51_200)}));
        let huge_bytes = canonical_json_len(&json!({"type": "blob", "data": "x".repeat(51_200)}));
        // The last kept text part ends a line: the note follows it alone.
        let mut reply = ToolResult::new(vec![text("a\n"), huge.clone()]);
        assert_eq!(cut(&mut reply), Some(ResultCut::new(1, huge_bytes)));
        assert_eq!(reply.content, vec![text("a\n"), note(1, huge_bytes)]);
        // It doesn't: the note part starts with a `\n`.
        let mut reply = ToolResult::new(vec![text("a"), huge.clone()]);
        assert_eq!(cut(&mut reply), Some(ResultCut::new(1, huge_bytes)));
        assert_eq!(reply.content, vec![text("a"), note_line(1, huge_bytes)]);
        // Only the last kept text part decides, not an earlier one.
        let mut reply = ToolResult::new(vec![text("a\n"), text("b"), huge.clone()]);
        assert_eq!(cut(&mut reply), Some(ResultCut::new(1, huge_bytes)));
        assert_eq!(
            reply.content,
            vec![text("a\n"), text("b"), note_line(1, huge_bytes)]
        );
        let mut reply = ToolResult::new(vec![text("a"), text("b\n"), huge.clone()]);
        assert_eq!(cut(&mut reply), Some(ResultCut::new(1, huge_bytes)));
        assert_eq!(
            reply.content,
            vec![text("a"), text("b\n"), note(1, huge_bytes)]
        );
        // No text is kept: the note stands alone.
        let mut reply = ToolResult::new(vec![huge]);
        assert_eq!(cut(&mut reply), Some(ResultCut::new(1, huge_bytes)));
        assert_eq!(reply.content, vec![note(1, huge_bytes)]);
    }

    /// A refusal as a harness hands it to Claude Code: a JSON object holding
    /// the code, a detail, the message and the outcome, as serde_json writes
    /// it. Escaping makes `\n` and `"` two units and most other control
    /// characters six.
    fn harness_render(message: &str) -> String {
        json!({
            "code": "tool_failed",
            "detail": {"tool": "scripted"},
            "message": message,
            "outcome": "provider_error",
        })
        .to_string()
    }

    /// Cut `original` for Claude Code with the harness rendering, check that
    /// the rendered message fits and that the stored message is a prefix of
    /// `original` followed by exactly the note for that prefix, and return
    /// the stored message, the kept prefix's length in bytes and the cut.
    fn rendered_refusal(original: &str) -> (String, usize, ResultCut) {
        let mut message = original.to_owned();
        let cut = cut_refusal_for_host_rendered(&mut message, &CLAUDE_CODE, harness_render)
            .expect("the message is cut");
        assert!(utf16_len(&harness_render(&message)) <= 11_024);
        let before_note = message
            .strip_suffix(&cut_note(&cut))
            .expect("the message ends with the note");
        let kept = [Some(before_note), before_note.strip_suffix('\n')]
            .into_iter()
            .flatten()
            .find(|kept| {
                original.starts_with(kept)
                    && format!("{kept}{}", note_after(kept, cut_note(&cut))) == message
            })
            .expect("the message is a prefix of the original and its note");
        assert_eq!(
            cut,
            ResultCut::new(
                result::text_lines(original) - result::text_lines(kept),
                original.len() - kept.len()
            ),
            "the note is exact for the kept prefix of the original"
        );
        let kept = kept.len();
        (message, kept, cut)
    }

    #[test]
    fn a_rendered_refusal_within_every_limit_is_unchanged() {
        let envelope = utf16_len(&harness_render(""));
        let fits = "x".repeat(11_024 - envelope);
        let mut message = fits.clone();
        assert_eq!(
            cut_refusal_for_host_rendered(&mut message, &CLAUDE_CODE, harness_render),
            None
        );
        assert_eq!(message, fits);
        // With the identity rendering, the plain message is what the host
        // receives.
        let mut message = "\u{4e2d}".repeat(11_024);
        assert_eq!(
            cut_refusal_for_host_rendered(&mut message, &CLAUDE_CODE, str::to_owned),
            None
        );
        assert_eq!(message, "\u{4e2d}".repeat(11_024));
        // One unit more, rendered, is cut.
        let mut message = format!("{fits}x");
        assert!(
            cut_refusal_for_host_rendered(&mut message, &CLAUDE_CODE, harness_render).is_some()
        );
    }

    #[test]
    fn a_refusal_cut_to_the_host_limit_can_overflow_once_rendered() {
        let envelope = utf16_len(&harness_render(""));
        // Within the limit as plain text, over it once rendered.
        let mut plain = "x".repeat(11_024);
        assert_eq!(cut_refusal_for_host(&mut plain, &CLAUDE_CODE), None);
        assert!(utf16_len(&harness_render(&plain)) > 11_024);
        let (message, _, cut) = rendered_refusal(&"x".repeat(11_024));
        assert_eq!(utf16_len(&harness_render(&message)), 11_024);
        assert_eq!(cut.lines_omitted, 0);

        // A message cut to exactly the limit lowered by the envelope gains
        // one unit when the `\n` before its note is escaped, so the first
        // cut is one unit over; the second keeps one byte less and fills the
        // limit exactly.
        let original = "x".repeat(20_000);
        let lowered = HostErrorLimit::new(HostUnit::Utf16CodeUnits, 11_024 - envelope, "\n");
        let mut first = original.clone();
        cut_refusal_for_host(&mut first, &lowered).unwrap();
        assert_eq!(utf16_len(&first), 11_024 - envelope);
        assert_eq!(utf16_len(&harness_render(&first)), 11_025);
        let (message, kept, cut) = rendered_refusal(&original);
        assert_eq!(utf16_len(&harness_render(&message)), 11_024);
        assert_eq!(cut, ResultCut::new(0, 20_000 - kept));
        assert_eq!(message, format!("{}\n{}", "x".repeat(kept), cut_note(&cut)));
    }

    #[test]
    fn a_rendered_refusal_full_of_escapes_fits_once_rendered() {
        // Quotes or control characters filling the kept head: the first cut
        // is one escaped `\n` over, the second fills the limit exactly.
        for head in ["\"", "\\", "\u{1}", "\u{1b}", "\t"] {
            let original = format!("{}{}", head.repeat(1_000), "x".repeat(20_000));
            let (message, kept, _) = rendered_refusal(&original);
            assert!(kept > 1_000, "{head:?}: the head is kept");
            assert_eq!(utf16_len(&harness_render(&message)), 11_024, "{head:?}");
        }
        // A line break, a quote, a control character and a character
        // outside the BMP on every line: whole lines are kept.
        let line = format!("{}\"\u{7}\u{1F600}\n", "x".repeat(50));
        let (message, kept, cut) = rendered_refusal(&line.repeat(400));
        assert!(kept > 0 && kept % line.len() == 0, "whole lines are kept");
        assert_eq!(cut.lines_omitted, 400 - kept / line.len());
        assert!(message.ends_with(&cut_note(&cut)));
        // Characters outside the BMP, two units each, are never split.
        let (message, kept, _) = rendered_refusal(&"\u{1F600}".repeat(7_000));
        assert_eq!(kept % 4, 0);
        assert!(utf16_len(&harness_render(&message)) >= 11_023);
        // Line breaks throughout: each costs two units once escaped.
        let (_, kept, _) = rendered_refusal(&"ab\n".repeat(5_000));
        assert_eq!(kept % 3, 0);
    }

    #[test]
    fn a_rendered_refusal_keeps_the_longest_fitting_escaped_line_prefix() {
        let detail = json!({"raw": "tab\there"});
        let render = |text: &str| {
            json!({"outcome":"provider_error","code":"own_code","message":text,"detail":detail})
                .to_string()
        };
        let line = "ab\"c\u{7}d\n";
        let mut message = line.repeat(3_000);
        let expected = ResultCut::new(2_225, 15_575);
        let next = ResultCut::new(2_224, 15_568);
        assert_eq!(
            utf16_len(&render(&format!("{}{}", line.repeat(776), cut_note(&next)))),
            11_026
        );
        assert_eq!(
            cut_refusal_for_host_rendered(&mut message, &CLAUDE_CODE, render),
            Some(expected)
        );
        assert_eq!(
            message,
            format!("{}{}", line.repeat(775), cut_note(&expected))
        );
        assert_eq!(utf16_len(&render(&message)), 11_012);
    }

    #[test]
    fn a_rendered_refusal_reports_when_optional_detail_leaves_no_room() {
        let render_with_detail = |detail| {
            move |text: &str| {
                json!({"outcome":"provider_error","code":"own_code","message":text,"detail":detail})
                    .to_string()
            }
        };
        let limit = HostErrorLimit::new(HostUnit::Utf16CodeUnits, 300, "\n");
        let original = "\u{1}".repeat(3_000);
        let mut message = original.clone();
        let render = render_with_detail(json!({"blob": "d".repeat(400)}));
        let all = ResultCut::new(1, 3_000);
        assert_eq!(
            cut_refusal_for_host_rendered_checked(&mut message, &limit, &render),
            (Some(all), false)
        );
        assert_eq!(message, format!("{REFUSAL_TOO_LONG}\n{}", cut_note(&all)));
        assert!(utf16_len(&render("")) > limit.max);

        let render = render_with_detail(json!(null));
        let mut message = original;
        let expected = ResultCut::new(0, 2_975);
        let next = ResultCut::new(0, 2_974);
        assert_eq!(
            cut_refusal_for_host_rendered_checked(&mut message, &limit, &render),
            (Some(expected), true)
        );
        assert_eq!(
            message,
            format!("{}\n{}", "\u{1}".repeat(25), cut_note(&expected))
        );
        assert_eq!(utf16_len(&render(&message)), 295);
        assert_eq!(
            utf16_len(&render(&format!(
                "{}\n{}",
                "\u{1}".repeat(26),
                cut_note(&next)
            ))),
            301
        );
    }

    #[test]
    fn a_rendered_refusal_checks_past_the_point_where_the_note_gets_shorter() {
        let head = "x".repeat(90);
        let mut message = format!("{head}\n\n\n\n{}", "z".repeat(999));
        let expected = ResultCut::new(1, 999);
        let fits = format!("{head}\n\n\n\n{}", cut_note(&expected));
        let earlier = format!("{head}\n\n\n{}", cut_note(&ResultCut::new(2, 1_000)));
        assert_eq!(earlier.len(), fits.len() + 2);
        let limit = HostErrorLimit::new(HostUnit::Utf8Bytes, fits.len(), "\n");
        assert_eq!(
            cut_refusal_for_host_rendered_checked(&mut message, &limit, str::to_owned),
            (Some(expected), true)
        );
        assert_eq!(message, fits);
    }

    #[test]
    fn a_rendered_refusal_keeps_the_shared_limits() {
        // 2,001 lines are only 4,002 units once escaped, within the host's
        // limit but over the shared line limit: cut to 2,000 lines.
        let original = "\n".repeat(2_001);
        assert!(utf16_len(&harness_render(&original)) <= 11_024);
        let (message, kept, cut) = rendered_refusal(&original);
        assert_eq!(kept, 2_000);
        assert_eq!(cut, ResultCut::new(1, 1));
        assert_eq!(message, format!("{}{}", "\n".repeat(2_000), cut_note(&cut)));
        // Over both, cut once to the smaller.
        let (message, _, _) = rendered_refusal(&"x".repeat(60_000));
        assert_eq!(utf16_len(&harness_render(&message)), 11_024);
    }

    #[test]
    fn a_rendering_that_never_fits_stores_the_fixed_text() {
        let original = format!("{}\n{}", "a".repeat(9_000), "b".repeat(9_000));
        let all = ResultCut::new(2, 18_001);
        let fallback = format!("{REFUSAL_TOO_LONG}\n{}", cut_note(&all));

        // A rendering whose overhead is larger than the limit minus the
        // fixed text's length: no cut fits, and the fixed text is returned
        // all the same.
        let overhead = 11_024 - 20;
        assert!(overhead > 11_024 - utf16_len(&fallback));
        let wide = |message: &str| format!("{}{message}", "e".repeat(overhead));
        let mut message = original.clone();
        assert_eq!(
            cut_refusal_for_host_rendered(&mut message, &CLAUDE_CODE, wide),
            Some(all)
        );
        assert_eq!(message, fallback);

        // A rendering no attempt fits, though the fixed text does: the first
        // measure and every attempt are rendered wide, later ones plain.
        let calls = std::cell::Cell::new(0);
        let erratic = |message: &str| {
            calls.set(calls.get() + 1);
            if calls.get() <= 1 + RENDERED_REFUSAL_ATTEMPTS {
                format!("{}{message}", "e".repeat(11_024))
            } else {
                message.to_owned()
            }
        };
        let mut message = original.clone();
        assert_eq!(
            cut_refusal_for_host_rendered(&mut message, &CLAUDE_CODE, erratic),
            Some(all)
        );
        assert_eq!(calls.get(), 1 + RENDERED_REFUSAL_ATTEMPTS);
        assert_eq!(message, fallback);
        assert!(utf16_len(&erratic(&message)) <= 11_024);
    }

    #[test]
    fn a_legacy_failed_body_is_cut_to_the_host_limit() {
        // Within every limit: unchanged.
        assert!(cut_legacy_for_host(&json!("x".repeat(11_024)), &CLAUDE_CODE).is_none());
        assert!(cut_legacy_for_host(&json!("\u{4e2d}".repeat(11_024)), &CLAUDE_CODE).is_none());
        assert!(cut_legacy_for_host(&json!(["x".repeat(11_000)]), &CLAUDE_CODE).is_none());

        // Over the host's limit, within the shared limits: the shared cut
        // leaves it alone, and the host's cut fills the joined text exactly.
        let body = json!("x".repeat(20_000));
        assert!(cut_legacy(&body).is_none());
        let (reply, cut) = cut_legacy_for_host(&body, &CLAUDE_CODE).unwrap();
        assert_eq!(cut, ResultCut::new(0, 9_048));
        assert_eq!(
            reply.content,
            vec![text("x".repeat(10_952)), note_line(0, 9_048)]
        );
        assert_eq!(utf16_len(&host_text(&reply)), 11_024);
        assert_eq!(reply.is_error, None);

        // A body that isn't a string is cut as its canonical JSON text, the
        // same text a failed reply of that one part is cut as.
        let value = json!({"k": "\u{1F600}".repeat(6_000), "a": [1, 2]});
        let canonical = String::from_utf8(serde_jcs::to_vec(&value).unwrap()).unwrap();
        assert!(canonical.starts_with(r#"{"a":[1,2],"k":""#));
        assert!(cut_legacy(&value).is_none());
        let (reply, cut) = cut_legacy_for_host(&value, &CLAUDE_CODE).unwrap();
        let (expected, expected_cut) = host_cut(vec![text(canonical)]);
        assert_eq!(Some(cut), expected_cut);
        assert_eq!(reply.content, expected.content);
        assert!(utf16_len(&host_text(&reply)) <= 11_024);

        // Over both limits, cut once to the smaller budget.
        // The note is a digit longer than for 20,000 bytes, so one byte less
        // is kept.
        let (reply, cut) = cut_legacy_for_host(&json!("x".repeat(60_000)), &CLAUDE_CODE).unwrap();
        assert_eq!(cut, ResultCut::new(0, 49_049));
        assert_eq!(utf16_len(&host_text(&reply)), 11_024);

        // Within the host's limit, over the shared line limit: cut as
        // `cut_legacy` cuts it.
        let body = json!("a\n".repeat(2_001));
        assert!(cut_legacy(&body).is_some());
        assert_eq!(cut_legacy_for_host(&body, &CLAUDE_CODE), cut_legacy(&body));
    }

    /// A host that counts UTF-8 bytes, joins text parts with one `\n`, and
    /// passes on a failed result of up to 49,115 bytes unchanged.
    fn byte_host() -> HostErrorLimit {
        HostErrorLimit::new(HostUnit::Utf8Bytes, 49_115, "\n")
    }

    /// Cut a failed reply for the byte-counting host, check that what it then
    /// measures is within its limit, and return the reply and the cut.
    fn byte_host_cut(parts: Vec<ContentPart>) -> (ToolResult, Option<ResultCut>) {
        let mut reply = failed(parts);
        let cut = cut_for_host(&mut reply, &byte_host());
        assert!(host_text(&reply).len() <= 49_115);
        (reply, cut)
    }

    #[test]
    fn a_successful_text_reply_is_fitted_to_the_hosts_success_limit_and_a_failed_one_to_its_failure_limit(
    ) {
        // A host that cuts successful results at 10,240 UTF-8 bytes and failed
        // results at 49,115, both of text parts joined by one `\n`.
        let succeeded = HostErrorLimit::new(HostUnit::Utf8Bytes, 10_240, "\n");
        let failed_limit = byte_host();

        // At the success limit the reply is unchanged; one byte over, it is
        // cut so that what the host measures fills its limit exactly.
        let mut reply = ToolResult::new(vec![text("x".repeat(10_240))]);
        assert_eq!(
            cut_for_host_limits(&mut reply, Some(&failed_limit), Some(&succeeded)),
            None
        );
        let mut reply = ToolResult::new(vec![text("x".repeat(5_000)), text("y".repeat(5_240))]);
        let cut = cut_for_host_limits(&mut reply, Some(&failed_limit), Some(&succeeded)).unwrap();
        assert_eq!(host_text(&reply).len(), 10_240);
        assert_eq!(cut.lines_omitted, 0);
        assert_eq!(reply.is_error, None);
        assert_eq!(reply.content.last(), Some(&note_line(0, cut.bytes_omitted)));

        // The same reply failed is within the failure limit and unchanged.
        let mut reply = failed(vec![text("x".repeat(5_000)), text("y".repeat(5_240))]);
        assert_eq!(
            cut_for_host_limits(&mut reply, Some(&failed_limit), Some(&succeeded)),
            None
        );

        // With no success limit a successful reply keeps the shared limits,
        // which is what `cut_for_host` does for it.
        let mut reply = ToolResult::new(vec![text("x".repeat(20_000))]);
        assert_eq!(
            cut_for_host_limits(&mut reply, Some(&failed_limit), None),
            None
        );
        let mut reply = ToolResult::new(vec![text("x".repeat(20_000))]);
        assert_eq!(cut_for_host(&mut reply, &failed_limit), None);

        // A successful reply with a part that isn't text keeps the shared
        // limits even with a success limit.
        let mut reply = ToolResult::new(vec![text("x".repeat(20_000)), image()]);
        assert_eq!(
            cut_for_host_limits(&mut reply, Some(&failed_limit), Some(&succeeded)),
            None
        );
    }

    #[test]
    fn utf8_bytes_count_each_character_by_its_encoded_length() {
        assert_eq!(HostUnit::Utf8Bytes.measure("aé中😀"), 1 + 2 + 3 + 4);
        assert_eq!(HostUnit::Utf8Bytes.measure("\r\n"), 2);
        assert_eq!(HostUnit::Utf16CodeUnits.measure("aé中😀"), 1 + 1 + 1 + 2);
    }

    #[test]
    fn a_failed_result_at_the_byte_limit_stays_and_one_byte_over_is_cut() {
        // 49,115 bytes, of ASCII or of two-, three- and four-byte characters,
        // pass unchanged, though in UTF-16 units each multibyte body is
        // shorter than its byte count.
        for body in [
            "x".repeat(49_115),
            format!("x{}", "é".repeat(24_557)),
            format!("xx{}", "中".repeat(16_371)),
            format!("xxx{}", "😀".repeat(12_278)),
        ] {
            assert_eq!(body.len(), 49_115);
            let (reply, cut) = byte_host_cut(vec![text(body.clone())]);
            assert_eq!(cut, None);
            assert_eq!(reply, failed(vec![text(body)]));
        }
        // One byte more is cut: the kept text, the joining `\n`, the note
        // part's own `\n` and the 68-byte note "... 0 more lines (71 bytes)
        // were left out.]" fill the limit exactly.
        let (reply, cut) = byte_host_cut(vec![text("x".repeat(49_116))]);
        assert_eq!(cut, Some(ResultCut::new(0, 71)));
        assert_eq!(
            reply.content,
            vec![text("x".repeat(49_045)), note_line(0, 71)]
        );
        assert_eq!(host_text(&reply).len(), 49_115);
        assert_eq!(cut_note(&ResultCut::new(0, 71)).len(), 68);
    }

    #[test]
    fn a_multibyte_character_is_never_split_at_the_byte_limit() {
        // Each body is one line within the shared limits and over the host's.
        // With a 69-byte note (a three-digit byte count) and its `\n`, and
        // the joining `\n`, 49,044 bytes are left for the kept text, and
        // byte 49,044 falls inside a character: a byte cut there would split
        // it, so the cut ends one character earlier. Keeping that character
        // would need one byte less for the note, which it can't give.
        for (body, kept, omitted) in [
            (
                format!("x{}", "é".repeat(24_600)),
                format!("x{}", "é".repeat(24_521)),
                158,
            ),
            (
                format!("x{}", "中".repeat(16_400)),
                format!("x{}", "中".repeat(16_347)),
                159,
            ),
            (
                format!("xx{}", "😀".repeat(12_300)),
                format!("xx{}", "😀".repeat(12_260)),
                160,
            ),
        ] {
            assert!(!body.is_char_boundary(49_044));
            assert_eq!(kept.len() + omitted, body.len());
            let (reply, cut) = byte_host_cut(vec![text(body)]);
            assert_eq!(cut, Some(ResultCut::new(0, omitted)));
            assert_eq!(cut_note(&ResultCut::new(0, omitted)).len(), 69);
            assert_eq!(
                host_text(&reply).len(),
                kept.len() + 2 + 69,
                "the note and both line breaks count in bytes"
            );
            assert_eq!(reply.content, vec![text(kept), note_line(0, omitted)]);
        }
    }

    #[test]
    fn a_crlf_pair_at_the_byte_limit_is_kept_whole_or_not_at_all() {
        // The first line, its `\r\n` included, the joining `\n` and the
        // 67-byte note "... 1 more line (200 bytes) was left out.]" fill the
        // limit exactly: the line is kept whole and the note needs no `\n`.
        let body = format!("{}\r\n{}", "x".repeat(49_045), "y".repeat(200));
        let (reply, cut) = byte_host_cut(vec![text(body)]);
        assert_eq!(cut, Some(ResultCut::new(1, 200)));
        assert_eq!(
            reply.content,
            vec![text(format!("{}\r\n", "x".repeat(49_045))), note(1, 200)]
        );
        assert_eq!(host_text(&reply).len(), 49_115);

        // One byte longer, the line doesn't fit, and the cut within it ends
        // before the `\r`, never between it and its `\n`.
        let body = format!("{}\r\n{}", "x".repeat(49_046), "y".repeat(200));
        let (reply, cut) = byte_host_cut(vec![text(body)]);
        assert_eq!(cut, Some(ResultCut::new(1, 202)));
        assert_eq!(
            reply.content,
            vec![text("x".repeat(49_046)), note_line(1, 202)]
        );
        assert_eq!(host_text(&reply).len(), 49_115);
    }

    #[test]
    fn a_refusal_is_cut_to_the_byte_limit() {
        let limit = byte_host();
        let mut within = format!("x{}", "é".repeat(24_557));
        assert_eq!(cut_refusal_for_host(&mut within, &limit), None);
        assert_eq!(within.len(), 49_115);

        // A message is one text, so no joiner counts: the kept text, the
        // note's `\n` and the 68-byte note fill the limit.
        let mut long_line = "x".repeat(49_116);
        assert_eq!(
            cut_refusal_for_host(&mut long_line, &limit),
            Some(ResultCut::new(0, 70))
        );
        assert_eq!(
            long_line,
            format!(
                "{}\n{}",
                "x".repeat(49_046),
                cut_note(&ResultCut::new(0, 70))
            )
        );
        assert_eq!(long_line.len(), 49_115);

        // Three-byte characters: 49,045 bytes are left for the kept text
        // after the 69-byte note and its `\n`, which ends inside a character.
        let mut wide = "中".repeat(16_400);
        assert!(!wide.is_char_boundary(49_045));
        assert_eq!(
            cut_refusal_for_host(&mut wide, &limit),
            Some(ResultCut::new(0, 156))
        );
        assert_eq!(
            wide,
            format!(
                "{}\n{}",
                "中".repeat(16_348),
                cut_note(&ResultCut::new(0, 156))
            )
        );
        assert_eq!(wide.len(), 49_114);
    }

    #[test]
    fn a_rendered_refusal_fits_the_byte_limit_once_rendered() {
        let limit = byte_host();
        // serde_json leaves a two-byte character unescaped, so each costs two
        // bytes rendered too, while the `\n` before the note costs two.
        let original = "é".repeat(25_000);
        let mut message = original.clone();
        let cut = cut_refusal_for_host_rendered(&mut message, &limit, harness_render)
            .expect("the message is cut");
        let rendered = harness_render(&message).len();
        assert!(
            (49_114..=49_115).contains(&rendered),
            "the rendering fills the limit but for at most one byte: {rendered}"
        );
        let kept = message
            .strip_suffix(&format!("\n{}", cut_note(&cut)))
            .expect("the note follows on its own line");
        assert!(original.starts_with(kept));
        assert_eq!(cut, ResultCut::new(0, original.len() - kept.len()));
    }

    #[test]
    fn a_legacy_failed_body_is_cut_to_the_byte_limit() {
        let limit = byte_host();
        let at_limit = format!("xx{}", "中".repeat(16_371));
        assert!(cut_legacy_for_host(&json!(at_limit), &limit).is_none());

        // Over the host's limit, within the shared limits: 49,044 bytes are
        // left for the kept text after the joining `\n`, the note's `\n` and
        // the 69-byte note.
        let body = json!("é".repeat(24_600));
        assert!(cut_legacy(&body).is_none());
        let (reply, cut) = cut_legacy_for_host(&body, &limit).unwrap();
        assert_eq!(cut, ResultCut::new(0, 156));
        assert_eq!(
            reply.content,
            vec![text("é".repeat(24_522)), note_line(0, 156)]
        );
        assert_eq!(host_text(&reply).len(), 49_115);
    }
}
