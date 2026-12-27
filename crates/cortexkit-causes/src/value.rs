//! Values on the wire.
//!
//! Types stand in the program's list, not on the wire. So a string on the wire
//! serves both `name` and `choice`, and an integer serves `count`, `size`,
//! `time` and `duration`. `Value` has one variant per wire form, with one
//! builder per type name of the table, and keeps any other JSON value in
//! `Value::Other` so a lenient read never loses or drops it silently.

use crate::grammar::{is_valid_option, is_valid_value_text};
use crate::{MAX_NAMES, MAX_SAFE_INTEGER};
use serde::de::Deserializer;
use serde::ser::Serializer;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value as JsonValue};
use std::collections::BTreeSet;

const MAX_CHOICES: usize = 20;

/// The value types a `cortexkit.causes/v1` list names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ValueType {
    Thing,
    Name,
    Names,
    Quote,
    Choice,
    Count,
    Size,
    Money,
    Time,
    Duration,
    Choices,
}

impl ValueType {
    pub const ALL: &[Self] = &[
        Self::Thing,
        Self::Name,
        Self::Names,
        Self::Quote,
        Self::Choice,
        Self::Choices,
        Self::Count,
        Self::Size,
        Self::Money,
        Self::Time,
        Self::Duration,
    ];

    /// The type name as it stands in the list's `"type"` member.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Thing => "thing",
            Self::Name => "name",
            Self::Names => "names",
            Self::Quote => "quote",
            Self::Choice => "choice",
            Self::Choices => "choices",
            Self::Count => "count",
            Self::Size => "size",
            Self::Money => "money",
            Self::Time => "time",
            Self::Duration => "duration",
        }
    }
}

impl std::fmt::Display for ValueType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A value in `Cause.values`, keyed by its value name.
///
/// Build with the constructors named after the table (`Value::name`,
/// `Value::thing`, `Value::money`, ...). Equality compares wire values: for
/// example `Value::choice("expired")` equals what reading `"expired"` from
/// JSON gives.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Value {
    /// Wire form `{id: string, name?: string}` (`thing`).
    Thing { id: String, name: Option<String> },
    /// Wire form `string` (`name` and `choice`).
    String(std::string::String),
    /// Wire form `{names: [string], total: integer}` (`names`).
    Names {
        names: Vec<std::string::String>,
        total: u64,
    },
    /// Wire form `{text: string, from?: string}` (`quote`).
    Quote {
        text: std::string::String,
        from: Option<std::string::String>,
    },
    /// Wire form `integer` (`count`, `size`, `time` and `duration`).
    Integer(u64),
    /// Wire form `{nanos: integer, currency: string}` (`money`).
    Money {
        nanos: u64,
        currency: std::string::String,
    },
    /// A JSON value that does not have one of the contract's wire forms,
    /// kept as it arrived by a lenient read. `check()` and `allows()` refuse it.
    Other(JsonValue),
    /// Wire form `{choices: [string], total: integer}` (`choices`).
    Choices { choices: Vec<String>, total: u64 },
}

impl Value {
    /// A `thing` value with only its id.
    pub fn thing(id: impl Into<String>) -> Self {
        Self::Thing {
            id: id.into(),
            name: None,
        }
    }

    /// A `thing` value with its id and a display `name` to fall back to.
    pub fn thing_named(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self::Thing {
            id: id.into(),
            name: Some(name.into()),
        }
    }

    /// A `name` value: a proper name without an id, shown as it is.
    pub fn name(text: impl Into<String>) -> Self {
        Self::String(text.into())
    }

