use crate::error::{Error, Result};
use crate::handle::Handle;
use serde::{Deserialize, Serialize};
use std::fmt;

/// One iMessage recipient or a group of recipients.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Destination {
    handles: Vec<Handle>,
}

impl Destination {
    pub fn direct(handle: Handle) -> Self {
        Self {
            handles: vec![handle],
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        let parts: Vec<&str> = raw
            .split(',')
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .collect();
        if parts.is_empty() {
            return Err(Error::InvalidHandle(
                "destination is empty; use a phone number, email, or comma-separated group".into(),
            ));
        }
        let mut handles = Vec::new();
        for part in parts {
            let handle = Handle::parse(part)?;
            if !handles.contains(&handle) {
                handles.push(handle);
            }
        }
        Ok(Self { handles })
    }

    pub fn handles(&self) -> &[Handle] {
        &self.handles
    }

    pub fn primary(&self) -> &Handle {
        &self.handles[0]
    }

    pub fn is_group(&self) -> bool {
        self.handles.len() > 1
    }

    pub fn contains(&self, handle: &Handle) -> bool {
        self.handles.iter().any(|item| item == handle)
    }

    /// Stable local chat id. A single handle keeps its own value.
    pub fn chat_id(&self) -> String {
        if self.handles.len() == 1 {
            self.handles[0].chat_id()
        } else {
            let mut ids: Vec<_> = self.handles.iter().map(Handle::chat_id).collect();
            ids.sort();
            format!("group:{}", ids.join(","))
        }
    }

    /// Comma-separated URI list accepted by `imsg send`.
    pub fn uri_csv(&self) -> String {
        self.handles
            .iter()
            .map(Handle::uri)
            .collect::<Vec<_>>()
            .join(",")
    }
}

impl fmt::Display for Destination {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let label = self
            .handles
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        f.write_str(&label)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_group_and_keeps_stable_chat_id() {
        let dest = Destination::parse("bob@example.com, +1 555 123 4567").unwrap();
        assert!(dest.is_group());
        assert_eq!(dest.chat_id(), "group:+15551234567,bob@example.com");
        assert_eq!(dest.uri_csv(), "mailto:bob@example.com,tel:+15551234567");
    }
}
