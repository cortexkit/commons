//! Shared string grammars from `CONTRACT.md`. All checks walk characters,
//! never byte slices, so non-ASCII input cannot panic.

use crate::{
    MAX_CODE_CHARS, MAX_GROUP_CHARS, MAX_MODULE_CHARS, MAX_VALUE_NAME_CHARS, MAX_VALUE_TEXT_CHARS,
};

/// `a-z`, `0-9` and `_`, the first a letter, 1 to 64 characters.
pub(crate) fn is_valid_code(text: &str) -> bool {
    is_lower_ident(text, MAX_CODE_CHARS)
}

/// Value names: `a-z`, `0-9` and `_`, the first a letter, 1 to 32 characters.
pub(crate) fn is_valid_value_name(text: &str) -> bool {
    is_lower_ident(text, MAX_VALUE_NAME_CHARS)
}

fn is_lower_ident(text: &str, max_chars: usize) -> bool {
    let mut chars = text.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !first.is_ascii_lowercase() {
        return false;
    }
    let mut count = 1;
    for ch in chars {
        count += 1;
        if count > max_chars || !(ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_') {
            return false;
        }
    }
    true
}

/// `module` and `owner`: `a-z`, `0-9` and `-`, 1 to 64 characters.
pub(crate) fn is_valid_module(text: &str) -> bool {
    if text.is_empty() {
        return false;
    }
    let mut count = 0;
    for ch in text.chars() {
        count += 1;
        if count > MAX_MODULE_CHARS
            || !(ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '-')
        {
            return false;
        }
    }
    true
}

/// A group string: non-blank, at most 64 characters, no control characters,
/// no leading or trailing whitespace. Unknown groups keep their spelling.
pub(crate) fn is_valid_group(text: &str) -> bool {
    !text.is_empty()
        && text.trim() == text
        && text.chars().count() <= MAX_GROUP_CHARS
        && !text.chars().any(char::is_control)
}

/// A string inside a value: 1 to 400 characters without control characters.
pub(crate) fn is_valid_value_text(text: &str) -> bool {
    !text.is_empty()
        && text.chars().count() <= MAX_VALUE_TEXT_CHARS
        && !text.chars().any(char::is_control)
}

/// `of` on a `thing` in a list: an open kind string, non-blank, at most 64
/// characters, without control characters or surrounding whitespace.
pub(crate) fn is_valid_thing_of(text: &str) -> bool {
    !text.is_empty()
        && text.trim() == text
        && text.chars().count() <= MAX_GROUP_CHARS
        && !text.chars().any(char::is_control)
}

/// `about` is one English line: non-blank, with no line breaks or control
/// characters.
pub(crate) fn is_valid_about(text: &str) -> bool {
    !text.trim().is_empty()
        && !text
            .chars()
            .any(|ch| ch.is_control() || matches!(ch, '\u{2028}' | '\u{2029}'))
}

/// An option word in `options` of a `choice` value definition.
pub(crate) fn is_valid_option(text: &str) -> bool {
    is_valid_value_text(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_grammar_boundaries() {
        assert!(is_valid_code("a"));
        assert!(is_valid_code("two_keys_stored"));
        assert!(is_valid_code(&"z".repeat(64)));
        assert!(!is_valid_code(""));
        assert!(!is_valid_code(&"z".repeat(65)));
        assert!(!is_valid_code("_private"));
        assert!(!is_valid_code("0two_keys"));
        assert!(!is_valid_code("Two_keys"));
        assert!(!is_valid_code("has-dash"));
        assert!(!is_valid_code("é"));
        assert!(!is_valid_code("é".repeat(64).as_str()));
    }

    #[test]
    fn value_name_grammar_boundaries() {
        assert!(is_valid_value_name("p"));
        assert!(is_valid_value_name(&"a".repeat(32)));
        assert!(!is_valid_value_name(&"a".repeat(33)));
        assert!(!is_valid_value_name("1count"));
        assert!(!is_valid_value_name(""));
    }

    #[test]
    fn module_grammar_boundaries() {
        assert!(is_valid_module("quota-reader-2"));
        assert!(is_valid_module("7zip")); // digits allowed first in module
        assert!(is_valid_module(&"a".repeat(64)));
        assert!(!is_valid_module(""));
        assert!(!is_valid_module(&"a".repeat(65)));
        assert!(!is_valid_module("under_score"));
        assert!(!is_valid_module("Upper"));
    }

    #[test]
    fn group_text_about_grammars() {
        assert!(is_valid_group("sign_in"));
        assert!(is_valid_group("future_group"));
        assert!(!is_valid_group(""));
        assert!(!is_valid_group(" "));
        assert!(!is_valid_group(" leading"));
        assert!(!is_valid_group("bad\ngroup"));
        assert!(is_valid_value_text("USD"));
        assert!(!is_valid_value_text(""));
        assert!(is_valid_value_text(&"é".repeat(400)));
        assert!(!is_valid_value_text(&"é".repeat(401)));
        assert!(!is_valid_value_text("line\nbreak"));
        assert!(!is_valid_value_text("nul\0byte"));
        assert!(is_valid_about(
            "The plan's five hours are over. Wait for the reset."
        ));
        assert!(!is_valid_about(""));
        assert!(!is_valid_about("   "));
        assert!(!is_valid_about("One line.\nSecond line."));
        assert!(!is_valid_about("One line.\u{2028}Second line."));
    }
}
