use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

use crate::output::valid_sentence;
use crate::wire::{frame, present, shape, unsigned, Object};

const SCHEMA: &str = "ck.doctor-fix-progress/v1";
const MAX_LINE: usize = 2 * 1024;

/// A module's best-effort update while a repair is running.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[non_exhaustive]
pub struct FixProgress {
    schema: &'static str,
    sentence: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    done: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    of: Option<u64>,
}

impl FixProgress {
    pub(crate) fn new(sentence: &str, counts: Option<(u64, u64)>) -> Option<Self> {
        if !valid_sentence(sentence, 200) || counts.is_some_and(|(done, of)| of == 0 || done > of) {
            return None;
        }
        Some(Self {
            schema: SCHEMA,
            sentence: sentence.to_owned(),
            done: counts.map(|(done, _)| done),
            of: counts.map(|(_, of)| of),
        })
    }

    pub fn sentence(&self) -> &str {
        &self.sentence
    }

    /// Completed and total work, if the module supplied both.
    pub fn counts(&self) -> Option<(u64, u64)> {
        self.done.zip(self.of)
    }

    fn decode(line: &[u8]) -> Option<Self> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Wire {
            schema: String,
            sentence: String,
            #[serde(default, deserialize_with = "present")]
            done: Option<Box<RawValue>>,
            #[serde(default, deserialize_with = "present")]
            of: Option<Box<RawValue>>,
        }

        let Object(wire): Object<Wire> = shape(frame(line).ok()?).ok()?;
        if wire.schema != SCHEMA {
            return None;
        }
        let counts = match (wire.done, wire.of) {
            (None, None) => None,
            (Some(done), Some(of)) => Some((
                unsigned(&done, u64::MAX).ok()?,
                unsigned(&of, u64::MAX).ok()?,
            )),
            _ => return None,
        };
        Self::new(&wire.sentence, counts)
    }
}

/// Frame LF-terminated updates without retaining a long stderr line or
/// interpreting a suffix of it as a new update.
#[derive(Default)]
pub(crate) struct Lines {
    partial: Vec<u8>,
    discarding: bool,
}

impl Lines {
    pub(crate) fn take(&mut self, bytes: &[u8], mut step: impl FnMut(FixProgress)) {
        for piece in bytes.split_inclusive(|&byte| byte == b'\n') {
            let line_end = piece.strip_suffix(b"\n");
            let part = line_end.unwrap_or(piece);
            if self.partial.len() + part.len() > MAX_LINE {
                self.discarding = true;
                self.partial.clear();
            }
            if !self.discarding {
                self.partial.extend_from_slice(part);
            }
            if line_end.is_some() {
                if !self.discarding {
                    if let Some(update) = FixProgress::decode(&self.partial) {
                        step(update);
                    }
                }
                self.discarding = false;
                self.partial.clear();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str =
        r#"{"schema":"ck.doctor-fix-progress/v1","sentence":"Reading…","done":3,"of":5}"#;

    #[test]
    fn fix_progress_requires_strict_shape_and_valid_text_and_counts() {
        assert_eq!(
            FixProgress::decode(GOOD.as_bytes()).unwrap().counts(),
            Some((3, 5))
        );
        let no_counts = GOOD.replace(",\"done\":3,\"of\":5", "");
        assert_eq!(
            FixProgress::decode(no_counts.as_bytes()).unwrap().counts(),
            None
        );
        for invalid in [
            GOOD.replace("/v1", "/v2"),
            GOOD.replace(",\"of\":5", ""),
            GOOD.replace(",\"done\":3", ""),
            GOOD.replace(":3", ":6"),
            GOOD.replace(":5", ":0"),
            GOOD.replace(":3", ":null"),
            GOOD.replace(":5", ":null"),
            GOOD.replace(":3", ":-0"),
            GOOD.replace(":3", ":3.0"),
            GOOD.replace(":3", ":3e0"),
            GOOD.replace(":5", ":18446744073709551616"),
            GOOD.replace(":3", ":3,\"done\":3"),
            GOOD.replace(":3", ":3,\"other\":1"),
            GOOD.replace("Reading…", ""),
            GOOD.replace("Reading…", &"é".repeat(201)),
            GOOD.replace("Reading…", r"Reading\nmore"),
            GOOD.replace("Reading…", r"Reading\u2029more"),
            GOOD.replace("Reading…", "Email person@example.com"),
            format!("{GOOD} {GOOD}"),
        ] {
            assert!(
                FixProgress::decode(invalid.as_bytes()).is_none(),
                "{invalid}"
            );
        }
        let max = GOOD
            .replace("Reading…", &"é".repeat(200))
            .replace(":5", ":18446744073709551615");
        assert_eq!(
            FixProgress::decode(max.as_bytes()).unwrap().counts(),
            Some((3, u64::MAX))
        );
        assert!(FixProgress::new("Reading…", Some((0, 0))).is_none());
    }

    #[test]
    fn fix_progress_frames_lf_and_discards_the_entire_oversize_line() {
        let mut lines = Lines::default();
        let mut steps = Vec::new();
        lines.take(b"not json\n", |step| steps.push(step));
        lines.take(&[b' '; 2048], |step| steps.push(step));
        lines.take(GOOD.as_bytes(), |step| steps.push(step));
        lines.take(b"\n", |step| steps.push(step));
        assert!(steps.is_empty());
        let exact = format!("{GOOD}{}", " ".repeat(2048 - GOOD.len()));
        lines.take(exact.as_bytes(), |step| steps.push(step));
        assert!(steps.is_empty(), "a partial line isn't a step");
        lines.take(b"\n", |step| steps.push(step));
        assert_eq!(steps.len(), 1);
        for part in GOOD.as_bytes().chunks(3) {
            lines.take(part, |step| steps.push(step));
        }
        lines.take(b"\n", |step| steps.push(step));
        assert_eq!(steps.len(), 2);
        assert_eq!(steps[0], steps[1]);
    }
}
