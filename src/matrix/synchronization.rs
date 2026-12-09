//! Synchronization through the Matrix SDK.
//!
//! The SDK sends `/sync`, processes the response into its SQLite store and
//! retries transient request failures (per the client's `RequestConfig`).
//! This module only chooses the starting token, hands each processed
//! response to the application, and turns SDK errors into `AppError`s.

use std::cell::{Cell, RefCell};
use std::time::Duration;

use matrix_sdk::config::{self, SyncSettings};
use matrix_sdk::ruma::api::error::ErrorKind;
use matrix_sdk::sync::SyncResponse;
use matrix_sdk::{Client, LoopCtrl};

use crate::domain::{ProfileName, RoomCounts, SyncToken};
use crate::error::{AppError, Result};

/// Sync settings starting from `token`, or a full initial sync if `None`.
///
/// `None` maps to the SDK's `NoToken`, not `ReusePrevious`: the
/// application's checkpoint is the single source of truth for where to
/// resume, so a missing checkpoint always means an initial sync.
fn settings(token: Option<SyncToken>) -> SyncSettings {
    let settings = SyncSettings::new();
    match token {
        Some(token) => settings.token(config::SyncToken::Specific(token.into_request_value())),
        None => settings.token(config::SyncToken::NoToken),
    }
}

/// The `next_batch` token of a processed response.
pub fn next_batch(response: &SyncResponse) -> SyncToken {
    SyncToken::from_sync_response(response.next_batch.clone())
}

/// Context for turning SDK errors into application errors.
pub struct SyncContext<'a> {
    pub profile: &'a ProfileName,
}

/// Runs one `/sync` request through `Client::sync_once`.
///
/// The server-side timeout is zero, so the server answers at once instead of
/// long-polling for new events: a one-shot command should not hang for 30 s
/// when nothing has changed.
pub async fn sync_once(
    client: &Client,
    token: Option<SyncToken>,
    ctx: &SyncContext<'_>,
) -> Result<SyncResponse> {
    let used_token = token.is_some();
    client
        .sync_once(settings(token).timeout(Duration::ZERO))
        .await
        .map_err(|e| map_sync_error(e, used_token, client, ctx))
}

/// Counts the rooms a sync response carried updates for.
pub fn response_room_counts(response: &SyncResponse) -> RoomCounts {
    RoomCounts {
        joined: response.rooms.joined.len(),
        invited: response.rooms.invited.len(),
        left: response.rooms.left.len(),
        other: response.rooms.knocked.len(),
    }
}

/// Runs the SDK's sync loop (`Client::sync_with_result_callback`) until it
/// fails or `on_response` returns an error.
///
/// `on_response` is called after the SDK has processed each successful
/// response. If it fails (for example, the checkpoint could not be saved),
/// the loop stops and its error is returned. A sync error that is still
/// failing after the SDK's own retries also stops the loop.
///
/// The future never resolves while syncing works; cancel it by dropping it
/// (the SDK documents wrapping the sync in a cancellable task for this).
pub async fn run_loop<F, Fut>(
    client: &Client,
    token: Option<SyncToken>,
    ctx: &SyncContext<'_>,
    on_response: F,
) -> Result<()>
where
    F: Fn(SyncResponse) -> Fut,
    Fut: Future<Output = Result<()>>,
{
    let app_error: RefCell<Option<AppError>> = RefCell::new(None);
    let used_token = Cell::new(token.is_some());

    let result = client
        .sync_with_result_callback(settings(token), |result| {
            let app_error = &app_error;
            let used_token = &used_token;
            let on_response = &on_response;
            async move {
                // The SDK has already retried transient failures; an error
                // here is final. Do not retry it ourselves.
                let response = result?;
                used_token.set(true);
                match on_response(response).await {
                    Ok(()) => Ok(LoopCtrl::Continue),
                    Err(e) => {
                        *app_error.borrow_mut() = Some(e);
                        Ok(LoopCtrl::Break)
                    }
                }
            }
        })
        .await;

    if let Some(e) = app_error.into_inner() {
        return Err(e);
    }
    result.map_err(|e| map_sync_error(e, used_token.get(), client, ctx))
}

/// True if the request never got an HTTP response (connection refused,
/// DNS failure, timeout).
pub fn is_network_error(e: &matrix_sdk::Error) -> bool {
    matches!(e, matrix_sdk::Error::Http(http) if matches!(**http, matrix_sdk::HttpError::Reqwest(_)))
}

