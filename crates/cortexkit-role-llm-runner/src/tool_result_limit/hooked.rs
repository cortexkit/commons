//! A tool result on its way through its `post_tool` hooks to the cut
//! (CONTRACT §11.3.1, "Hooks first, then the cut").

use super::*;
use cortexkit_role_tool_provider::result::{HeldReply, ImageContent};
use serde_json::{Map, Value};

/// The most a hook is sent of a result: the length of its `blocks` as compact
/// JSON, inclusive (CONTRACT §11.3.1, "The hook bound").
pub const HOOK_BLOCKS_MAX_BYTES: usize = 1_048_576;

/// The quotes around one block and the comma or bracket after it.
const BLOCK_OVERHEAD: usize = 3;

/// The length of `ch` inside a compact JSON string, as `serde_json` and
/// JavaScript's `JSON.stringify` write it.
pub(super) fn json_char_len(ch: char) -> usize {
    match ch {
        '"' | '\\' | '\n' | '\r' | '\t' | '\u{8}' | '\u{c}' => 2,
        '\0'..='\u{1f}' => 6,
        _ => ch.len_utf8(),
    }
}

/// The length in bytes of `blocks` as compact JSON, which
/// [`HOOK_BLOCKS_MAX_BYTES`] bounds. Nothing is allocated for it.
pub fn hook_blocks_bytes<T: AsRef<str>>(blocks: &[T]) -> usize {
    let strings: usize = blocks
        .iter()
        .map(|block| Unit::Json.measure(block.as_ref()) + BLOCK_OVERHEAD)
        .sum();
    // The opening bracket; the closing one stands where the last block's
    // comma was counted, so only an empty list still needs it.
    strings + if blocks.is_empty() { 2 } else { 1 }
}

/// Make a result's text parts fit [`HOOK_BLOCKS_MAX_BYTES`] as a hook's
/// `blocks` (CONTRACT §11.3.1, "The hook bound"): the cut of [`cut`] with
/// that budget, without a line limit and without a note. `None` means they
/// fit and the result is unchanged; otherwise the counts are what the hook
/// gets as `cut` and what the final cut must add to its own.
///
/// [`HookedResult::blocks_for_hook`] does this before each hook call, keeps
/// the counts and spares the text earlier hooks added. Use this function only
/// where a single hook sees a result.
pub fn cut_for_hook(result: &mut ToolResult) -> Option<ResultCut> {
    let (plan, cut) = plan_for_hook(&result.content, &[])
        .expect("only text added by a hook can be over the bound alone")?;
    let content = std::mem::take(&mut result.content);
    (result.content, _) = apply_plan(content, Vec::new(), plan);
    Some(cut)
}

/// What the hook bound keeps of each part, and what that leaves out; `None`
/// when everything fits.
fn plan_for_hook(
    content: &[ContentPart],
    added: &[Added],
) -> Result<Option<(Vec<Keep>, ResultCut)>, AddedTextTooLong> {
    let sizes = part_sizes(content, added, Some(Unit::Json), BLOCK_OVERHEAD);
    let taken = 1 + added_units(added, Unit::Json, BLOCK_OVERHEAD);
    if taken > HOOK_BLOCKS_MAX_BYTES {
        return Err(AddedTextTooLong { bytes: taken });
    }
    let own: usize = sizes.iter().map(|size| size.units + size.overhead).sum();
    if taken + own <= HOOK_BLOCKS_MAX_BYTES {
        return Ok(None);
    }
    let budget = Budget {
        bytes: usize::MAX,
        lines: usize::MAX,
        room: Some(Room {
            unit: Unit::Json,
            left: HOOK_BLOCKS_MAX_BYTES - taken,
        }),
    };
    let plan = plan_cut(content, &sizes, budget);
    let bytes = sizes.iter().map(|size| size.bytes).sum();
    let lines = sizes.iter().map(|size| size.lines).sum();
    let cut = plan_omits(content, &sizes, &plan, bytes, lines);
    Ok(Some((plan, cut)))
}