    /// A `names` value: up to 20 names and the total count they come from.
    pub fn names<I, S>(names: I, total: u64) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self::Names {
            names: names.into_iter().map(Into::into).collect(),
            total,
        }
    }

    /// A `choices` value: 1 to 20 distinct words from the list's `options`
    /// and the total count they come from.
    pub fn choices<I, S>(choices: I, total: u64) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self::Choices {
            choices: choices.into_iter().map(Into::into).collect(),
            total,
        }
    }

    /// A `quote` value without `from`.
    pub fn quote(text: impl Into<String>) -> Self {
        Self::Quote {
            text: text.into(),
            from: None,
        }
    }

    /// A `quote` value with who said it in `from`.
    pub fn quote_from(text: impl Into<String>, from: impl Into<String>) -> Self {
        Self::Quote {
            text: text.into(),
            from: Some(from.into()),
        }
    }

    /// A `choice` value: one word from the list's `options`.
    pub fn choice(option: impl Into<String>) -> Self {
        Self::String(option.into())
    }

    /// A `count` value.
    pub fn count(number: u64) -> Self {
        Self::Integer(number)
    }

    /// A `size` value in bytes.
    pub fn size(bytes: u64) -> Self {
        Self::Integer(bytes)
    }

    /// A `money` value in billionths of `currency`'s unit.
    pub fn money(nanos: u64, currency: impl Into<String>) -> Self {
        Self::Money {
            nanos,
            currency: currency.into(),
        }
    }

    /// A `time` value: a moment as Unix time in milliseconds.
    pub fn time(unix_ms: u64) -> Self {
        Self::Integer(unix_ms)
    }

    /// A `duration` value in milliseconds.
    pub fn duration(ms: u64) -> Self {
        Self::Integer(ms)
    }

    /// Reads a JSON value without knowing its list type.
    ///
    /// Object shapes are told apart by their exact member names and member
    /// JSON kinds. A `choices` object must also meet the limits on its words
    /// and `total`. Unrecognized shapes become `Value::Other` (strings and
    /// unsigned integers always match `String` and `Integer`). Never fails and
    /// never panics.
    pub fn from_json(json: &JsonValue) -> Self {
        Self::from_known_json(json).unwrap_or_else(|| Self::Other(json.clone()))
    }

    /// Reads only the known forms, without copying unknown JSON subtrees.
    pub(crate) fn from_known_json(json: &JsonValue) -> Option<Self> {
        match json {
            JsonValue::String(s) => Some(Self::String(s.clone())),
            JsonValue::Number(n) => n.as_u64().map(Self::Integer),
            JsonValue::Object(map) => Self::thing_from_map(map)
                .or_else(|| Self::names_from_map(map))
                .or_else(|| Self::choices_from_map(map))
                .or_else(|| Self::quote_from_map(map))
                .or_else(|| Self::money_from_map(map)),
            _ => None,
        }
    }

    fn thing_from_map(map: &Map<String, JsonValue>) -> Option<Self> {
        if !map.keys().all(|k| k == "id" || k == "name") {
            return None;
        }
        let id = map.get("id")?.as_str()?.to_owned();
        let name = match map.get("name") {
            Some(v) => Some(v.as_str()?.to_owned()),
            None => None,
        };
        Some(Self::Thing { id, name })
    }

    fn names_from_map(map: &Map<String, JsonValue>) -> Option<Self> {
        if !map.keys().all(|k| k == "names" || k == "total") {
            return None;
        }
        let names = map
            .get("names")?
            .as_array()?
            .iter()
            .map(|item| item.as_str().map(str::to_owned))
            .collect::<Option<Vec<_>>>()?;
        let total = map.get("total")?.as_u64()?;
        Some(Self::Names { names, total })
    }

    fn choices_from_map(map: &Map<String, JsonValue>) -> Option<Self> {
        if !map.keys().all(|k| k == "choices" || k == "total") {
            return None;
        }
        let choices = map
            .get("choices")?
            .as_array()?
            .iter()
            .map(|item| item.as_str().map(str::to_owned))
            .collect::<Option<Vec<_>>>()?;
        let total = map.get("total")?.as_u64()?;
        let value = Self::Choices { choices, total };
        value.content_error().ok()?;
        Some(value)
    }

    fn quote_from_map(map: &Map<String, JsonValue>) -> Option<Self> {
        if !map.keys().all(|k| k == "text" || k == "from") {
            return None;
        }
        let text = map.get("text")?.as_str()?.to_owned();
        let from = match map.get("from") {
            Some(v) => Some(v.as_str()?.to_owned()),
            None => None,
        };
        Some(Self::Quote { text, from })
    }

    fn money_from_map(map: &Map<String, JsonValue>) -> Option<Self> {
        if !map.keys().all(|k| k == "nanos" || k == "currency") {
            return None;
        }
        let nanos = map.get("nanos")?.as_u64()?;
        let currency = map.get("currency")?.as_str()?.to_owned();
        Some(Self::Money { nanos, currency })
    }

    /// The wire form as `serde_json::Value`. Never panics.
    pub fn to_json(&self) -> JsonValue {
        match self {
            Self::Thing { id, name } => {
                let mut map = Map::new();
                map.insert("id".to_owned(), JsonValue::String(id.clone()));
                if let Some(name) = name {
                    map.insert("name".to_owned(), JsonValue::String(name.clone()));
                }
                JsonValue::Object(map)
            }
            Self::String(text) => JsonValue::String(text.clone()),
            Self::Names { names, total } => {
                let mut map = Map::new();
                map.insert(
                    "names".to_owned(),
                    JsonValue::Array(names.iter().cloned().map(JsonValue::String).collect()),
                );
                map.insert("total".to_owned(), JsonValue::from(*total));
                JsonValue::Object(map)
            }
            Self::Choices { choices, total } => {
                let mut map = Map::new();
                map.insert(
                    "choices".to_owned(),
                    JsonValue::Array(choices.iter().cloned().map(JsonValue::String).collect()),
                );
                map.insert("total".to_owned(), JsonValue::from(*total));
                JsonValue::Object(map)
            }
            Self::Quote { text, from } => {
                let mut map = Map::new();
                map.insert("text".to_owned(), JsonValue::String(text.clone()));
                if let Some(from) = from {
                    map.insert("from".to_owned(), JsonValue::String(from.clone()));
                }
                JsonValue::Object(map)
            }
            Self::Integer(n) => JsonValue::from(*n),
            Self::Money { nanos, currency } => {
                let mut map = Map::new();
                map.insert("currency".to_owned(), JsonValue::String(currency.clone()));
                map.insert("nanos".to_owned(), JsonValue::from(*nanos));
                JsonValue::Object(map)
            }
            Self::Other(value) => value.clone(),
        }
    }

    /// Whether this value's wire form is the form that `value_type` uses.
    pub(crate) fn has_type(&self, value_type: ValueType) -> bool {
        match value_type {
            ValueType::Thing => matches!(self, Self::Thing { .. }),
            ValueType::Name | ValueType::Choice => matches!(self, Self::String(_)),
            ValueType::Names => matches!(self, Self::Names { .. }),
            ValueType::Choices => matches!(self, Self::Choices { .. }),
            ValueType::Quote => matches!(self, Self::Quote { .. }),
            ValueType::Count | ValueType::Size | ValueType::Time | ValueType::Duration => {
                matches!(self, Self::Integer(_))
            }
            ValueType::Money => matches!(self, Self::Money { .. }),
        }
    }

    /// Checks the value's own rules that hold without a list: string lengths
    /// and control characters, integer range, and list counts and totals.
    pub(crate) fn content_error(&self) -> Result<(), &'static str> {
        match self {
            Self::Thing { id, name } => {
                if !is_valid_value_text(id) {
                    return Err("thing id must be 1 to 400 characters without control characters");
                }
                if let Some(name) = name {
                    if !is_valid_value_text(name) {
                        return Err(
                            "thing name must be 1 to 400 characters without control characters",
                        );
                    }
                }
                Ok(())
            }
            Self::String(text) => {
                if is_valid_value_text(text) {
                    Ok(())
                } else {
                    Err("value string must be 1 to 400 characters without control characters")
                }
            }
            Self::Names { names, total } => {
                if names.len() > MAX_NAMES {
                    return Err("names holds at most 20 names");
                }
                if *total > MAX_SAFE_INTEGER {
                    return Err("names total exceeds 2^53 - 1");
                }
                if *total < names.len() as u64 {
                    return Err("names total is smaller than the number of names shown");
                }
                if names.iter().any(|name| !is_valid_value_text(name)) {
                    return Err("each name must be 1 to 400 characters without control characters");
                }
                Ok(())
            }
            Self::Choices { choices, total } => {
                if !(1..=MAX_CHOICES).contains(&choices.len()) {
                    return Err("choices holds 1 to 20 words");
                }
                if *total > MAX_SAFE_INTEGER {
                    return Err("choices total exceeds 2^53 - 1");
                }
                if *total < choices.len() as u64 {
                    return Err("choices total is smaller than the number of words shown");
                }
                let mut seen = BTreeSet::new();
                for word in choices {
                    if !is_valid_option(word) {
                        return Err(
                            "each choice must be 1 to 400 characters without control characters",
                        );
                    }
                    if !seen.insert(word) {
                        return Err("each choice can appear only once");
                    }
                }
                Ok(())
            }
            Self::Quote { text, from } => {
                if !is_valid_value_text(text) {
                    return Err(
                        "quote text must be 1 to 400 characters without control characters",
                    );
                }
                if let Some(from) = from {
                    if !is_valid_value_text(from) {
                        return Err(
                            "quote from must be 1 to 400 characters without control characters",
                        );
                    }
                }
                Ok(())
            }
            Self::Integer(n) => {
                if *n <= MAX_SAFE_INTEGER {
                    Ok(())
                } else {
                    Err("integer value exceeds 2^53 - 1")
                }
            }
            Self::Money { nanos, currency } => {
                if *nanos > MAX_SAFE_INTEGER {
                    return Err("money nanos exceeds 2^53 - 1");
                }
                if !is_valid_value_text(currency) {
                    return Err(
                        "money currency must be 1 to 400 characters without control characters",
                    );
                }
                Ok(())
            }
            Self::Other(_) => Err("value does not have one of the contract's wire forms"),
        }
    }

    /// The first word not in `options`, for `choice` and `choices` values.
    pub(crate) fn choice_not_in_options(&self, options: &[String]) -> Option<&str> {
        match self {
            Self::String(word) if !options.contains(word) => Some(word),
            Self::Choices { choices, .. } => choices
                .iter()
                .find(|word| !options.contains(word))
                .map(String::as_str),
            _ => None,
        }
    }
}

