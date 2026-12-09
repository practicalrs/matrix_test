//! A profile's authentication lifecycle: login, logout and `whoami`.
//!
//! The Matrix work (the login request, session restoration, the remote
//! logout) is done by the SDK through `crate::matrix`. This module ties it
//! to the profile on disk: the session file, the SDK store, the profile
//! lock, and cleanup when something fails halfway.

use std::time::Instant;

use matrix_sdk::Client;

use super::models::{SessionInfo, WhoamiReport};
use crate::config::{AppPaths, ProfileLock, ProfilePaths, create_private_dir};
use crate::domain::{HomeserverUrl, LoginIdentifier, StorePassphrase};
use crate::error::{AppError, Result};
use crate::matrix::authentication::{self, login_with_password};
use crate::matrix::{MatrixClientFactory, PersistedClientSession};

/// Loads a profile's session metadata, distinguishing a profile that was
/// never created from one whose session file is missing.
pub(crate) fn load_profile_session(profile: &ProfilePaths) -> Result<PersistedClientSession> {
    if !profile.dir.is_dir() {
        return Err(AppError::ProfileNotFound {
            profile: profile.name.clone(),
            path: profile.dir.clone(),
        });
    }
    PersistedClientSession::load(&profile.session_file, &profile.name)
}

fn session_info(profile: &ProfilePaths, persisted: &PersistedClientSession) -> SessionInfo {
    SessionInfo {
        profile: profile.name.clone(),
        user_id: persisted.matrix_session.meta.user_id.clone(),
        device_id: persisted.matrix_session.meta.device_id.clone(),
        homeserver: persisted.homeserver_url.clone(),
    }
}

/// Logs in and persists the session for `profile`.
///
/// Runs under the profile lock, so two logins to one profile cannot
/// remove each other's half-built store. `password` is called only after
/// the homeserver has been reached. If anything fails, no session file is
/// written, the new device is logged out and the new SDK store is removed,
/// so a failed login never leaves a usable-looking profile behind.
pub async fn login<F, Fut>(
    app: &AppPaths,
    profile: &ProfilePaths,
    homeserver: &HomeserverUrl,
    user: &LoginIdentifier,
    password: F,
) -> Result<SessionInfo>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = Result<String>>,
{
    if homeserver.is_insecure_remote() {
        tracing::warn!(homeserver = %homeserver, "using plain HTTP to a non-local homeserver; credentials are sent unencrypted");
    }
    // Checked before anything is created on disk, and again under the lock.
    let already_logged_in = || AppError::AlreadyLoggedIn {
        profile: profile.name.clone(),
    };
    if profile.session_file.exists() {
        return Err(already_logged_in());
    }
    profile.create_profile_dir(app)?;
    let lock = ProfileLock::acquire(profile)?;
    if profile.session_file.exists() {
        return Err(already_logged_in());
    }
    // A store without session metadata is left over from an interrupted
    // login. It cannot be opened (its passphrase was never saved).
    if profile.sdk_store.exists() {
        tracing::warn!(store = %profile.sdk_store.display(), "removing orphaned SDK store");
        remove_store(profile)?;
    }
    if let Err(e) = create_private_dir(&profile.sdk_store) {
        return Err(discard(profile, None, lock, e).await);
    }

    let started = Instant::now();
    let passphrase = StorePassphrase::generate();
    let client = match MatrixClientFactory::build(homeserver, &profile.sdk_store, &passphrase).await
    {
        Ok(client) => client,
        Err(e) => return Err(discard(profile, None, lock, e).await),
    };

    let result = async {
        MatrixClientFactory::check_homeserver(&client).await?;
        let password = password().await?;
        login_with_password(&client, user, &password).await
    }
    .await;
    let matrix_session = match result {
        Ok(s) => s,
        Err(e) => return Err(discard(profile, Some(client), lock, e).await),
    };

    let persisted = PersistedClientSession::new(
        homeserver.clone(),
        profile.sdk_store.clone(),
        passphrase,
        matrix_session,
    );
    if let Err(e) = persisted.save(&profile.session_file) {
        // We can't keep the session, so don't leave a live device behind.
        return Err(discard(profile, Some(client), lock, e).await);
    }
    tracing::info!(
        profile = %profile.name,
        duration_ms = started.elapsed().as_millis(),
        "session persisted"
    );
    drop(lock);
    Ok(session_info(profile, &persisted))
}

/// Undoes a failed login: logs out the new device if one was created,
/// deletes the store, releases the lock and removes the profile directory
/// if nothing else is in it. Returns the original error.
async fn discard(
    profile: &ProfilePaths,
    client: Option<Client>,
    lock: ProfileLock,
    error: AppError,
) -> AppError {
    if let Some(client) = client {
        if client.matrix_auth().logged_in()
            && let Err(e) = authentication::logout(&client).await
        {
            tracing::warn!(error = %e, "could not log out the device created by the failed login");
        }
        // Close the store before deleting it.
        drop(client);
    }
    if let Err(e) = remove_store(profile) {
        tracing::warn!(error = %e, "could not remove SDK store after failed login");
    }
    drop(lock);
    if let Err(e) = remove_file(&profile.lock_file) {
        tracing::debug!(error = %e, "lock file not removed after failed login");
    }
    // Only succeeds if the profile directory is now empty.
    if let Err(e) = std::fs::remove_dir(&profile.dir) {
        tracing::debug!(error = %e, "profile directory not removed after failed login");
    }
    error
}