/// What may be stored and shown of a result whose hooks have answered
/// (CONTRACT §11.3.1, "A replaced result has no second version"). `replaced`
/// says whether a hook's `replace` changed its text; when it's `false` the
/// result comes back unchanged.
///
/// After a `replace` this stays: the text, the images without `alt`,
/// `isError`, `errorCode`, `refused`, and `held` with its `reason` and
/// `yielded`. This goes, because the text that a hook removed can stand in it and no hook saw
/// it: `structuredContent`, `held.detail`, an image's `alt`, and every content
/// part that is neither text nor an image. A member that this crate doesn't
/// know goes, too.
///
/// [`HookedResult`]'s `finish` functions apply this, but keep
/// `structuredContent` that every replacing hook was sent
/// ([`HookedResult::request_with_data`]). Call it yourself only for
/// a result you didn't take through a [`HookedResult`]. If you keep program
/// data outside the [`ToolResult`], such as a legacy reply's envelope, drop it
/// when [`FinishedResult::replaced`] is `true`.
pub fn without_second_version(result: ToolResult, replaced: bool) -> ToolResult {
    if !replaced {
        return result;
    }
    let content = result
        .content
        .into_iter()
        .filter_map(|part| match part {
            ContentPart::Text { text } => Some(ContentPart::text(text)),
            ContentPart::Image(image) => {
                let mut kept =
                    ImageContent::new(image.mime_type, image.data, image.width, image.height);
                kept.id = image.id;
                Some(ContentPart::image(kept))
            }
            _ => None,
        })
        .collect();
    let mut kept = ToolResult::new(content);
    kept.is_error = result.is_error;
    kept.error_code = result.error_code;
    kept.refused = result.refused;
    kept.held = result.held.map(|held| {
        let mut kept = HeldReply::new(held.reason);
        kept.yielded = held.yielded;
        kept
    });
    kept
}

/// What one `post_tool` call is sent of the result: the hook request's
/// `blocks`, `cut`, `structured` and `structured_omitted` members.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct HookBlocks {
    pub blocks: Vec<String>,
    /// Present when the end of the tool's text is missing from `blocks`: all
    /// that the hook bound left out so far, for this hook and earlier ones.
    pub cut: Option<ResultCut>,
    /// The result's `structuredContent` as earlier hooks left it, only from
    /// [`HookedResult::request_with_data`].
    pub structured: Option<Map<String, Value>>,
    /// The data didn't fit beside `blocks`. It isn't in the result any more.
    pub structured_omitted: bool,
}

/// `replace_structured` for a hook that wasn't given any data. Nothing was
/// changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct NoStructuredData;

impl std::fmt::Display for NoStructuredData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the hook was sent no structured data")
    }
}

impl std::error::Error for NoStructuredData {}

/// The text that earlier hooks added is over [`HOOK_BLOCKS_MAX_BYTES`] by
/// itself. The next hook isn't called and counts as unavailable, so its
/// subscription's `on_unavailable` decides.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct AddedTextTooLong {
    /// The length of the added text as `blocks` in compact JSON.
    pub bytes: usize,
}

impl std::fmt::Display for AddedTextTooLong {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "the text earlier hooks added takes {} bytes, over the {HOOK_BLOCKS_MAX_BYTES} a hook \
             is sent",
            self.bytes
        )
    }
}

impl std::error::Error for AddedTextTooLong {}

/// An operation named a block that the result or message doesn't have. Nothing was
/// changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct NoSuchBlock;

impl std::fmt::Display for NoSuchBlock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("there is no text block at that index")
    }
}

impl std::error::Error for NoSuchBlock {}

