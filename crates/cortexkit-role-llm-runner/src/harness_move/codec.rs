use std::collections::{btree_map, BTreeMap, HashMap, HashSet};
use std::fmt;
use std::io::{BufRead, Write};

use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde::{de::DeserializeOwned, Serialize};

use super::package::*;
use super::{valid_harness_name, FORMAT};

/// A package failure without any source-controlled text or underlying error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct CodecError {
    /// One-based package line. Header mismatches name line 1; an unresolved
    /// result names the line that declared it.
    pub line: u64,
    pub reason: ErrorReason,
}

impl fmt::Display for CodecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "history package line {}: {}",
            self.line,
            self.reason.as_str()
        )
    }
}

impl std::error::Error for CodecError {}

macro_rules! reasons {
    ($($kind:ident => $code:literal,)*) => {
        /// A content-free reason suitable for `harness_move_package_invalid`.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        #[non_exhaustive]
        pub enum ErrorReason { $($kind,)* }

        impl ErrorReason {
            /// Stable reason code with no package data.
            pub fn as_str(self) -> &'static str {
                match self { $(Self::$kind => $code,)* }
            }
        }
    };
}

reasons! {
    ReadFailed => "read_failed",
    WriteFailed => "write_failed",
    MissingHeader => "missing_header",
    InvalidLineEnding => "invalid_line_ending",
    MalformedLine => "malformed_line",
    UnsupportedFormat => "unsupported_format",
    InvalidHarness => "invalid_harness",
    InvalidSealedParts => "invalid_sealed_parts",
    EntryOrder => "entry_order",
    EntryBeyondThrough => "entry_beyond_through",
    ThroughMismatch => "through_mismatch",
    EntryCountMismatch => "entry_count_mismatch",
    MediaCountMismatch => "media_count_mismatch",
    MediaBytesMismatch => "media_bytes_mismatch",
    MediaBytesOverflow => "media_bytes_overflow",
    InvalidMediaReference => "invalid_media_reference",
    ConflictingMediaReference => "conflicting_media_reference",
    InvalidSignature => "invalid_signature",
    DuplicatePartId => "duplicate_part_id",
    DuplicateAttachmentId => "duplicate_attachment_id",
    ConflictingOutput => "conflicting_output",
    IncompleteOutput => "incomplete_output",
    OutputBytesMismatch => "output_bytes_mismatch",
    InvalidJsonOutput => "invalid_json_output",
    RunningResult => "running_result",
    IncompleteResultSlot => "incomplete_result_slot",
    ResultNotLater => "result_not_later",
    ResultBeyondThrough => "result_beyond_through",
    MissingResultTarget => "missing_result_target",
    DuplicateResultSlot => "duplicate_result_slot",
    ResultSlotOutOfRange => "result_slot_out_of_range",
    InvalidFacts => "invalid_facts",
    InvalidCompaction => "invalid_compaction",
    InvalidTagFloor => "invalid_tag_floor",
    InvalidSourceSession => "invalid_source_session",
    MissingSourceSession => "missing_source_session",
}

impl ErrorReason {
    pub(super) fn at(self, line: u64) -> CodecError {
        CodecError { line, reason: self }
    }
}

/// A streaming package reader. It retains one line buffer, distinct media
/// metadata and the outstanding result references, not the history rows.
/// Entries are provisional until [`Decoder::finish`] succeeds.
pub struct Decoder<R> {
    reader: R,
    header: Header,
    validator: Validator,
    buf: Vec<u8>,
    lines: u64,
    eof: bool,
    error: Option<CodecError>,
}

impl<R: BufRead> Decoder<R> {
    /// Read and validate the first line.
    pub fn new(mut reader: R) -> Result<Self, CodecError> {
        let mut buf = Vec::new();
        let mut lines = 0;
        let header = read_line(&mut reader, &mut buf, &mut lines)?
            .ok_or_else(|| ErrorReason::MissingHeader.at(1))?;
        let validator = Validator::new(&header)?;
        Ok(Self {
            reader,
            header,
            validator,
            buf,
            lines,
            eof: false,
            error: None,
        })
    }

    pub fn header(&self) -> &Header {
        &self.header
    }

    /// Number of physical lines read so far, including the header.
    pub fn lines_read(&self) -> u64 {
        self.lines
    }

    /// Number of entries accepted so far, including rows with no parts.
    pub fn entries_read(&self) -> u64 {
        self.validator.entries
    }

