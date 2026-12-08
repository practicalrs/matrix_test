//! The homeserver's base URL.
//!
//! This is where the client sends HTTP requests. It is not the Matrix server
//! name (the part after `:` in `@alice:matrix.localhost`), which Ruma
//! represents as `OwnedServerName`; the two often differ.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use thiserror::Error;
use url::Url;

/// A validated homeserver base URL: `http` or `https`, with a host, without
/// credentials, query or fragment. A path prefix is kept, for homeservers
/// that are not served at `/`. Plain HTTP is allowed (the local development
/// homeserver uses it); see [`HomeserverUrl::is_insecure_remote`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct HomeserverUrl(Url);

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum HomeserverUrlError {
    #[error("not a valid URL: {0}")]
    Parse(#[from] url::ParseError),
    #[error("scheme must be http or https, not `{0}`")]
    UnsupportedScheme(String),
    #[error("missing host")]
    MissingHost,
    #[error("must not contain a username or password")]
    EmbeddedCredentials,
    #[error("must not contain a query string")]
    Query,
    #[error("must not contain a fragment")]
    Fragment,
}

impl HomeserverUrl {
    pub fn parse(input: &str) -> Result<Self, HomeserverUrlError> {
        Self::try_from(Url::parse(input)?)
    }

    /// The underlying URL.
    pub fn as_url(&self) -> &Url {
        &self.0
    }

    pub fn as_str(&self) -> &str {
        self.0.as_str()
    }

    /// True for plain HTTP to a host that is not the local machine: requests,
    /// including the password at login, then travel unencrypted.
    pub fn is_insecure_remote(&self) -> bool {
        if self.0.scheme() != "http" {
            return false;
        }
        let local = match self.0.host() {
            Some(url::Host::Domain(d)) => d == "localhost" || d.ends_with(".localhost"),
            Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
            Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
            None => false,
        };
        !local
    }
}

impl TryFrom<Url> for HomeserverUrl {
    type Error = HomeserverUrlError;

    fn try_from(url: Url) -> Result<Self, Self::Error> {
        match url.scheme() {
            "http" | "https" => {}
            other => return Err(HomeserverUrlError::UnsupportedScheme(other.to_owned())),
        }
        if url.host().is_none() {
            return Err(HomeserverUrlError::MissingHost);
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err(HomeserverUrlError::EmbeddedCredentials);
        }
        if url.query().is_some() {
            return Err(HomeserverUrlError::Query);
        }
        if url.fragment().is_some() {
            return Err(HomeserverUrlError::Fragment);
        }
        Ok(Self(url))
    }
}

impl TryFrom<String> for HomeserverUrl {
    type Error = HomeserverUrlError;

    fn try_from(input: String) -> Result<Self, Self::Error> {
        Self::parse(&input)
    }
}

impl FromStr for HomeserverUrl {
    type Err = HomeserverUrlError;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        Self::parse(input)
    }
}

impl From<HomeserverUrl> for String {
    fn from(url: HomeserverUrl) -> Self {
        url.0.into()
    }
}

impl fmt::Display for HomeserverUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_local_http() {
        let url = HomeserverUrl::parse("http://localhost:8008").unwrap();
        // Normalized exactly as Phase 1 stored it.
        assert_eq!(url.as_str(), "http://localhost:8008/");
        assert!(!url.is_insecure_remote());
        assert!(
            !HomeserverUrl::parse("http://127.0.0.1:8008")
                .unwrap()
                .is_insecure_remote()
        );
        assert!(
            !HomeserverUrl::parse("http://matrix.localhost")
                .unwrap()
                .is_insecure_remote()
        );
    }

    #[test]
    fn accepts_https() {
        let url = HomeserverUrl::parse("https://matrix.example.org").unwrap();
        assert_eq!(url.to_string(), "https://matrix.example.org/");
        assert!(!url.is_insecure_remote());
    }

    #[test]
    fn flags_plain_http_to_remote_host() {
        assert!(
            HomeserverUrl::parse("http://matrix.example.org")
                .unwrap()
                .is_insecure_remote()
        );
    }

    #[test]
    fn keeps_path_prefix() {
        let url = HomeserverUrl::parse("https://example.org/matrix/").unwrap();
        assert_eq!(url.as_url().path(), "/matrix/");
        assert_eq!(url.as_str(), "https://example.org/matrix/");
    }

    #[test]
    fn rejects_missing_host() {
        assert!(matches!(
            HomeserverUrl::parse("http://"),
            Err(HomeserverUrlError::Parse(_))
        ));
        assert!(matches!(
            HomeserverUrl::parse("localhost:8008"),
            Err(HomeserverUrlError::UnsupportedScheme(_))
        ));
        assert!(matches!(
            HomeserverUrl::parse("matrix.localhost"),
            Err(HomeserverUrlError::Parse(_))
        ));
        assert!(HomeserverUrl::parse("").is_err());
    }

    #[test]
    fn rejects_unsupported_scheme() {
        for bad in ["ftp://localhost", "file:///tmp", "ws://localhost:8008"] {
            assert!(
                matches!(
                    HomeserverUrl::parse(bad),
                    Err(HomeserverUrlError::UnsupportedScheme(_))
                ),
                "{bad}"
            );
        }
    }

    #[test]
    fn rejects_credentials() {
        for bad in ["http://user:pw@localhost", "https://user@example.org"] {
            assert_eq!(
                HomeserverUrl::parse(bad),
                Err(HomeserverUrlError::EmbeddedCredentials),
                "{bad}"
            );
        }
        // The error message does not repeat the credentials.
        let msg = HomeserverUrl::parse("http://user:hunter2@localhost")
            .unwrap_err()
            .to_string();
        assert!(!msg.contains("hunter2"));
    }

    #[test]
    fn rejects_query_and_fragment() {
        assert_eq!(
            HomeserverUrl::parse("https://example.org/?a=b"),
            Err(HomeserverUrlError::Query)
        );
        assert_eq!(
            HomeserverUrl::parse("https://example.org/#x"),
            Err(HomeserverUrlError::Fragment)
        );
    }

    #[test]
    fn serialization_round_trip() {
        let url = HomeserverUrl::parse("http://localhost:8008/").unwrap();
        let json = serde_json::to_string(&url).unwrap();
        assert_eq!(json, r#""http://localhost:8008/""#);
        let back: HomeserverUrl = serde_json::from_str(&json).unwrap();
        assert_eq!(back, url);
        assert!(serde_json::from_str::<HomeserverUrl>(r#""ftp://x""#).is_err());
    }
}