/// A tool result between its arrival and its storage: it goes through its
/// `post_tool` hooks and is then cut (CONTRACT §11.3.1, "Hooks first, then the
/// cut"). It remembers which text hooks added and which is the result's own,
/// so the final cut spares the first and counts only the second.
///
/// Use one for every result that reaches a model, with or without hooks:
///
/// 1. Select the model-facing output, then build it: [`Self::new`] for a
///    `tool-result/v1` reply (or `ToolResult::new(parts)` with the parts of
///    [`project_legacy`]), [`Self::refusal`] for a refusal's message.
/// 2. For each hook in its order, send [`Self::blocks_for_hook`], or
///    [`Self::request_with_data`] to one that reads structured data. Check the
///    answer, then apply each of its operations with [`Self::prepend`],
///    [`Self::append`] or [`Self::replace`]. The step-transform crate's
///    `answer::apply_to_result` applies a checked answer in one call. A hook
///    that is unavailable under `pass` changes nothing: go on with the next.
/// 3. Store and show only what [`Self::finish`], [`Self::finish_for_host`] or
///    [`Self::finish_refusal_rendered`] returns. A runner with the group
///    `saved_output` calls the `_saving` form of the same function when the
///    session's plan has a tool that can open the file.
///
/// # Saving the whole text
///
/// The `_saving` forms take `save`: it gets the whole text, writes it to a
/// file and returns where it is, usually with
/// `saved_output::SavedOutputs::save`. It is called at most once, and only
/// when the cut leaves out text and the hook bound has cut nothing before. The
/// note then names the file, and [`FinishedResult::saved`] holds it. When
/// `save` returns `None`, or the longer note doesn't fit the host's limit, the
/// result is the one the plain form gives, and a file that `save` wrote is
/// removed again.
///
/// While it exists nothing of the result may be stored, logged or shown: it
/// holds text that a hook may still remove. Its [`Debug`] output names no
/// text for that reason. Without a hook call `finish` gives exactly what
/// [`cut`] gives.
#[derive(Clone, PartialEq)]
pub struct HookedResult {
    /// The result with its own text only.
    result: ToolResult,
    /// What hooks added to each of the result's parts.
    added: Vec<Added>,
    /// What the hook bound left out.
    bound: Option<ResultCut>,
    /// A hook wasn't asked because of the hook bound, so it saw none of the
    /// text and no file may hold it.
    hook_skipped: bool,
    replaced: bool,
    refusal: bool,
    /// Whether the hook asked last was sent the structured data.
    data_given: bool,
    /// Whether `structuredContent` isn't the tool's own any more.
    data_changed: bool,
    /// Whether a hook was asked that hasn't seen the data.
    data_unseen: bool,
}

impl std::fmt::Debug for HookedResult {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HookedResult")
            .field("parts", &self.result.content.len())
            .field("bound", &self.bound)
            .field("hook_skipped", &self.hook_skipped)
            .field("replaced", &self.replaced)
            .field("refusal", &self.refusal)
            .finish_non_exhaustive()
    }
}

impl HookedResult {
    /// A provider's reply, uncut: immediate, held or late, failed or not.
    pub fn new(result: ToolResult) -> Self {
        Self {
            added: vec![Added::default(); result.content.len()],
            result,
            bound: None,
            hook_skipped: false,
            replaced: false,
            refusal: false,
            data_given: false,
            data_changed: false,
            data_unseen: false,
        }
    }

    /// A refusal's message, which is one block. The note then ends that one
    /// text, as in [`cut_refusal`], and a host's limit for failed results
    /// applies to it. Keep the refusal's code yourself.
    pub fn refusal(message: impl Into<String>) -> Self {
        let mut result = ToolResult::new(vec![ContentPart::text(message)]);
        result.is_error = Some(true);
        Self {
            refusal: true,
            ..Self::new(result)
        }
    }

    /// The `blocks` and `cut` of the next hook request, at most
    /// [`HOOK_BLOCKS_MAX_BYTES`] as compact JSON. When the text is longer, the
    /// result's own text is cut to fit, for good: call this once before each
    /// hook call, right before sending it. A block of which that keeps
    /// nothing is gone, unless a hook added text to it. The indexes in the
    /// hook's answer count the blocks returned here.
    ///
    /// On an error the result's text is unchanged; don't call the hook, and
    /// treat it as unavailable ([`Self::hook_unavailable`]). The whole text is
    /// then not saved either, because this hook might have removed something
    /// from it.
    ///
    /// This is for a hook that doesn't read structured data: when it replaces
    /// text, the result loses its `structuredContent`, because the text it took
    /// out can stand there unseen.
    pub fn blocks_for_hook(&mut self) -> Result<HookBlocks, AddedTextTooLong> {
        let sent = self.blocks_within_bound()?;
        self.data_given = false;
        self.data_unseen = true;
        Ok(sent)
    }

