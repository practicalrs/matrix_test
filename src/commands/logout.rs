//! `matrix-chat logout`

use super::load_profile_session;
use crate::config::{ProfileLock, ProfilePaths};
use crate::error::{AppError, Result};
use crate::matrix::{MatrixClientFactory, authentication};

pub async fn run(profile: &ProfilePaths) -> Result<()> {
    logout(profile).await?;
    println!("Logged out profile `{}`", profile.name);
    Ok(())
}

/// Logs out on the homeserver, then deletes the profile's session metadata
/// and SDK store. Local data is kept if the remote logout fails.
pub async fn logout(profile: &ProfilePaths) -> Result<()> {
    let persisted = load_profile_session(profile)?;
    // Refuse to log out under a running `sync watch` or `rooms join`.
    let lock = ProfileLock::acquire(profile)?;
    let client = MatrixClientFactory::restore(&persisted).await?;

    authentication::logout(&client)
        .await
        .map_err(|e| AppError::Logout {
            profile_dir: profile.dir.clone(),
            source: Box::new(e),
        })?;
    // Close the store before deleting it.
    drop(client);

    if persisted.sdk_store_path != profile.sdk_store {
        // Never delete a path taken from the metadata file that lies outside
        // the profile.
        tracing::warn!(
            path = %persisted.sdk_store_path.display(),
            "session referenced an SDK store outside the profile directory; not deleting it"
        );
    }
    remove_file(&profile.session_file)?;
    remove_dir_all(&profile.sdk_store)?;
    drop(lock);
    remove_file(&profile.lock_file)?;
    if let Err(e) = std::fs::remove_dir(&profile.dir) {
        tracing::debug!(error = %e, "profile directory not removed");
    }
    tracing::info!(profile = %profile.name, "logout completed");
    Ok(())
}

fn remove_file(path: &std::path::Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(AppError::io("removing", path, e))
        }
        _ => Ok(()),
    }
}

fn remove_dir_all(path: &std::path::Path) -> Result<()> {
    match std::fs::remove_dir_all(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(AppError::io("removing", path, e))
        }
        _ => Ok(()),
    }
}
