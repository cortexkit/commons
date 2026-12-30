use std::fmt;
use unicode_normalization::{char::is_combining_mark, UnicodeNormalization};

#[derive(Clone, Eq, PartialEq)]
pub struct SubjectFilter {
    spelling: String,
    normalized: String,
}

impl fmt::Debug for SubjectFilter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SubjectFilter(..)")
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum SubjectError {
    Blank,
    TooLong,
    ControlCharacter,
}

impl SubjectError {
    pub const fn code(self) -> &'static str {
        match self {
            Self::Blank => "blank_subject_filter",
            Self::TooLong => "subject_too_long",
            Self::ControlCharacter => "subject_control_character",
        }
    }
}

impl fmt::Display for SubjectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

impl std::error::Error for SubjectError {}

fn normalize(text: &str) -> String {
    // Use scalar lowercase to avoid changing sigma based on surrounding text. Fold
    // final sigma to ordinary sigma so either lowercase spelling matches capitals.
    text.nfc()
        .flat_map(char::to_lowercase)
        .map(|c| if c == 'ς' { 'σ' } else { c })
        .nfc()
        .collect()
}

impl SubjectFilter {
    pub fn parse(input: &str) -> Result<Self, SubjectError> {
        if input.chars().take(257).count() > 256 {
            return Err(SubjectError::TooLong);
        }
        if input.chars().any(char::is_control) {
            return Err(SubjectError::ControlCharacter);
        }
        if input.chars().all(char::is_whitespace) {
            return Err(SubjectError::Blank);
        }
        Ok(Self {
            spelling: input.to_owned(),
            normalized: normalize(input),
        })
    }

    /// The accepted filter text, before normalization.
    pub fn as_str(&self) -> &str {
        &self.spelling
    }

    /// Match a literal normalized substring of a decoded, unfolded Subject.
    pub fn matches(&self, decoded_subject: Option<&str>) -> bool {
        let Some(subject) = decoded_subject else {
            return false;
        };
        let normalized = normalize(subject);
        let advance = self
            .normalized
            .chars()
            .next()
            .expect("nonblank filter")
            .len_utf8();
        let mut rest = normalized.as_str();
        while let Some(start) = rest.find(&self.normalized) {
            let tail = &rest[start + self.normalized.len()..];
            // NFC composes accents where possible. Marks without a composed form
            // must not be dropped by accepting just the prefix before the mark.
            if !tail.starts_with(is_combining_mark) {
                return true;
            }
            // Move one scalar past the start so overlapping candidates are not lost.
            rest = &rest[start + advance..];
        }
        false
    }
}
