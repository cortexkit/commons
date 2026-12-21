use std::collections::BTreeMap;

use crate::TrustError;

pub(crate) type Object = BTreeMap<String, Value>;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Value {
    Null,
    Bool(bool),
    Number(u64),
    String(String),
    Array(Vec<Value>),
    Object(Object),
}

pub(crate) fn parse(bytes: &[u8]) -> Result<Value, TrustError> {
    let text = std::str::from_utf8(bytes).map_err(|_| TrustError::InvalidUtf8)?;
    if text.starts_with('\u{feff}') {
        return Err(TrustError::ByteOrderMark);
    }
    let mut parser = Parser(bytes);
    let value = parser.value(0)?;
    if !parser.whitespace().is_empty() {
        return Err(TrustError::InvalidJson);
    }
    Ok(value)
}

struct Parser<'a>(&'a [u8]);

impl<'a> Parser<'a> {
    fn whitespace(&mut self) -> &'a [u8] {
        while matches!(self.0.first(), Some(b' ' | b'\t' | b'\r' | b'\n')) {
            self.0 = &self.0[1..];
        }
        self.0
    }

    fn take(&mut self, prefix: &[u8]) -> bool {
        if let Some(rest) = self.0.strip_prefix(prefix) {
            self.0 = rest;
            true
        } else {
            false
        }
    }

    fn expect(&mut self, prefix: &[u8]) -> Result<(), TrustError> {
        self.take(prefix)
            .then_some(())
            .ok_or(TrustError::InvalidJson)
    }

    fn value(&mut self, depth: u8) -> Result<Value, TrustError> {
        match self.whitespace().first() {
            Some(b'{' | b'[') if depth == 16 => Err(TrustError::NestingLimit),
            Some(b'{') => self.object(depth + 1),
            Some(b'[') => self.array(depth + 1),
            Some(b'"') => self.string().map(Value::String),
            Some(b'n') if self.take(b"null") => Ok(Value::Null),
            Some(b't') if self.take(b"true") => Ok(Value::Bool(true)),
            Some(b'f') if self.take(b"false") => Ok(Value::Bool(false)),
            Some(b'1'..=b'9') => self.number(),
            Some(b'-' | b'0') => Err(TrustError::InvalidNumber),
            _ => Err(TrustError::InvalidJson),
        }
    }

    fn object(&mut self, depth: u8) -> Result<Value, TrustError> {
        self.expect(b"{")?;
        let mut object = Object::new();
        self.whitespace();
        if !self.take(b"}") {
            loop {
                self.whitespace();
                let key = self.string()?;
                self.whitespace();
                self.expect(b":")?;
                // Compare decoded names: an escaped spelling is not a second member.
                if object.contains_key(&key) {
                    return Err(TrustError::DuplicateMember);
                }
                object.insert(key, self.value(depth)?);
                self.whitespace();
                if self.take(b"}") {
                    break;
                }
                self.expect(b",")?;
            }
        }
        Ok(Value::Object(object))
    }

    fn array(&mut self, depth: u8) -> Result<Value, TrustError> {
        self.expect(b"[")?;
        let mut array = Vec::new();
        self.whitespace();
        if !self.take(b"]") {
            loop {
                array.push(self.value(depth)?);
                self.whitespace();
                if self.take(b"]") {
                    break;
                }
                self.expect(b",")?;
            }
        }
        Ok(Value::Array(array))
    }

    fn string(&mut self) -> Result<String, TrustError> {
        if self.0.first() != Some(&b'"') {
            return Err(TrustError::InvalidJson);
        }
        let mut escaped = false;
        for (index, &byte) in self.0.iter().enumerate().skip(1) {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                let (token, rest) = self.0.split_at(index + 1);
                self.0 = rest;
                // Let serde validate escapes, control characters, and surrogate pairs.
                return serde_json::from_slice(token).map_err(|_| TrustError::InvalidJson);
            }
        }
        Err(TrustError::InvalidJson)
    }

    fn number(&mut self) -> Result<Value, TrustError> {
        // Even opaque cutoffs may only contain exact, interoperable JSON integers.
        // Inspect the token before conversion so an exponent or fraction cannot round.
        let length = self
            .0
            .iter()
            .take_while(|byte| byte.is_ascii_digit())
            .count();
        let (token, rest) = self.0.split_at(length);
        if matches!(rest.first(), Some(b'.' | b'e' | b'E')) {
            return Err(TrustError::InvalidNumber);
        }
        self.0 = rest;
        std::str::from_utf8(token)
            .expect("ASCII number")
            .parse::<u64>()
            .ok()
            .filter(|&value| value <= MAX_SEQUENCE)
            .map(Value::Number)
            .ok_or(TrustError::InvalidNumber)
    }
}

pub(crate) const MAX_SEQUENCE: u64 = 9_007_199_254_740_991;

pub(crate) fn positive_integer(value: Value) -> Option<u64> {
    match value {
        Value::Number(value) => Some(value),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escaped_member_names_are_decoded_before_duplicate_checks() {
        assert_eq!(parse(br#""\uD83D\uDE00""#), Ok(Value::String("😀".into())));
        assert_eq!(
            parse(r#"{"😀":1,"\uD83D\uDE00":2}"#.as_bytes()),
            Err(TrustError::DuplicateMember)
        );
        assert_eq!(parse(br#""\uD800\uD800""#), Err(TrustError::InvalidJson));
    }
}
