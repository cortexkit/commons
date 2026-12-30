use std::fmt;
use std::hash::{Hash, Hasher};

#[derive(Clone)]
pub struct Address {
    spelling: String,
    key: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum AddressError {
    TooLong,
    NotAnAddress,
}

impl AddressError {
    pub const fn code(self) -> &'static str {
        match self {
            Self::TooLong => "address_too_long",
            Self::NotAnAddress => "not_an_address",
        }
    }
}

impl fmt::Display for AddressError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

impl std::error::Error for AddressError {}

impl Address {
    /// Parse one bare address without rewriting or interpreting aliases.
    pub fn parse(input: &str) -> Result<Self, AddressError> {
        if input.len() > 100 {
            return Err(AddressError::TooLong);
        }
        let (local, domain) = input.split_once('@').ok_or(AddressError::NotAnAddress)?;
        let local_ok = local.split('.').all(|atom| {
            !atom.is_empty()
                && atom
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'+-/=^_`{|}~".contains(&b))
        });
        let domain_ok = domain.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        });
        if !local_ok || !domain_ok {
            return Err(AddressError::NotAnAddress);
        }
        Ok(Self {
            spelling: input.to_owned(),
            key: input.to_ascii_lowercase(),
        })
    }

    /// The original spelling, for display.
    pub fn as_str(&self) -> &str {
        &self.spelling
    }

    /// The whole ASCII-lowercase address, for equality and storage.
    pub fn key(&self) -> &str {
        &self.key
    }
}

impl PartialEq for Address {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
    }
}

impl Eq for Address {}

impl Hash for Address {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.key.hash(state);
    }
}

impl fmt::Debug for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Address(..)")
    }
}