    /// Read the next row and recover its original slots. `None` means EOF,
    /// not a valid package: call [`Self::finish`] to check the totals and cut.
    pub fn next_entry(&mut self) -> Result<Option<DecodedEntry>, CodecError> {
        if let Some(error) = self.error {
            return Err(error);
        }
        if self.eof {
            return Ok(None);
        }
        let next = self.read_entry();
        match next {
            Err(error) => self.error = Some(error),
            Ok(None) => self.eof = true,
            Ok(Some(_)) => {}
        }
        next
    }

    fn read_entry(&mut self) -> Result<Option<DecodedEntry>, CodecError> {
        let Some(entry) = read_line(&mut self.reader, &mut self.buf, &mut self.lines)? else {
            return Ok(None);
        };
        let slots = self.validator.entry(&self.header, &entry, self.lines)?;
        Ok(Some(DecodedEntry { entry, slots }))
    }

    /// Drain any unread rows and validate the complete package. Do not apply
    /// decoded history to a destination until this check succeeds.
    pub fn finish(mut self) -> Result<(), CodecError> {
        while self.next_entry()?.is_some() {}
        self.validator.finish(&self.header)
    }
}

fn read_line<R: BufRead, T: DeserializeOwned>(
    reader: &mut R,
    buf: &mut Vec<u8>,
    lines: &mut u64,
) -> Result<Option<T>, CodecError> {
    buf.clear();
    let line = *lines + 1;
    if reader
        .read_until(b'\n', buf)
        .map_err(|_| ErrorReason::ReadFailed.at(line))?
        == 0
    {
        return Ok(None);
    }
    *lines = line;
    let json = buf
        .strip_suffix(b"\n")
        .ok_or_else(|| ErrorReason::InvalidLineEnding.at(line))?;
    if json.ends_with(b"\r") {
        return Err(ErrorReason::InvalidLineEnding.at(line));
    }
    serde_json::from_slice(json)
        .map(Some)
        .map_err(|_| ErrorReason::MalformedLine.at(line))
}

/// A streaming package writer. A failed operation invalidates the package;
/// publish or retain the output only after [`Encoder::finish`] succeeds.
pub struct Encoder<W> {
    writer: W,
    header: Header,
    validator: Validator,
    lines: u64,
    error: Option<CodecError>,
}

impl<W: Write> Encoder<W> {
    /// Validate and write the first line.
    pub fn new(mut writer: W, header: Header) -> Result<Self, CodecError> {
        let validator = Validator::new(&header)?;
        write_line(&mut writer, &header, 1)?;
        Ok(Self {
            writer,
            header,
            validator,
            lines: 1,
            error: None,
        })
    }

    /// Number of complete lines written so far, including the header.
    pub fn lines_written(&self) -> u64 {
        self.lines
    }

    /// Number of complete entry lines written so far.
    pub fn entries_written(&self) -> u64 {
        self.lines - 1
    }

    /// Validate and write one row.
    pub fn write_entry(&mut self, entry: &Entry) -> Result<(), CodecError> {
        if let Some(error) = self.error {
            return Err(error);
        }
        let line = self.lines + 1;
        let result = self
            .validator
            .entry(&self.header, entry, line)
            .and_then(|_| match &entry.facts {
                Some(facts) if !facts.is_readable() => Err(ErrorReason::InvalidFacts.at(line)),
                _ => write_line(&mut self.writer, entry, line),
            });
        match result {
            Ok(()) => self.lines = line,
            Err(error) => self.error = Some(error),
        }
        result
    }

    /// Check the cut and totals, then flush and return the writer.
    pub fn finish(mut self) -> Result<W, CodecError> {
        if let Some(error) = self.error {
            return Err(error);
        }
        self.validator.finish(&self.header)?;
        self.writer
            .flush()
            .map_err(|_| ErrorReason::WriteFailed.at(self.lines))?;
        Ok(self.writer)
    }
}

fn write_line(
    writer: &mut impl Write,
    value: &impl Serialize,
    line: u64,
) -> Result<(), CodecError> {
    serde_json::to_writer(&mut *writer, value).map_err(|_| ErrorReason::WriteFailed.at(line))?;
    writer
        .write_all(b"\n")
        .map_err(|_| ErrorReason::WriteFailed.at(line))
}

struct PendingResult {
    call: CallOccurrence,
    line: u64,
}

#[derive(Default)]
struct Validator {
    entries: u64,
    last_ordinal: u64,
    reached_through: bool,
    media: HashMap<String, (String, u64, String)>,
    media_bytes: u64,
    pending: BTreeMap<u64, BTreeMap<u64, PendingResult>>,
}