impl Serialize for Value {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.to_json().serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Value {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let json = JsonValue::deserialize(deserializer)?;
        Ok(Self::from_json(&json))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn all_builders_have_contract_wire_forms() {
        let cases = [
            (Value::thing("p-1"), json!({"id": "p-1"})),
            (
                Value::thing_named("p-1", "Plan one"),
                json!({"id": "p-1", "name": "Plan one"}),
            ),
            (Value::name("notes.txt"), json!("notes.txt")),
            (
                Value::names(["a", "b"], 5),
                json!({"names": ["a", "b"], "total": 5}),
            ),
            (Value::quote("busy"), json!({"text": "busy"})),
            (
                Value::quote_from("busy", "operator"),
                json!({"text": "busy", "from": "operator"}),
            ),
            (Value::choice("expired"), json!("expired")),
            (
                Value::choices(["see_calendar", "send_email"], 3),
                json!({"choices": ["see_calendar", "send_email"], "total": 3}),
            ),
            (Value::count(3), json!(3)),
            (Value::size(1024), json!(1024)),
            (
                Value::money(12_500_000_000, "USD"),
                json!({"nanos": 12_500_000_000u64, "currency": "USD"}),
            ),
            (Value::time(1_700_000_000_000), json!(1_700_000_000_000u64)),
            (Value::duration(250), json!(250)),
        ];
        for (value, expected_json) in cases {
            assert_eq!(value.to_json(), expected_json);
            assert_eq!(value.content_error(), Ok(()));
            assert_eq!(
                serde_json::to_value(&value).expect("to value"),
                expected_json
            );
            let encoded = serde_json::to_string(&value).expect("serialize");
            let decoded: Value = serde_json::from_str(&encoded).expect("deserialize");
            assert_eq!(decoded, value, "round-trip of {expected_json}");
            assert_eq!(Value::from_json(&expected_json), value);
        }
        assert_eq!(ValueType::ALL.len(), 11);
        for ty in ValueType::ALL {
            assert_eq!(ty.as_str(), serde_json::to_value(ty).expect("type json"));
        }
    }

