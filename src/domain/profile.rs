//! Local profile names.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use thiserror::Error;

const MAX_LEN: usize = 64;

/// The name of a local profile. It is also the name of the profile's
/// directory, so validation keeps it from escaping the profiles directory:
/// only ASCII letters, digits, `-` and `_` are allowed, which rules out path
/// separators, `.`/`..`, whitespace and control characters.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ProfileName(String);

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ProfileNameError {
    #[error("profile name is empty")]
    Empty,
    #[error("profile name is {len} characters long; the maximum is {MAX_LEN}")]
    TooLong { len: usize },
    #[error("profile name may only contain a-z, A-Z, 0-9, `-` and `_`")]
    InvalidCharacters,
}

impl ProfileName {
    pub fn as_str(&self) -> &str {
        &self.0
    }

    fn validate(name: &str) -> Result<(), ProfileNameError> {
        if name.is_empty() {
            Err(ProfileNameError::Empty)
        } else if name.len() > MAX_LEN {
            Err(ProfileNameError::TooLong { len: name.len() })
        } else if !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            Err(ProfileNameError::InvalidCharacters)
        } else {
            Ok(())
        }
    }
}

impl TryFrom<String> for ProfileName {
    type Error = ProfileNameError;

    fn try_from(name: String) -> Result<Self, Self::Error> {
        Self::validate(&name)?;
        Ok(Self(name))
    }
}

impl TryFrom<&str> for ProfileName {
    type Error = ProfileNameError;

    fn try_from(name: &str) -> Result<Self, Self::Error> {
        Self::validate(name)?;
        Ok(Self(name.to_owned()))
    }
}

impl FromStr for ProfileName {
    type Err = ProfileNameError;

    fn from_str(name: &str) -> Result<Self, Self::Err> {
        Self::try_from(name)
    }
}

impl From<ProfileName> for String {
    fn from(name: ProfileName) -> Self {
        name.0
    }
}

impl AsRef<str> for ProfileName {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ProfileName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_valid_names() {
        for good in [
            "alice",
            "bob",
            "default",
            "alice-dev_2",
            "A",
            &"x".repeat(64),
        ] {
            let name = ProfileName::try_from(good).unwrap();
            assert_eq!(name.as_str(), good);
            assert_eq!(name.to_string(), good);
        }
    }

    #[test]
    fn rejects_empty() {
        assert_eq!(ProfileName::try_from(""), Err(ProfileNameError::Empty));
    }

    #[test]
    fn rejects_too_long() {
        assert_eq!(
            ProfileName::try_from("x".repeat(65)),
            Err(ProfileNameError::TooLong { len: 65 })
        );
    }

    #[test]
    fn rejects_invalid_characters() {
        for bad in ["alice bob", "ali\0ce", "al\tice", "zażółć", "a.b", "a:b"] {
            assert_eq!(
                ProfileName::try_from(bad),
                Err(ProfileNameError::InvalidCharacters),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn rejects_path_traversal() {
        for bad in [
            ".",
            "..",
            "../other-directory",
            "a/b",
            "/etc",
            "a\\b",
            "..\\x",
        ] {
            assert!(ProfileName::try_from(bad).is_err(), "accepted {bad:?}");
        }
    }

    #[test]
    fn serializes_as_plain_string() {
        let name = ProfileName::try_from("alice").unwrap();
        let json = serde_json::to_string(&name).unwrap();
        assert_eq!(json, r#""alice""#);
        let back: ProfileName = serde_json::from_str(&json).unwrap();
        assert_eq!(back, name);
    }

    #[test]
    fn deserialization_validates() {
        assert!(serde_json::from_str::<ProfileName>(r#""../x""#).is_err());
        assert!(serde_json::from_str::<ProfileName>(r#""""#).is_err());
    }
}