impl Validator {
    fn new(header: &Header) -> Result<Self, CodecError> {
        if header.format != FORMAT {
            return Err(ErrorReason::UnsupportedFormat.at(1));
        }
        if !valid_harness_name(&header.source.harness) {
            return Err(ErrorReason::InvalidHarness.at(1));
        }
        if header.source.session.as_deref() == Some("") {
            return Err(ErrorReason::InvalidSourceSession.at(1));
        }
        if let Some(compaction) = &header.compaction {
            let view = compaction.view.as_ref().is_none_or(|view| view.is_object());
            if header.sealed.is_none()
                || compaction.provider.is_empty()
                || compaction.preset.is_empty()
                || !view
            {
                return Err(ErrorReason::InvalidCompaction.at(1));
            }
        }
        let mut validator = Self::default();
        if let Some(sealed) = &header.sealed {
            crate::sealed::check_parts(&sealed.parts)
                .map_err(|_| ErrorReason::InvalidSealedParts.at(1))?;
            // Without a part the package holds the chat from its first message.
            if let Some(part) = sealed.parts.last() {
                let border = &part.through;
                let given = border.tag_checkpoint;
                if header.tag_floor.is_some_and(|floor| floor < given) {
                    return Err(ErrorReason::InvalidTagFloor.at(1));
                }
                validator.last_ordinal = border.ordinal;
                validator.reached_through = header.entries == 0
                    && header.through.source_entry == border.ordinal
                    && header.through.mid == border.mid;
            }
        }
        Ok(validator)
    }

    fn entry(
        &mut self,
        header: &Header,
        entry: &Entry,
        line: u64,
    ) -> Result<Vec<OriginalSlot>, CodecError> {
        if entry.source_entry <= self.last_ordinal {
            return Err(ErrorReason::EntryOrder.at(line));
        }
        if entry.source_entry > header.through.source_entry {
            return Err(ErrorReason::EntryBeyondThrough.at(line));
        }
        if let Some((target, results)) = self.pending.first_key_value() {
            if *target < entry.source_entry {
                return Err(missing_target(results));
            }
        }
        let incoming = self.pending.remove(&entry.source_entry).unwrap_or_default();
        let slots = original_slots(entry.parts.len(), incoming).map_err(|why| why.at(line))?;
        let mut ids = HashSet::new();
        for part in &entry.parts {
            if !ids.insert(part.id()) {
                return Err(ErrorReason::DuplicatePartId.at(line));
            }
            check_signature(part.signature()).map_err(|why| why.at(line))?;
            match part {
                Part::File(file) => self.file(file.reference()).map_err(|why| why.at(line))?,
                Part::Tool(tool) => self
                    .tool(header, entry, tool, line)
                    .map_err(|why| why.at(line))?,
                _ => {}
            }
        }
        if (entry.facts.as_ref()).is_some_and(|facts| !facts.check(entry, &slots)) {
            return Err(ErrorReason::InvalidFacts.at(line));
        }
        self.reached_through = entry.source_entry == header.through.source_entry
            && entry.source_mid == header.through.mid;
        self.last_ordinal = entry.source_entry;
        self.entries += 1;
        Ok(slots)
    }

    fn tool(
        &mut self,
        header: &Header,
        entry: &Entry,
        tool: &ToolPart,
        line: u64,
    ) -> Result<(), ErrorReason> {
        let slot = tool.result_slot()?;
        let scalar_fields = tool.output.is_some()
            || tool.output_format.is_some()
            || tool.output_bytes.is_some()
            || tool.attachments.is_some();
        if tool.output_parts.is_some() && scalar_fields {
            return Err(ErrorReason::ConflictingOutput);
        }
        if tool.status == ToolStatus::Running
            && (scalar_fields
                || tool.output_parts.is_some()
                || tool.cut.is_some()
                || !tool.delivered.is_empty()
                || slot.is_some())
        {
            return Err(ErrorReason::RunningResult);
        }

        match (&tool.output, tool.output_format) {
            (Some(output), Some(format)) => {
                if tool
                    .output_bytes
                    .is_some_and(|bytes| bytes != output.len() as u64)
                {
                    return Err(ErrorReason::OutputBytesMismatch);
                }
                if format == OutputFormat::Json
                    && serde_json::from_str::<serde_json::Value>(output).is_err()
                {
                    return Err(ErrorReason::InvalidJsonOutput);
                }
            }
            (None, None) if tool.output_bytes.is_none() => {}
            _ => return Err(ErrorReason::IncompleteOutput),
        }

        let mut ids = HashSet::new();
        for attachment in tool.attachments.as_deref().unwrap_or_default() {
            let id = match attachment {
                Attachment::File(file) => {
                    check_signature(file.signature.as_ref())?;
                    self.file(file.reference())?;
                    &file.id
                }
                Attachment::Opaque(opaque) => {
                    check_signature(opaque.signature.as_ref())?;
                    &opaque.id
                }
            };
            if !ids.insert(id) {
                return Err(ErrorReason::DuplicateAttachmentId);
            }
        }
        for part in tool.output_parts.as_deref().unwrap_or_default() {
            if let ResultPart::File(file) = part {
                check_signature(file.signature.as_ref())?;
                self.file(file.reference())?;
            }
        }

        if let Some(slot) = slot {
            if slot.source_entry <= entry.source_entry {
                return Err(ErrorReason::ResultNotLater);
            }
            if slot.source_entry > header.through.source_entry {
                return Err(ErrorReason::ResultBeyondThrough);
            }
            let results = self.pending.entry(slot.source_entry).or_default();
            let btree_map::Entry::Vacant(result) = results.entry(slot.index) else {
                return Err(ErrorReason::DuplicateResultSlot);
            };
            result.insert(PendingResult {
                call: CallOccurrence {
                    source_entry: entry.source_entry,
                    part_id: tool.id.clone(),
                },
                line,
            });
        }
        Ok(())
    }