    /// The same for a hook whose subscription has `reads_structured` (group
    /// `hook_structured`): also the result's `structuredContent`, when it has
    /// any. The text has the first claim on [`HOOK_BLOCKS_MAX_BYTES`]. Data
    /// that doesn't fit beside it is left out whole, from the request and from
    /// the result, because the provider asked to check it and couldn't.
    pub fn request_with_data(&mut self) -> Result<HookBlocks, AddedTextTooLong> {
        let mut sent = self.blocks_within_bound()?;
        self.data_given = false;
        if let Some(data) = &self.result.structured_content {
            let bytes = serde_json::to_vec(data)
                .expect("a JSON object serializes")
                .len();
            if hook_blocks_bytes(&sent.blocks) + bytes <= HOOK_BLOCKS_MAX_BYTES {
                sent.structured = Some(data.clone());
                self.data_given = true;
            } else {
                sent.structured_omitted = true;
                self.set_data(None);
            }
        }
        Ok(sent)
    }

    /// The hook asked last was unavailable, and its subscription says `pass`.
    /// The result stays as it is, but no program may get its data
    /// ([`FinishedResult::data_checked`]).
    pub fn hook_unavailable(&mut self) {
        self.data_unseen = true;
    }

    fn set_data(&mut self, data: Option<Map<String, Value>>) {
        self.data_changed |= self.result.structured_content != data;
        self.result.structured_content = data;
    }

    fn blocks_within_bound(&mut self) -> Result<HookBlocks, AddedTextTooLong> {
        let planned = plan_for_hook(&self.result.content, &self.added);
        self.hook_skipped |= planned.is_err();
        if let Some((plan, cut)) = planned? {
            let content = std::mem::take(&mut self.result.content);
            let added = std::mem::take(&mut self.added);
            (self.result.content, self.added) = apply_plan(content, added, plan);
            self.bound = Some(self.bound.map_or(cut, |earlier| earlier.plus(cut)));
        }
        let blocks = self
            .result
            .content
            .iter()
            .zip(&self.added)
            .filter_map(|(part, added)| match part {
                ContentPart::Text { text } => Some(added.around(text)),
                _ => None,
            })
            .collect();
        Ok(HookBlocks {
            blocks,
            cut: self.bound,
            structured: None,
            structured_omitted: false,
        })
    }

    /// How many text blocks the result has now. An operation's `block` must be
    /// lower.
    pub fn block_count(&self) -> usize {
        self.result
            .content
            .iter()
            .filter(|part| matches!(part, ContentPart::Text { .. }))
            .count()
    }

    /// Whether a hook's `replace` has changed the text so far.
    pub fn replaced(&self) -> bool {
        self.replaced
    }

    fn block(&mut self, block: usize) -> Result<(&mut String, &mut Added), NoSuchBlock> {
        self.result
            .content
            .iter_mut()
            .zip(&mut self.added)
            .filter_map(|(part, added)| match part {
                ContentPart::Text { text } => Some((text, added)),
                _ => None,
            })
            .nth(block)
            .ok_or(NoSuchBlock)
    }

    /// Put `text` before a block, before anything earlier hooks put there. The
    /// cut never removes it.
    pub fn prepend(&mut self, block: usize, text: &str) -> Result<(), NoSuchBlock> {
        self.block(block)?.1.before.insert_str(0, text);
        Ok(())
    }

    /// Put `text` after a block, after anything earlier hooks put there. The
    /// cut never removes it.
    pub fn append(&mut self, block: usize, text: &str) -> Result<(), NoSuchBlock> {
        self.block(block)?.1.after.push_str(text);
        Ok(())
    }

