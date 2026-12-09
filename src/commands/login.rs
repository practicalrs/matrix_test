//! `matrix-chat login`

use crate::app::authentication;
use crate::cli::LoginArgs;
use crate::config::{AppPaths, ProfilePaths};
use crate::error::{AppError, Result};

pub async fn run(app: &AppPaths, profile: &ProfilePaths, args: &LoginArgs) -> Result<()> {
    let session =
        authentication::login(app, profile, &args.homeserver, &args.user, prompt_password).await?;
    println!("Logged in to profile `{}`", session.profile);
    println!("User ID:   {}", session.user_id);
    println!("Device ID: {}", session.device_id);
    Ok(())
}

/// Reads the password from the terminal without echoing it. The read
/// blocks, so it runs on the blocking thread pool.
async fn prompt_password() -> Result<String> {
    tokio::task::spawn_blocking(|| rpassword::prompt_password("Password: "))
        .await
        .map_err(|e| AppError::PasswordInput(std::io::Error::other(e)))?
        .map_err(AppError::PasswordInput)
}