    #[test]
    fn out_of_range_integer_keeps_wire_form_but_fails_content_check() {
        let input = json!(9_007_199_254_740_992u64);
        let value = Value::from_json(&input);
        assert_eq!(value, Value::Integer(9_007_199_254_740_992));
        assert!(value.content_error().is_err());
        assert_eq!(value.to_json(), input);
        assert_eq!(
            serde_json::from_str::<Value>(&input.to_string()).expect("parse"),
            value
        );
    }

    #[test]
    fn choices_read_at_most_twenty_words() {
        let mut words: Vec<_> = (0..20).map(|i| format!("word_{i}")).collect();
        let input = json!({"choices": words, "total": 20});
        assert_eq!(Value::from_json(&input), Value::choices(words.clone(), 20));

        words.push("word_20".into());
        assert_invalid_choices(&words, 21);
    }

    #[test]
    fn choices_read_each_word_only_once() {
        assert_invalid_choices(&["send_email", "see_calendar", "send_email"], 3);
    }

    #[test]
    fn choices_read_total_at_least_the_number_of_words() {
        assert_invalid_choices(&["see_calendar", "send_email"], 1);
    }

    #[test]
    fn choices_read_only_valid_words_and_safe_integers() {
        assert_invalid_choices(&[] as &[&str], 1);
        assert_invalid_choices(&[""], 1);
        assert_invalid_choices(&["see\ncalendar"], 1);
        assert_invalid_choices(&["x".repeat(401)], 1);
        assert_invalid_choices(&["send_email"], 9_007_199_254_740_992);

        let input = json!({"choices": ["send_email"], "total": 9_007_199_254_740_991u64});
        assert_eq!(
            Value::from_json(&input),
            Value::choices(["send_email"], 9_007_199_254_740_991)
        );
    }

