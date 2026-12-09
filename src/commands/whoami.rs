//! `matrix-chat whoami`

use crate::app::authentication;
use crate::app::models::AccessTokenStatus;
use crate::config::ProfilePaths;
use crate::error::Result;

pub async fn run(profile: &ProfilePaths) -> Result<()> {
    let report = authentication::whoami(profile).await?;
    let server_status = match &report.access_token {
        AccessTokenStatus::Accepted => "access token accepted by homeserver".to_owned(),
        AccessTokenStatus::DifferentUser(user_id) => {
            format!("homeserver reports a different user: {user_id}")
        }
        AccessTokenStatus::Rejected => {
            "access token rejected by homeserver; log out and log in again".to_owned()
        }
        AccessTokenStatus::Unverified => "could not verify with homeserver (see logs)".to_owned(),
    };

    let session = &report.session;
    println!("Profile:    {}", session.profile);
    println!("User ID:    {}", session.user_id);
    println!("Device ID:  {}", session.device_id);
    println!("Homeserver: {}", session.homeserver);
    println!("Session:    restored from local store; {server_status}");
    Ok(())
}
