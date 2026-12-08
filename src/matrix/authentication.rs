//! Password login and logout through the Matrix SDK.

use matrix_sdk::Client;
use matrix_sdk::authentication::matrix::MatrixSession;
use matrix_sdk::ruma::api::error::ErrorKind;

use crate::domain::LoginIdentifier;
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
    let auth = client.matrix_auth();
    auth.login_username(user.as_str(), password)
        .initial_device_display_name(DEVICE_DISPLAY_NAME)
        .send()
        .await
        .map_err(|e| match e.client_api_error_kind() {
            Some(ErrorKind::Forbidden) => AppError::InvalidCredentials,
            Some(_) => AppError::Authentication(Box::new(e)),
            None => match &e {
                matrix_sdk::Error::Http(http)
                    if matches!(**http, matrix_sdk::HttpError::Reqwest(_)) =>
                {
                    AppError::HomeserverUnreachable {
                        url: client.homeserver(),
                        source: Box::new(e),
                    }
                }
                _ => AppError::Authentication(Box::new(e)),
            },
        })?;

    let session = auth.session().ok_or_else(|| {
        AppError::Authentication("login succeeded but the SDK returned no session".into())
    })?;
    tracing::info!(
        user_id = %session.meta.user_id,
        device_id = %session.meta.device_id,
        "authentication successful"
    );
    Ok(session)
}

/// Invalidates the access token on the homeserver.
pub async fn logout(client: &Client) -> std::result::Result<(), matrix_sdk::HttpError> {
    client.matrix_auth().logout().await?;
    Ok(())
}
