//! Building `matrix_sdk::Client`s backed by a persistent SQLite store.

use std::path::Path;
use std::time::Duration;

use matrix_sdk::config::RequestConfig;
use matrix_sdk::store::RoomLoadSettings;
use matrix_sdk::{Client, ClientBuildError};
use url::Url;

use super::session::PersistedClientSession;
use crate::error::{AppError, Result};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const REQUEST_RETRIES: usize = 2;

pub struct MatrixClientFactory;

impl MatrixClientFactory {
    /// Builds a client for `homeserver_url` using the encrypted SQLite store
    /// at `store_path`. No session is attached.
    pub async fn build(
        homeserver_url: &str,
        store_path: &Path,
        store_passphrase: &str,
    ) -> Result<Client> {
        tracing::info!(homeserver = homeserver_url, store = %store_path.display(), "client initialization started");
        let client = Client::builder()
            .homeserver_url(homeserver_url)
            .sqlite_store(store_path, Some(store_passphrase))
            .request_config(
                RequestConfig::new()
                    .timeout(REQUEST_TIMEOUT)
                    .retry_limit(REQUEST_RETRIES),
            )
            .build()
            .await
            .map_err(|e| map_build_error(e, homeserver_url, store_path))?;
        Ok(client)
    }

    /// Checks that the homeserver answers the unauthenticated
    /// `/_matrix/client/versions` endpoint.
    pub async fn check_homeserver(client: &Client) -> Result<()> {
        let url = client.homeserver().to_string();
        client
            .fetch_server_versions(Some(RequestConfig::short_retry()))
            .await
            .map_err(|e| AppError::HomeserverUnreachable {
                url: url.clone(),
                source: Box::new(e),
            })?;
        tracing::info!(homeserver = %url, "homeserver connection successful");
        Ok(())
    }

    /// Rebuilds the client from persisted metadata, opening the same store
    /// with the same passphrase, and restores the Matrix session into it.
    pub async fn restore(persisted: &PersistedClientSession) -> Result<Client> {
        let client = Self::build(
            &persisted.homeserver_url,
            &persisted.sdk_store_path,
            &persisted.sdk_store_passphrase,
        )
        .await?;

        client
            .matrix_auth()
            .restore_session(
                persisted.matrix_session.clone(),
                RoomLoadSettings::default(),
            )
            .await
            .map_err(|e| AppError::SessionRestore(Box::new(e)))?;

        let expected = &persisted.matrix_session.meta.user_id;
        match client.user_id() {
            Some(actual) if actual == expected => {}
            other => {
                return Err(AppError::SessionMismatch {
                    expected: expected.to_string(),
                    actual: other.map_or_else(|| "<none>".to_owned(), |u| u.to_string()),
                });
            }
        }
        tracing::info!(user_id = %expected, "session restoration successful");
        Ok(client)
    }
}

/// Validates a user-supplied homeserver URL and returns it normalized.
pub fn parse_homeserver_url(input: &str) -> Result<String> {
    let invalid = |reason: &str| AppError::InvalidHomeserverUrl {
        url: input.to_owned(),
        reason: reason.to_owned(),
    };
    let url = Url::parse(input).map_err(|e| invalid(&e.to_string()))?;
    match url.scheme() {
        "https" => {}
        "http" => {
            let local = match url.host() {
                Some(url::Host::Domain(d)) => d == "localhost" || d.ends_with(".localhost"),
                Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
                Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
                None => false,
            };
            if !local {
                tracing::warn!(homeserver = %url, "using plain HTTP to a non-local homeserver; credentials are sent unencrypted");
            }
        }
        _ => return Err(invalid("scheme must be http or https")),
    }
    if url.host().is_none() {
        return Err(invalid("missing host"));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(invalid("must not contain credentials"));
    }
    Ok(url.to_string())
}

fn map_build_error(err: ClientBuildError, homeserver_url: &str, store_path: &Path) -> AppError {
    match err {
        ClientBuildError::Url(e) => AppError::InvalidHomeserverUrl {
            url: homeserver_url.to_owned(),
            reason: e.to_string(),
        },
        ClientBuildError::SqliteStore(e) => AppError::StoreOpen {
            path: store_path.to_owned(),
            source: Box::new(e),
        },
        ClientBuildError::Http(e) => AppError::HomeserverUnreachable {
            url: homeserver_url.to_owned(),
            source: Box::new(e),
        },
        other => AppError::StoreOpen {
            path: store_path.to_owned(),
            source: Box::new(other),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_and_normalizes_urls() {
        assert_eq!(
            parse_homeserver_url("http://localhost:8008").unwrap(),
            "http://localhost:8008/"
        );
        assert_eq!(
            parse_homeserver_url("https://matrix.example.org").unwrap(),
            "https://matrix.example.org/"
        );
    }

    #[test]
    fn rejects_bad_urls() {
        for bad in [
            "localhost:8008",
            "matrix.localhost",
            "ftp://localhost",
            "http://user:pw@localhost",
            "",
        ] {
            assert!(
                matches!(
                    parse_homeserver_url(bad),
                    Err(AppError::InvalidHomeserverUrl { .. })
                ),
                "accepted {bad:?}"
            );
        }
    }
}
