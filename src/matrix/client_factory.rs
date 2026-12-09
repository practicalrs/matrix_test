//! Building `matrix_sdk::Client`s backed by a persistent SQLite store.

use std::path::Path;
use std::time::{Duration, Instant};

use matrix_sdk::config::RequestConfig;
use matrix_sdk::store::RoomLoadSettings;
use matrix_sdk::{Client, ClientBuildError};

use super::session::PersistedClientSession;
use crate::domain::{HomeserverUrl, StorePassphrase};
use crate::error::{AppError, Result};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const REQUEST_RETRIES: usize = 2;
/// Retries for long-running commands (`sync watch`). The SDK backs off
/// exponentially from 0.5 s, capped at 60 s per wait, so 10 attempts ride
/// out an outage of roughly three minutes before the error is reported.
const PERSISTENT_REQUEST_RETRIES: usize = 10;
/// Upper bound on waiting for the SDK's encryption setup after a restore.
const E2EE_SETUP_WAIT: Duration = Duration::from_secs(10);

pub struct MatrixClientFactory;

/// How hard the SDK retries failed requests (network errors, 429, 5xx).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RetryPolicy {
    /// A few quick retries: for one-shot commands, which should fail fast.
    #[default]
    Short,
    /// Exponential backoff over a few minutes: for `sync watch`, so a
    /// homeserver restart does not end the session.
    Persistent,
}

impl RetryPolicy {
    fn retry_limit(self) -> usize {
        match self {
            Self::Short => REQUEST_RETRIES,
            Self::Persistent => PERSISTENT_REQUEST_RETRIES,
        }
    }
}

impl MatrixClientFactory {
    /// Builds a client for `homeserver_url` using the encrypted SQLite store
    /// at `store_path`. No session is attached.
    pub async fn build(
        homeserver_url: &HomeserverUrl,
        store_path: &Path,
        store_passphrase: &StorePassphrase,
    ) -> Result<Client> {
        Self::build_with(
            homeserver_url,
            store_path,
            store_passphrase,
            RetryPolicy::Short,
        )
        .await
    }

    async fn build_with(
        homeserver_url: &HomeserverUrl,
        store_path: &Path,
        store_passphrase: &StorePassphrase,
        retry: RetryPolicy,
    ) -> Result<Client> {
        tracing::info!(homeserver = %homeserver_url, store = %store_path.display(), "client initialization started");
        let client = Client::builder()
            .homeserver_url(homeserver_url.as_str())
            .sqlite_store(store_path, Some(store_passphrase.expose_secret()))
            .request_config(
                RequestConfig::new()
                    .timeout(REQUEST_TIMEOUT)
                    .retry_limit(retry.retry_limit()),
            )
            .build()
            .await
            .map_err(|e| map_build_error(e, homeserver_url, store_path))?;
        Ok(client)
    }

    /// Checks that the homeserver answers the unauthenticated
    /// `/_matrix/client/versions` endpoint.
    pub async fn check_homeserver(client: &Client) -> Result<()> {
        let url = client.homeserver();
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
        Self::restore_with(persisted, RetryPolicy::Short).await
    }

    /// Like `restore`, with a chosen retry policy.
    pub async fn restore_with(
        persisted: &PersistedClientSession,
        retry: RetryPolicy,
    ) -> Result<Client> {
        let started = Instant::now();
        let client = Self::build_with(
            &persisted.homeserver_url,
            &persisted.sdk_store_path,
            &persisted.sdk_store_passphrase,
            retry,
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
                    expected: expected.clone(),
                    actual: other.map(ToOwned::to_owned),
                });
            }
        }

        // `restore_session` starts encryption setup (backups, recovery) in a
        // background task that reads the SQLite store. Let it finish before
        // the command runs, so a short command does not exit while that task
        // is still using the store.
        if tokio::time::timeout(
            E2EE_SETUP_WAIT,
            client.encryption().wait_for_e2ee_initialization_tasks(),
        )
        .await
        .is_err()
        {
            tracing::warn!("encryption setup is still running; continuing without it");
        }

        tracing::info!(
            user_id = %expected,
            device_id = %persisted.matrix_session.meta.device_id,
            duration_ms = started.elapsed().as_millis(),
            "session restoration successful"
        );
        Ok(client)
    }
}

fn map_build_error(
    err: ClientBuildError,
    homeserver_url: &HomeserverUrl,
    store_path: &Path,
) -> AppError {
    match err {
        ClientBuildError::Url(e) => AppError::HomeserverUrlRejected {
            url: homeserver_url.clone(),
            source: Box::new(e),
        },
        ClientBuildError::SqliteStore(e) => AppError::StoreOpen {
            path: store_path.to_owned(),
            source: Box::new(e),
        },
        ClientBuildError::Http(e) => AppError::HomeserverUnreachable {
            url: homeserver_url.as_url().clone(),
            source: Box::new(e),
        },
        other => AppError::StoreOpen {
            path: store_path.to_owned(),
            source: Box::new(other),
        },
    }
}
