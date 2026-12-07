//! What can go wrong, in words a person can act on. Tests match on `kind`; people read `Display`.

use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Not running from an installed copy: nothing to say.
    NotInstalled,
    /// This build carries no signing keys (or no feed): updating is off.
    Disabled,
    /// The install to replace could not be established as the running one.
    Identity,
    /// The saved attempt record is unreadable or unwritable; nothing is handed over.
    State,
    /// The feed is unsigned, signed by no trusted key, or signed for something else.
    Signature,
    /// The feed or package could not be reached, or was cut off.
    Unreachable,
    /// A feed entry for our pack is not what it claims to be, or the feed is not a feed.
    Malformed,
    /// A downloaded package does not match what the signed feed says.
    Package,
    /// The deadline ran out.
    Timeout,
    /// UpdateNix failed or did not finish.
    Apply,
    /// Anything else.
    Other,
}

#[derive(Debug)]
pub struct UpdateError {
    pub kind: Kind,
    pub msg: String,
}

impl UpdateError {
    pub fn new(kind: Kind, msg: impl Into<String>) -> UpdateError {
        UpdateError { kind, msg: msg.into() }
    }
}

impl fmt::Display for UpdateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.msg)
    }
}

impl std::error::Error for UpdateError {}

impl From<anyhow::Error> for UpdateError {
    fn from(e: anyhow::Error) -> Self {
        match e.downcast::<UpdateError>() {
            Ok(u) => u,
            Err(e) => UpdateError::new(Kind::Other, format!("{e:#}")),
        }
    }
}

pub type Result<T> = std::result::Result<T, UpdateError>;