    /// Replace a block's text, with what earlier hooks added to it. The new
    /// text is the block's own: it counts toward the limits and can be cut.
    /// [`Self::replaced`] turns `true` unless `value` is the text that was
    /// there.
    pub fn replace(&mut self, block: usize, value: impl Into<String>) -> Result<(), NoSuchBlock> {
        let value = value.into();
        let (own, added) = self.block(block)?;
        let changed = added.around(own) != value;
        *own = value;
        *added = Added::default();
        self.replaced |= changed;
        if changed && !self.data_given {
            self.set_data(None);
        }
        Ok(())
    }

    /// Whether the hook asked last was sent the structured data, so that its
    /// answer may replace it.
    pub fn data_given(&self) -> bool {
        self.data_given
    }

    /// Replace the result's structured data, or remove it with `None`. Only the
    /// hook that was sent the data may, and it may do so once in an answer.
    pub fn replace_structured(
        &mut self,
        value: Option<Map<String, Value>>,
    ) -> Result<(), NoStructuredData> {
        if !self.data_given {
            return Err(NoStructuredData);
        }
        self.set_data(value);
        Ok(())
    }

    /// Cut to the shared limits after the last hook, and drop what a `replace`
    /// makes unsafe to keep ([`without_second_version`]).
    pub fn finish(self) -> FinishedResult {
        self.finish_for_host(None, None)
    }

    /// Finish as [`Self::finish`] does and save the whole text of a cut
    /// result with `save` ([Saving the whole text](Self#saving-the-whole-text)).
    pub fn finish_saving(self, save: impl FnOnce(&str) -> Option<SavedOutput>) -> FinishedResult {
        self.finish_for_host_saving(None, None, save)
    }

    /// Finish as [`Self::finish`] does, for a host with its own limit for
    /// failed results, for successful ones, or both, which applies as in
    /// [`cut_for_host_limits`]. The text hooks added counts toward a host's
    /// limit. When it and the note alone are over the limit, nothing of the
    /// result's own text is kept and [`FinishedResult::fits_host`] is `false`:
    /// the host will shorten the result.
    pub fn finish_for_host(
        self,
        failed: Option<&HostErrorLimit>,
        succeeded: Option<&HostErrorLimit>,
    ) -> FinishedResult {
        self.finish_content(failed, succeeded, None)
    }

    /// Finish as [`Self::finish_for_host`] does and save the whole text of a
    /// cut result with `save`
    /// ([Saving the whole text](Self#saving-the-whole-text)). The longer note
    /// counts toward the host's limit like the short one.
    pub fn finish_for_host_saving(
        self,
        failed: Option<&HostErrorLimit>,
        succeeded: Option<&HostErrorLimit>,
        save: impl FnOnce(&str) -> Option<SavedOutput>,
    ) -> FinishedResult {
        let mut save = Some(save);
        self.finish_content(
            failed,
            succeeded,
            Some(&mut |text| save.take().and_then(|save| save(text))),
        )
    }

    fn finish_content(
        mut self,
        failed: Option<&HostErrorLimit>,
        succeeded: Option<&HostErrorLimit>,
        save: Option<Save<'_>>,
    ) -> FinishedResult {
        let save = save.filter(|_| self.has_whole_text());
        self.drop_second_version();
        let limit = if self.result.is_error == Some(true) {
            failed
        } else {
            succeeded
        };
        let only_text = self
            .result
            .content
            .iter()
            .all(|part| matches!(part, ContentPart::Text { .. }));
        let outcome = cut_around(
            &mut self.result,
            self.added,
            self.bound,
            limit.filter(|_| only_text),
            self.refusal,
            save,
        );
        FinishedResult {
            result: self.result,
            cut: outcome.cut,
            replaced: self.replaced,
            data_changed: self.data_changed,
            data_checked: !self.data_unseen,
            fits_host: outcome.fits_host,
            saved: outcome.saved,
        }
    }

    /// Whether every hook saw all of the text that is here now, so that a file
    /// may hold it.
    fn has_whole_text(&self) -> bool {
        self.bound.is_none() && !self.hook_skipped
    }