    fn file(
        &mut self,
        (reference, mime, bytes, sha256): (&str, &str, u64, &str),
    ) -> Result<(), ErrorReason> {
        if reference.is_empty()
            || !valid_mime(mime)
            || sha256.len() != 64
            || !sha256
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(ErrorReason::InvalidMediaReference);
        }
        if let Some((previous_mime, previous_bytes, previous_sha256)) = self.media.get(reference) {
            return if (
                previous_mime.as_str(),
                *previous_bytes,
                previous_sha256.as_str(),
            ) == (mime, bytes, sha256)
            {
                Ok(())
            } else {
                Err(ErrorReason::ConflictingMediaReference)
            };
        }
        self.media_bytes = self
            .media_bytes
            .checked_add(bytes)
            .ok_or(ErrorReason::MediaBytesOverflow)?;
        self.media.insert(
            reference.to_owned(),
            (mime.to_owned(), bytes, sha256.to_owned()),
        );
        Ok(())
    }

    fn finish(&self, header: &Header) -> Result<(), CodecError> {
        if let Some((_, results)) = self.pending.first_key_value() {
            return Err(missing_target(results));
        }
        for (condition, reason) in [
            (
                self.entries == header.entries,
                ErrorReason::EntryCountMismatch,
            ),
            (self.reached_through, ErrorReason::ThroughMismatch),
            (
                self.media.len() as u64 == header.media.count,
                ErrorReason::MediaCountMismatch,
            ),
            (
                self.media_bytes == header.media.bytes,
                ErrorReason::MediaBytesMismatch,
            ),
        ] {
            if !condition {
                return Err(reason.at(1));
            }
        }
        Ok(())
    }
}

fn original_slots(
    parts: usize,
    incoming: BTreeMap<u64, PendingResult>,
) -> Result<Vec<OriginalSlot>, ErrorReason> {
    let len = parts
        .checked_add(incoming.len())
        .ok_or(ErrorReason::ResultSlotOutOfRange)?;
    if incoming
        .last_key_value()
        .is_some_and(|(index, _)| *index >= len as u64)
    {
        return Err(ErrorReason::ResultSlotOutOfRange);
    }
    // Unique in-range result indexes leave exactly one position for each
    // non-result part. Filling those positions in order cannot leave a gap.
    let mut incoming = incoming.into_iter().peekable();
    let mut part_index = 0;
    Ok((0..len)
        .map(|index| {
            if incoming
                .peek()
                .is_some_and(|(slot, _)| *slot == index as u64)
            {
                let (_, result) = incoming.next().expect("peek found an incoming result");
                OriginalSlot::Result(result.call)
            } else {
                let slot = OriginalSlot::Part(part_index);
                part_index += 1;
                slot
            }
        })
        .collect())
}

fn missing_target(results: &BTreeMap<u64, PendingResult>) -> CodecError {
    ErrorReason::MissingResultTarget.at(results
        .first_key_value()
        .expect("a pending target has a result")
        .1
        .line)
}

fn valid_mime(mime: &str) -> bool {
    fn token(value: &str) -> bool {
        !value.is_empty()
            && value
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
    }
    mime.split_once('/')
        .is_some_and(|(major, minor)| token(major) && token(minor))
}

fn check_signature(signature: Option<&Signature>) -> Result<(), ErrorReason> {
    if let Some(signature) = signature {
        if signature.provider.is_empty()
            || signature.model.is_empty()
            || STANDARD.decode(&signature.data).is_err()
        {
            return Err(ErrorReason::InvalidSignature);
        }
    }
    Ok(())
}
