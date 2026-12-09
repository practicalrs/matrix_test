//! Password login and logout through the Matrix SDK.

use std::time::Instant;

use matrix_sdk::Client;
use matrix_sdk::authentication::matrix::MatrixSession;
use matrix_sdk::ruma::UserId;
use matrix_sdk::ruma::api::error::ErrorKind;

use super::synchronization::is_network_error;
use crate::domain::{AccessTokenStatus, LoginIdentifier};
use crate::error::{AppError, Result};

pub const DEVICE_DISPLAY_NAME: &str = "matrix-chat development";

/// Logs in with `m.login.password` and returns the resulting session.
///
/// `user` is passed to the homeserver as given (localpart or full user ID);
/// the server name is never guessed from the homeserver URL.
pub async fn login_with_password(
    client: &Client,
    user: &LoginIdentifier,
    password: &str,
) -> Result<MatrixSession> {
    tracing::info!(user = %user, "authentication started");
    let started = Instant::now();
    let auth = client.matrix_auth();
    auth.login_username(user.as_str(), password)
        .initial_device_display_name(DEVICE_DISPLAY_NAME)
        .send()
        .await
        .map_err(|e| match e.client_api_error_kind() {
            Some(ErrorKind::Forbidden) => AppError::InvalidCredentials,
            Some(_) => AppError::Authentication(Box::new(e)),
            None if is_network_error(&e) => AppError::HomeserverUnreachable {
                url: client.homeserver(),
                source: Box::new(e),
            },
            None => AppError::Authentication(Box::new(e)),
        })?;

    let session = auth.session().ok_or_else(|| {
        AppError::Authentication("login succeeded but the SDK returned no session".into())
    })?;
    tracing::info!(
        user_id = %session.meta.user_id,
        device_id = %session.meta.device_id,
        duration_ms = started.elapsed().as_millis(),
        "authentication successful"
    );
    Ok(session)
}

/// Invalidates the access token on the homeserver.
pub async fn logout(client: &Client) -> std::result::Result<(), matrix_sdk::HttpError> {
    client.matrix_auth().logout().await?;
    Ok(())
}

/// Asks the homeserver who the client's access token belongs to.
///
/// Never fails: a failed check is reported as
/// [`AccessTokenStatus::Unverified`] and its cause is logged.
pub async fn check_access_token(client: &Client, expected: &UserId) -> AccessTokenStatus {
    match client.whoami().await {
        Ok(response) if response.user_id == expected => AccessTokenStatus::Accepted,
        Ok(response) => AccessTokenStatus::DifferentUser(response.user_id),
        Err(e)
            if matches!(
                e.client_api_error_kind(),
                Some(ErrorKind::UnknownToken { .. })
            ) =>
        {
            AccessTokenStatus::Rejected
        }
        Err(e) => {
            tracing::warn!(error = %e, "could not verify session with homeserver");
            AccessTokenStatus::Unverified
        }
    }
}