    /// Finish a [`Self::refusal`] that the runner hands to its host rendered,
    /// as [`cut_refusal_for_host_rendered_checked`] does without hooks:
    /// `render` turns the final message into the text the host receives, and
    /// `limit` applies to that. When no prefix of the refusal's own text fits,
    /// the message is the text hooks added and the note; without added text it
    /// is what that function falls back to.
    ///
    /// On a result that isn't a refusal, `render` isn't used and `limit`
    /// applies as the `failed` limit of [`Self::finish_for_host`].
    pub fn finish_refusal_rendered(
        self,
        limit: &HostErrorLimit,
        render: impl Fn(&str) -> String,
    ) -> FinishedResult {
        self.finish_message(limit, render, None)
    }

    /// Finish as [`Self::finish_refusal_rendered`] does and save the whole
    /// message of a cut refusal with `save`
    /// ([Saving the whole text](Self#saving-the-whole-text)). The longer note
    /// counts toward `limit`, rendered like the rest of the message.
    pub fn finish_refusal_rendered_saving(
        self,
        limit: &HostErrorLimit,
        render: impl Fn(&str) -> String,
        save: impl FnOnce(&str) -> Option<SavedOutput>,
    ) -> FinishedResult {
        let mut save = Some(save);
        self.finish_message(
            limit,
            render,
            Some(&mut |text| save.take().and_then(|save| save(text))),
        )
    }

    fn finish_message(
        self,
        limit: &HostErrorLimit,
        render: impl Fn(&str) -> String,
        save: Option<Save<'_>>,
    ) -> FinishedResult {
        if !self.refusal {
            return self.finish_content(Some(limit), None, save);
        }
        let save = save.filter(|_| self.has_whole_text());
        let mut result = self.result;
        let added = self.added.into_iter().next().unwrap_or_default();
        let mut message = match result.content.pop() {
            Some(ContentPart::Text { text }) => text,
            _ => String::new(),
        };
        let whole = save.is_some().then(|| message.clone());
        let (mut cut, mut fits_host) = if added.is_empty() && self.bound.is_none() {
            cut_refusal_for_host_rendered_checked(&mut message, limit, &render)
        } else {
            cut_hooked_refusal(&mut message, &added, self.bound, limit, &render)
        };
        let mut saved = None;
        if let (Some(_), Some(save), Some(own)) = (cut, save, whole) {
            if let Some((file, text, with_file)) = save_refusal(&own, &added, limit, render, save) {
                message = text;
                (cut, fits_host, saved) = (Some(with_file), true, Some(file));
            }
        }
        result.content.push(ContentPart::text(message));
        FinishedResult {
            result,
            cut,
            replaced: self.replaced,
            data_changed: self.data_changed,
            data_checked: !self.data_unseen,
            fits_host,
            saved,
        }
    }

    /// Apply [`without_second_version`], keeping `added` in step with the
    /// parts that stay.
    fn drop_second_version(&mut self) {
        if !self.replaced {
            return;
        }
        let mut parts = self.result.content.iter();
        self.added.retain(|_| {
            matches!(
                parts.next(),
                Some(ContentPart::Text { .. } | ContentPart::Image(_))
            )
        });
        let mut result = std::mem::replace(&mut self.result, ToolResult::new(Vec::new()));
        // Data that is still here was seen by every hook that replaced text.
        let data = result.structured_content.take();
        self.result = without_second_version(result, true);
        self.result.structured_content = data;
    }
}

