use crate::error::{Error, Result};
use serde::{Deserialize, Serialize};
use std::fmt;

/// An iMessage destination: an email address or a phone number.
#[derive(Clone, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
pub struct Handle {
    kind: HandleKind,
    value: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HandleKind {
    Email,
    Phone,
}

impl Handle {
    pub fn parse(raw: &str) -> Result<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(Error::InvalidHandle(
                "handle is empty; use a phone number or email".into(),
            ));
        }

        let without_scheme = trimmed
            .strip_prefix("mailto:")
            .or_else(|| trimmed.strip_prefix("MAILTO:"))
            .or_else(|| trimmed.strip_prefix("tel:"))
            .or_else(|| trimmed.strip_prefix("TEL:"))
            .unwrap_or(trimmed)
            .trim();

        if without_scheme.contains('@') {
            return Self::email(without_scheme);
        }
        Self::phone(without_scheme)
    }

    fn email(raw: &str) -> Result<Self> {
        let value = raw.trim().to_ascii_lowercase();
        let Some((local, domain)) = value.split_once('@') else {
            return Err(Error::InvalidHandle(format!("invalid email handle: {raw}")));
        };
        if local.is_empty()
            || domain.is_empty()
            || !domain.contains('.')
            || domain.starts_with('.')
            || domain.ends_with('.')
            || value.contains(' ')
            || value.matches('@').count() != 1
        {
            return Err(Error::InvalidHandle(format!(
                "invalid email handle: {raw}; example: alice@example.com"
            )));
        }
        Ok(Self {
            kind: HandleKind::Email,
            value,
        })
    }

    fn phone(raw: &str) -> Result<Self> {
        let mut digits = String::new();
        let mut saw_plus = false;
        for (i, ch) in raw.chars().enumerate() {
            match ch {
                '+' if i == 0 || (!saw_plus && digits.is_empty()) => saw_plus = true,
                '0'..='9' => digits.push(ch),
                ' ' | '-' | '(' | ')' | '.' => {}
                _ => {
                    return Err(Error::InvalidHandle(format!(
                        "invalid phone handle: {raw}; example: +15551234567"
                    )));
                }
            }
        }
        if !(8..=15).contains(&digits.len()) {
            return Err(Error::InvalidHandle(format!(
                "invalid phone handle: {raw}; use 8 to 15 digits, preferably with a country code"
            )));
        }
        Ok(Self {
            kind: HandleKind::Phone,
            value: format!("+{digits}"),
        })
    }

    pub fn kind(&self) -> HandleKind {
        self.kind
    }

    pub fn value(&self) -> &str {
        &self.value
    }

    /// URI form expected by iMessage clients: `mailto:` or `tel:`.
    pub fn uri(&self) -> String {
        match self.kind {
            HandleKind::Email => format!("mailto:{}", self.value),
            HandleKind::Phone => format!("tel:{}", self.value),
        }
    }

    /// Stable chat id used by the local store and API.
    pub fn chat_id(&self) -> String {
        self.value.clone()
    }
}

impl fmt::Display for Handle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_email_and_mailto() {
        let a = Handle::parse("Alice@Example.COM").unwrap();
        let b = Handle::parse("mailto:alice@example.com").unwrap();
        assert_eq!(a, b);
        assert_eq!(a.uri(), "mailto:alice@example.com");
        assert_eq!(a.kind(), HandleKind::Email);
    }

    #[test]
    fn parses_phone_punctuation_and_tel() {
        let a = Handle::parse("+1 (555) 123-4567").unwrap();
        let b = Handle::parse("tel:+15551234567").unwrap();
        assert_eq!(a, b);
        assert_eq!(a.uri(), "tel:+15551234567");
        assert_eq!(a.to_string(), "+15551234567");
    }

    #[test]
    fn rejects_garbage() {
        assert!(Handle::parse("").is_err());
        assert!(Handle::parse("not-a-handle").is_err());
        assert!(Handle::parse("alice@localhost").is_err());
        assert!(Handle::parse("123").is_err());
    }
}