    fn assert_invalid_choices(words: &[impl AsRef<str>], total: u64) {
        let words: Vec<_> = words.iter().map(AsRef::as_ref).collect();
        let input = json!({"choices": words, "total": total});
        let decoded: Value = serde_json::from_value(input.clone()).expect("lenient read");
        assert_eq!(decoded, Value::Other(input), "invalid choices were read");
        assert!(Value::choices(words, total).content_error().is_err());
    }

    #[test]
    fn malformed_json_values_become_other_and_survive() {
        let inputs = [
            json!(null),
            json!(true),
            json!(-1),
            json!(1.5),
            json!([1, 2]),
            json!({"id": 5}),
            json!({"id": "x", "name": null}),
            json!({"id": "x", "extra": 1}),
            json!({"nanos": "12", "currency": "USD"}),
            json!({"names": ["a", 3], "total": 1}),
            json!({"choices": ["a", 3], "total": 2}),
            json!({"choices": ["a"], "total": 1, "extra": true}),
            json!({"choices": ["a"]}),
            json!({"text": "a", "from": 4}),
        ];
        for input in inputs {
            let value = Value::from_json(&input);
            assert!(matches!(value, Value::Other(_)), "{input} -> {value:?}");
            assert!(value.content_error().is_err());
            assert_eq!(value.to_json(), input);
            assert_eq!(
                serde_json::from_str::<Value>(&input.to_string()).expect("parse"),
                value
            );
        }
    }

    #[test]
    fn content_rules_catch_bad_lengths_and_ranges() {
        assert!(Value::name("").content_error().is_err());
        assert!(Value::name("x".repeat(401)).content_error().is_err());
        assert!(Value::money(MAX_SAFE_INTEGER + 1, "USD")
            .content_error()
            .is_err());
        assert!(Value::count(MAX_SAFE_INTEGER).content_error().is_ok());
        assert!(Value::names(["a", "b"], 1).content_error().is_err());
        assert!(Value::names(vec!["a"; 21], 21).content_error().is_err());
        assert!(Value::names(Vec::<String>::new(), 0)
            .content_error()
            .is_ok());
        assert!(Value::thing("id").content_error().is_ok());
    }
}
