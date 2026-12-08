//! `matrix-chat whoami`

use matrix_sdk::ruma::api::error::ErrorKind;

use super::load_profile_session;
use crate::config::ProfilePaths;
use crate::error::Result;
use crate::matrix::MatrixClientFactory;

pub async fn run(profile: &ProfilePaths) -> Result<()> {
    let persisted = load_profile_session(profile)?;
    let client = MatrixClientFactory::restore(&persisted).await?;

    // The session is restored from local data alone; ask the homeserver
    // whether the access token is still accepted.
    let server_status = match client.whoami().await {
        Ok(resp) if resp.user_id == persisted.matrix_session.meta.user_id => {
            "access token accepted by homeserver".to_owned()
        }
        Ok(resp) => format!("homeserver reports a different user: {}", resp.user_id),
        Err(e)
            if matches!(
                e.client_api_error_kind(),
                Some(ErrorKind::UnknownToken { .. })
            ) =>
        {
            "access token rejected by homeserver; log out and log in again".to_owned()
        }
        Err(e) => {
            tracing::warn!(error = %e, "could not verify session with homeserver");
            "could not verify with homeserver (see logs)".to_owned()
        }
    };

    let meta = &persisted.matrix_session.meta;
    println!("Profile:    {}", profile.name);
    println!("User ID:    {}", meta.user_id);
    println!("Device ID:  {}", meta.device_id);
    println!("Homeserver: {}", persisted.homeserver_url);
    println!("Session:    restored from local store; {server_status}");
    Ok(())
}