/// [`cut_refusal_for_host_rendered_checked`] for a message that hooks added
/// text to, or that the hook bound already cut.
fn cut_hooked_refusal(
    message: &mut String,
    added: &Added,
    bound: Option<ResultCut>,
    limit: &HostErrorLimit,
    render: impl Fn(&str) -> String,
) -> (Option<ResultCut>, bool) {
    let fits = |text: &str| limit.unit.measure(&render(text)) <= limit.max;
    let with_note = |kept: &str, cut: &ResultCut| message_with(added, kept, cut_note(cut));
    let own = ResultCut::new(result::text_lines(message), message.len());
    if within_limits(own.bytes_omitted, own.lines_omitted) {
        let whole = match &bound {
            Some(cut) => with_note(message, cut),
            None => added.around(message),
        };
        if fits(&whole) {
            *message = whole;
            return (bound, true);
        }
    }
    let all = bound.unwrap_or(ResultCut::new(0, 0)).plus(own);
    let kept = rendered_refusal_prefix(message, all, |kept, cut| fits(&with_note(kept, cut)));
    if let Some((keep, cut)) = kept {
        *message = with_note(&message[..keep], &cut);
        return (Some(cut), true);
    }
    *message = with_note("", &all);
    if added.is_empty() && !fits(message) {
        *message = format!("{REFUSAL_TOO_LONG}\n{message}");
    }
    let fits_host = fits(message);
    (Some(all), fits_host)
}

/// A refusal's message as it is stored: what is kept of its own text, with the
/// text hooks added around it, and then the note.
fn message_with(added: &Added, kept: &str, note: String) -> String {
    let text = added.around(kept);
    let note = note_after(&text, note);
    text + &note
}

/// Save the whole message of a cut refusal and cut it again with the note that
/// names the file. Returns the file, the message and what it leaves out.
/// `None` when nothing was saved, or when not even the longer note alone fits
/// the host's limit; the file is then removed again.
fn save_refusal(
    own: &str,
    added: &Added,
    limit: &HostErrorLimit,
    render: impl Fn(&str) -> String,
    save: Save<'_>,
) -> Option<(SavedOutput, String, ResultCut)> {
    let whole = added.around(own);
    let saved = save(&whole)?;
    let long_lines = saved_output::has_long_line(&whole);
    let with_note = |kept: &str, cut: &ResultCut| {
        let note = cut_note_saved(cut, &saved.path, saved.until, long_lines);
        message_with(added, kept, note)
    };
    let fits = |text: &str| limit.unit.measure(&render(text)) <= limit.max;
    let all = ResultCut::new(result::text_lines(own), own.len());
    let (keep, cut) = rendered_refusal_prefix(own, all, |kept, cut| fits(&with_note(kept, cut)))
        .unwrap_or((0, all));
    let message = with_note(&own[..keep], &cut);
    if fits(&message) {
        return Some((saved, message, cut));
    }
    // No note names the file. If removing it fails, the runner's next cleaning
    // still finds it.
    let _ = saved.remove();
    None
}

/// A result after its last hook and the cut: the only form of it that a
/// runner stores and shows. Receipts and digests are made from it.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct FinishedResult {
    /// The result as it is stored. Its text parts hold the text hooks added,
    /// and its last text part ends with the note when there's a `cut`.
    pub result: ToolResult,
    /// What was left out of the tool's own text, before the hooks and after
    /// them together: the facts to store with the result.
    pub cut: Option<ResultCut>,
    /// Whether a hook's `replace` changed the text. If so, drop every copy of
    /// the reply that you keep outside `result`.
    pub replaced: bool,
    /// Whether `structuredContent` is no longer what the tool sent: a hook
    /// changed or removed it, or it was left out. If so, drop every copy of it
    /// that you keep outside `result`.
    pub data_changed: bool,
    /// Whether every hook that was asked was sent the structured data and
    /// answered. An executor gives a program the data only then, and otherwise
    /// the text alone (step-transform §7).
    pub data_checked: bool,
    /// `false` only when the text hooks added and the note are over the host's
    /// limit by themselves, so the host will shorten the result.
    pub fits_host: bool,
    /// The file with the whole text, when the note names one.
    pub saved: Option<SavedOutput>,
}

impl FinishedResult {
    /// The final message of a [`HookedResult::refusal`].
    pub fn into_message(self) -> String {
        self.result
            .content
            .into_iter()
            .filter_map(|part| match part {
                ContentPart::Text { text } => Some(text),
                _ => None,
            })
            .collect()
    }
}

#[cfg(test)]
mod tests;
