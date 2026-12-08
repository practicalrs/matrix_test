//! Synchronization position and mode.

use std::fmt;

use serde::{Deserialize, Serialize};
use thiserror::Error;

const MAX_LEN: usize = 4096;

/// A `next_batch` token from a `/sync` response: where the next sync
/// resumes.
///
/// The token is opaque. It is never parsed, normalized or built from other
/// values: it only comes from a sync response or from the session file, and
/// only goes back to the SDK. The SDK's own `config::SyncToken` is a request
/// option, not a storable value, so this type exists alongside it.
///
/// `Debug` hides the value and there is no `Display`, so it stays out of
/// logs (the access-token-like value would let anyone resume the stream).
///
/// Deserialization does not validate: a bad saved checkpoint must not make
/// the whole session file unreadable. Call [`SyncToken::check`] before use.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SyncToken(String);

/// Why a token cannot be sent. These are transport constraints (it goes in
/// a query parameter), not assumptions about the token's contents.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum SyncTokenError {
    #[error("the sync token is empty")]
    Empty,
    #[error("the sync token is too long")]
    TooLong,
    #[error("the sync token contains invalid characters")]
    InvalidCharacters,
}

impl SyncToken {
    /// Wraps the `next_batch` value of a sync response.
    pub fn from_sync_response(next_batch: String) -> Self {
        Self(next_batch)
    }

    /// Checks that the token can be sent back to the homeserver: non-empty,
    /// printable ASCII without whitespace, of reasonable length.
    pub fn check(&self) -> Result<(), SyncTokenError> {
        if self.0.is_empty() {
            Err(SyncTokenError::Empty)
        } else if self.0.len() > MAX_LEN {
            Err(SyncTokenError::TooLong)
        } else if !self.0.bytes().all(|b| b.is_ascii_graphic()) {
            Err(SyncTokenError::InvalidCharacters)
        } else {
            Ok(())
        }
    }

    /// The raw token, for handing to the SDK's sync request.
    pub fn into_request_value(self) -> String {
        self.0
    }
}

impl fmt::Debug for SyncToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SyncToken(<redacted>)")
    }
}

/// Whether a sync started from a saved checkpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncMode {
    /// No checkpoint: the homeserver sends the full current state.
    Initial,
    /// Resumed from the saved checkpoint: only changes since then.
    Incremental,
}

impl SyncMode {
    pub fn of(token: Option<&SyncToken>) -> Self {
        match token {
            Some(_) => Self::Incremental,
            None => Self::Initial,
        }
    }
}

impl fmt::Display for SyncMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Initial => "initial",
            Self::Incremental => "incremental",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn token(s: &str) -> SyncToken {
        SyncToken::from_sync_response(s.to_owned())
    }

    #[test]
    fn serializes_as_plain_string() {
        let t = token("s72594_4483_1934");
        let json = serde_json::to_string(&t).unwrap();
        assert_eq!(json, r#""s72594_4483_1934""#);
        let back: SyncToken = serde_json::from_str(&json).unwrap();
        assert_eq!(back, t);
    }

    #[test]
    fn contents_are_preserved_without_normalization() {
        // Arbitrary formats, case and punctuation survive a round trip.
        for raw in [
            "s72594_4483_1934",
            "MjAyNi0xMi0wOFQxNjo=",
            "t1-ABC~def.GHI_jkl",
            "S1_2_3",
        ] {
            let json = serde_json::to_string(&token(raw)).unwrap();
            assert_eq!(json, format!("\"{raw}\""));
            let back: SyncToken = serde_json::from_str(&json).unwrap();
            assert_eq!(back.check(), Ok(()));
            assert_eq!(back.into_request_value(), raw);
        }
    }

    #[test]
    fn equality() {
        assert_eq!(token("a"), token("a"));
        assert_ne!(token("a"), token("A"));
        assert_ne!(token("a"), token("a "));
    }

    #[test]
    fn deserialization_accepts_unusable_tokens_and_check_rejects_them() {
        for (raw, err) in [
            ("", SyncTokenError::Empty),
            ("has space", SyncTokenError::InvalidCharacters),
            ("line\nbreak", SyncTokenError::InvalidCharacters),
        ] {
            let t: SyncToken = serde_json::from_value(serde_json::json!(raw)).unwrap();
            assert_eq!(t.check(), Err(err), "{raw:?}");
        }
        assert_eq!(
            token(&"x".repeat(4097)).check(),
            Err(SyncTokenError::TooLong)
        );
    }

    #[test]
    fn debug_hides_value() {
        let out = format!("{:?}", token("s123_secret_batch"));
        assert!(!out.contains("s123_secret_batch"));
    }

    #[test]
    fn mode_follows_checkpoint() {
        assert_eq!(SyncMode::of(None), SyncMode::Initial);
        assert_eq!(SyncMode::of(Some(&token("t"))), SyncMode::Incremental);
    }
}