fn map_sync_error(
    e: matrix_sdk::Error,
    used_token: bool,
    client: &Client,
    ctx: &SyncContext<'_>,
) -> AppError {
    // HTTP errors include the request URL, whose `since` parameter is the
    // sync token. Keep the error chain, but with the token removed.
    let source = Box::new(Redacted::from_error(&e));
    if is_network_error(&e) {
        return AppError::HomeserverUnreachable {
            url: client.homeserver(),
            source,
        };
    }
    let status = e.as_client_api_error().map(|api| api.status_code.as_u16());
    match e.client_api_error_kind() {
        Some(ErrorKind::UnknownToken { .. }) => AppError::SessionRejected(source),
        // Synapse answers an unusable `since` token with
        // 400 M_UNKNOWN "Invalid stream token".
        Some(ErrorKind::Unknown | ErrorKind::InvalidParam) if used_token && status == Some(400) => {
            AppError::SyncCheckpointRejected {
                profile: ctx.profile.clone(),
                source,
            }
        }
        _ => match e {
            matrix_sdk::Error::StateStore(_) | matrix_sdk::Error::CryptoStoreError(_) => {
                AppError::LocalState(source)
            }
            _ => AppError::Sync(source),
        },
    }
}

/// A copy of an error chain with sync tokens removed from every message.
#[derive(Debug)]
struct Redacted {
    message: String,
    source: Option<Box<Redacted>>,
}

impl Redacted {
    fn from_error(e: &(dyn std::error::Error + 'static)) -> Self {
        Self {
            message: redact_sync_token(&e.to_string()),
            source: e.source().map(|s| Box::new(Self::from_error(s))),
        }
    }
}

impl std::fmt::Display for Redacted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Redacted {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.source
            .as_deref()
            .map(|s| s as &(dyn std::error::Error + 'static))
    }
}

/// Replaces the value of every `since=` query parameter with `<redacted>`.
pub fn redact_sync_token(text: &str) -> String {
    const KEY: &str = "since=";
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(pos) = rest.find(KEY) {
        let value_start = pos + KEY.len();
        out.push_str(&rest[..value_start]);
        out.push_str("<redacted>");
        let value_len = rest[value_start..]
            .find(|c: char| c == '&' || c == ')' || c == '"' || c.is_whitespace())
            .unwrap_or(rest.len() - value_start);
        rest = &rest[value_start + value_len..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sync_tokens_are_redacted() {
        assert_eq!(
            redact_sync_token(
                "error sending request for url (http://h/_matrix/client/v3/sync?since=s45_169_0&timeout=0)"
            ),
            "error sending request for url (http://h/_matrix/client/v3/sync?since=<redacted>&timeout=0)"
        );
        assert_eq!(redact_sync_token("x?since=abc"), "x?since=<redacted>");
        assert_eq!(redact_sync_token("x?since=abc)"), "x?since=<redacted>)");
        assert_eq!(redact_sync_token("no token here"), "no token here");
    }

    #[tokio::test]
    async fn sync_errors_are_classified() {
        use crate::matrix::test_support::{api_error, offline_client};
        let client = offline_client().await;
        let profile = ProfileName::try_from("alice").unwrap();
        let ctx = SyncContext { profile: &profile };
        let map = |status, code, used_token| {
            map_sync_error(
                api_error(status, code, "Invalid stream token"),
                used_token,
                &client,
                &ctx,
            )
        };
        assert!(matches!(
            map(401, "M_UNKNOWN_TOKEN", true),
            AppError::SessionRejected(_)
        ));
        // Synapse's answer to an unusable `since` token.
        assert!(matches!(
            map(400, "M_UNKNOWN", true),
            AppError::SyncCheckpointRejected { .. }
        ));
        assert!(matches!(
            map(400, "M_INVALID_PARAM", true),
            AppError::SyncCheckpointRejected { .. }
        ));
        // Without a token the checkpoint cannot be to blame.
        assert!(matches!(map(400, "M_UNKNOWN", false), AppError::Sync(_)));
        assert!(matches!(map(500, "M_UNKNOWN", true), AppError::Sync(_)));
    }

    #[test]
    fn redaction_keeps_the_error_chain() {
        let inner = std::io::Error::other("connection refused");
        #[derive(Debug)]
        struct Outer(std::io::Error);
        impl std::fmt::Display for Outer {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("request to /sync?since=secret_tok failed")
            }
        }
        impl std::error::Error for Outer {
            fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
                Some(&self.0)
            }
        }
        let r = Redacted::from_error(&Outer(inner));
        assert_eq!(r.to_string(), "request to /sync?since=<redacted> failed");
        let src = std::error::Error::source(&r).unwrap();
        assert_eq!(src.to_string(), "connection refused");
    }
}
