//! `matrix-chat login`

use matrix_sdk::Client;

use crate::cli::LoginArgs;
use crate::config::{AppPaths, ProfilePaths};
use crate::domain::{HomeserverUrl, LoginIdentifier, StorePassphrase};
use crate::error::{AppError, Result};
use crate::matrix::authentication::{self, login_with_password};
use crate::matrix::{MatrixClientFactory, PersistedClientSession};

pub async fn run(app: &AppPaths, profile: &ProfilePaths, args: &LoginArgs) -> Result<()> {
    let persisted = login(app, profile, &args.homeserver, &args.user, || async {
        tokio::task::spawn_blocking(|| rpassword::prompt_password("Password: "))
            .await
            .map_err(|e| AppError::PasswordInput(std::io::Error::other(e)))?
            .map_err(AppError::PasswordInput)
    })
    .await?;

    let meta = &persisted.matrix_session.meta;
    println!("Logged in to profile `{}`", profile.name);
    println!("User ID:   {}", meta.user_id);
    println!("Device ID: {}", meta.device_id);
    Ok(())
}

/// Logs in and persists the session for `profile`.
///
/// `password` is called only after the homeserver has been reached. If
/// anything fails, no session file is written and the new SDK store is
/// removed, so a failed login never leaves a usable-looking profile behind.
pub async fn login<F, Fut>(
    app: &AppPaths,
    profile: &ProfilePaths,
    homeserver: &HomeserverUrl,
    user: &LoginIdentifier,
    password: F,
) -> Result<PersistedClientSession>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = Result<String>>,
{
    if homeserver.is_insecure_remote() {
        tracing::warn!(homeserver = %homeserver, "using plain HTTP to a non-local homeserver; credentials are sent unencrypted");
    }

    if profile.session_file.exists() {
        return Err(AppError::AlreadyLoggedIn {
            profile: profile.name.clone(),
        });
    }
    // A store without session metadata is left over from an interrupted
    // login. It cannot be opened (its passphrase was never saved).
    if profile.sdk_store.exists() {
        tracing::warn!(store = %profile.sdk_store.display(), "removing orphaned SDK store");
        remove_store(profile)?;
    }
    profile.create_dirs(app)?;

    let passphrase = StorePassphrase::generate();
    let client = match MatrixClientFactory::build(homeserver, &profile.sdk_store, &passphrase).await
    {
        Ok(client) => client,
        Err(e) => return Err(discard(profile, None, e).await),
    };

    let result = async {
        MatrixClientFactory::check_homeserver(&client).await?;
        let password = password().await?;
        login_with_password(&client, user, &password).await
    }
    .await;
    let matrix_session = match result {
        Ok(s) => s,
        Err(e) => return Err(discard(profile, Some(client), e).await),
    };

    let persisted = PersistedClientSession::new(
        homeserver.clone(),
        profile.sdk_store.clone(),
        passphrase,
        matrix_session,
    );
    if let Err(e) = persisted.save(&profile.session_file) {
        // We can't keep the session, so don't leave a live device behind.
        return Err(discard(profile, Some(client), e).await);
    }
    tracing::info!(profile = %profile.name, "session persisted");
    Ok(persisted)
}

/// Undoes a failed login: logs out the new device if one was created, then
/// deletes the store. Returns the original error.
async fn discard(profile: &ProfilePaths, client: Option<Client>, error: AppError) -> AppError {
    if let Some(client) = client {
        if client.matrix_auth().logged_in()
            && let Err(e) = authentication::logout(&client).await
        {
            tracing::warn!(error = %e, "could not log out the device created by the failed login");
        }
        drop(client);
    }
    if let Err(e) = remove_store(profile) {
        tracing::warn!(error = %e, "could not remove SDK store after failed login");
    }
    // Only succeeds if the profile directory is now empty.
    let _ = std::fs::remove_dir(&profile.dir);
    error
}

fn remove_store(profile: &ProfilePaths) -> Result<()> {
    match std::fs::remove_dir_all(&profile.sdk_store) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(AppError::io("removing", &profile.sdk_store, e)),
    }
}