/// Logs out on the homeserver, then deletes the profile's session metadata
/// and SDK store. Local data is kept if the remote logout fails.
pub async fn logout(profile: &ProfilePaths) -> Result<()> {
    let persisted = load_profile_session(profile)?;
    // Refuse to log out under a running `sync watch`, join or leave.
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
    remove_store(profile)?;
    drop(lock);
    remove_file(&profile.lock_file)?;
    if let Err(e) = std::fs::remove_dir(&profile.dir) {
        tracing::debug!(error = %e, "profile directory not removed");
    }
    tracing::info!(profile = %profile.name, "logout completed");
    Ok(())
}

/// Restores the saved session from local data, then asks the homeserver
/// whether its access token is still accepted. Only a failure to restore
/// is an error; the server's answer is part of the report.
pub async fn whoami(profile: &ProfilePaths) -> Result<WhoamiReport> {
    let persisted = load_profile_session(profile)?;
    let client = MatrixClientFactory::restore(&persisted).await?;
    let access_token =
        authentication::check_access_token(&client, &persisted.matrix_session.meta.user_id).await;
    Ok(WhoamiReport {
        session: session_info(profile, &persisted),
        access_token,
    })
}

fn remove_store(profile: &ProfilePaths) -> Result<()> {
    match std::fs::remove_dir_all(&profile.sdk_store) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(AppError::io("removing", &profile.sdk_store, e))
        }
        _ => Ok(()),
    }
}

fn remove_file(path: &std::path::Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(AppError::io("removing", path, e))
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::ProfileName;

    fn profile(tmp: &std::path::Path, name: &str) -> (AppPaths, ProfilePaths) {
        let app = AppPaths::new(tmp);
        let profile = app.profile(&ProfileName::try_from(name).unwrap());
        (app, profile)
    }

    #[test]
    fn missing_profile_and_missing_session_are_distinguished() {
        let tmp = tempfile::tempdir().unwrap();
        let (app, p) = profile(tmp.path(), "alice");
        assert!(matches!(
            load_profile_session(&p),
            Err(AppError::ProfileNotFound { .. })
        ));
        p.create_dirs(&app).unwrap();
        assert!(matches!(
            load_profile_session(&p),
            Err(AppError::SessionMissing { .. })
        ));
    }

    #[tokio::test]
    async fn login_to_a_locked_profile_is_refused_without_touching_it() {
        let tmp = tempfile::tempdir().unwrap();
        let (app, p) = profile(tmp.path(), "alice");
        p.create_dirs(&app).unwrap();
        std::fs::write(p.sdk_store.join("marker"), b"in use").unwrap();
        let _held = ProfileLock::acquire(&p).unwrap();

        let homeserver = HomeserverUrl::parse("http://localhost:9").unwrap();
        let user: LoginIdentifier = "alice".parse().unwrap();
        let err = login(&app, &p, &homeserver, &user, || async {
            panic!("the password must not be requested")
        })
        .await
        .unwrap_err();
        assert!(matches!(err, AppError::ProfileLocked { .. }), "{err:?}");
        // The other process's store is left alone.
        assert!(p.sdk_store.join("marker").exists());
    }

    #[tokio::test]
    async fn existing_session_is_refused_before_anything_is_created() {
        let tmp = tempfile::tempdir().unwrap();
        let (app, p) = profile(tmp.path(), "alice");
        p.create_dirs(&app).unwrap();
        std::fs::write(&p.session_file, b"{}").unwrap();
        let homeserver = HomeserverUrl::parse("http://localhost:9").unwrap();
        let user: LoginIdentifier = "alice".parse().unwrap();
        let err = login(&app, &p, &homeserver, &user, || async {
            panic!("the password must not be requested")
        })
        .await
        .unwrap_err();
        assert!(matches!(err, AppError::AlreadyLoggedIn { .. }), "{err:?}");
        assert!(!p.lock_file.exists());
    }

    #[tokio::test]
    async fn unreachable_homeserver_leaves_no_profile_behind() {
        let tmp = tempfile::tempdir().unwrap();
        let (app, p) = profile(tmp.path(), "alice");
        // Nothing listens on the discard port.
        let homeserver = HomeserverUrl::parse("http://127.0.0.1:9").unwrap();
        let user: LoginIdentifier = "alice".parse().unwrap();
        let err = login(&app, &p, &homeserver, &user, || async {
            panic!("the password must not be requested")
        })
        .await
        .unwrap_err();
        assert!(
            matches!(err, AppError::HomeserverUnreachable { .. }),
            "{err:?}"
        );
        assert!(!p.dir.exists(), "profile directory was left behind");
    }
}
