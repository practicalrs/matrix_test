//! Identity as entered by the user at login.
//!
//! An authenticated identity is not redefined here: the SDK's
//! `SessionMeta` already carries it as `OwnedUserId` and `OwnedDeviceId`.

use std::fmt;
use std::str::FromStr;

use matrix_sdk::ruma::{OwnedUserId, UserId};
use thiserror::Error;

/// The username given to `login`: either a bare localpart (`alice`), which
/// the homeserver completes with its own server name, or a full user ID
/// (`@alice:matrix.localhost`). The server name is never guessed from the
/// homeserver URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoginIdentifier {
    Localpart(String),
    UserId(OwnedUserId),
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum LoginIdentifierError {
    #[error("username is empty")]
    Empty,
    #[error("username contains whitespace or control characters")]
    InvalidCharacters,
    #[error("a localpart must not contain `:`; give a full user ID like `@alice:example.org`")]
    LocalpartWithServer,
    #[error("invalid user ID: {0}")]
    UserId(#[from] matrix_sdk::ruma::IdParseError),
}

impl LoginIdentifier {
    /// The value sent as the `m.id.user` identifier.
    pub fn as_str(&self) -> &str {
        match self {
            Self::Localpart(localpart) => localpart,
            Self::UserId(user_id) => user_id.as_str(),
        }
    }
}

impl FromStr for LoginIdentifier {
    type Err = LoginIdentifierError;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        if input.is_empty() {
            return Err(LoginIdentifierError::Empty);
        }
        if input.starts_with('@') {
            return Ok(Self::UserId(UserId::parse(input)?));
        }
        // Light checks only: the homeserver decides which localparts exist.
        if input.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(LoginIdentifierError::InvalidCharacters);
        }
        if input.contains(':') {
            return Err(LoginIdentifierError::LocalpartWithServer);
        }
        Ok(Self::Localpart(input.to_owned()))
    }
}

impl fmt::Display for LoginIdentifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// What the homeserver said when asked who a restored access token belongs
/// to (`/account/whoami`). A restored session is built from local data
/// alone, so this is the only check that the token still works.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AccessTokenStatus {
    /// The token is valid and belongs to the saved user.
    Accepted,
    /// The token is valid but the homeserver names another user.
    DifferentUser(OwnedUserId),
    /// The homeserver rejected the token (`M_UNKNOWN_TOKEN`).
    Rejected,
    /// The check itself failed (network, server error); details are logged.
    Unverified,
}

#[cfg(test)]
mod tests {
    use super::*;
    use matrix_sdk::ruma::owned_user_id;

    #[test]
    fn parses_localpart_and_user_id() {
        assert_eq!(
            "alice".parse::<LoginIdentifier>().unwrap(),
            LoginIdentifier::Localpart("alice".to_owned())
        );
        let full: LoginIdentifier = "@alice:matrix.localhost".parse().unwrap();
        assert_eq!(
            full,
            LoginIdentifier::UserId(owned_user_id!("@alice:matrix.localhost"))
        );
        assert_eq!(full.as_str(), "@alice:matrix.localhost");
    }

    #[test]
    fn rejects_invalid_input() {
        assert_eq!(
            "".parse::<LoginIdentifier>(),
            Err(LoginIdentifierError::Empty)
        );
        assert_eq!(
            "al ice".parse::<LoginIdentifier>(),
            Err(LoginIdentifierError::InvalidCharacters)
        );
        assert_eq!(
            "alice:matrix.localhost".parse::<LoginIdentifier>(),
            Err(LoginIdentifierError::LocalpartWithServer)
        );
        assert!(matches!(
            "@alice".parse::<LoginIdentifier>(),
            Err(LoginIdentifierError::UserId(_))
        ));
    }
}
