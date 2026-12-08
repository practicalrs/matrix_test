//! Optional tests against a real homeserver.
//!
//! Skipped unless MATRIX_HOMESERVER, MATRIX_USERNAME and MATRIX_PASSWORD are
//! set. Each run logs in (creating a device) and logs out again.
//!
//! ```bash
//! MATRIX_HOMESERVER=http://localhost:8008 MATRIX_USERNAME=alice \
//!   MATRIX_PASSWORD=... cargo test --test live_homeserver -- --nocapture
//! ```

use matrix_chat::commands::{login, logout};
use matrix_chat::config::AppPaths;
use matrix_chat::domain::{HomeserverUrl, LoginIdentifier, ProfileName};
use matrix_chat::error::AppError;
use matrix_chat::matrix::{MatrixClientFactory, PersistedClientSession};

struct Env {
    homeserver: HomeserverUrl,
    username: LoginIdentifier,
    password: String,
}

fn env() -> Option<Env> {
    let get = |k| std::env::var(k).ok().filter(|v: &String| !v.is_empty());
    match (
        get("MATRIX_HOMESERVER"),
        get("MATRIX_USERNAME"),
        get("MATRIX_PASSWORD"),
    ) {
        (Some(homeserver), Some(username), Some(password)) => Some(Env {
            homeserver: homeserver.parse().expect("MATRIX_HOMESERVER"),
            username: username.parse().expect("MATRIX_USERNAME"),
            password,
        }),
        _ => {
            eprintln!(
                "skipping: set MATRIX_HOMESERVER, MATRIX_USERNAME and MATRIX_PASSWORD to run"
            );
            None
        }
    }
}

#[tokio::test]
async fn login_restore_logout() {
    let Some(env) = env() else { return };
    let tmp = tempfile::tempdir().unwrap();
    let app = AppPaths::new(tmp.path());
    let name = ProfileName::try_from("it").unwrap();
    let profile = app.profile(&name);

    let password = env.password.clone();
    let persisted = login::login(&app, &profile, &env.homeserver, &env.username, || async {
        Ok(password)
    })
    .await
    .expect("login");
    assert!(profile.session_file.is_file());
    assert!(profile.sdk_store.is_dir());

    // Simulate a restart: read everything back from disk into a new client.
    let loaded = PersistedClientSession::load(&profile.session_file, &name).unwrap();
    assert_eq!(loaded, persisted);
    let client = MatrixClientFactory::restore(&loaded)
        .await
        .expect("restore");
    let whoami = client.whoami().await.expect("whoami");
    assert_eq!(whoami.user_id, loaded.matrix_session.meta.user_id);
    assert_eq!(
        whoami.device_id.as_deref(),
        Some(&*loaded.matrix_session.meta.device_id)
    );
    drop(client);

    logout::logout(&profile).await.expect("logout");
    assert!(!profile.session_file.exists());
    assert!(!profile.sdk_store.exists());
}

#[tokio::test]
async fn wrong_password_leaves_no_session() {
    let Some(env) = env() else { return };
    let tmp = tempfile::tempdir().unwrap();
    let app = AppPaths::new(tmp.path());
    let profile = app.profile(&ProfileName::try_from("bad").unwrap());

    let err = login::login(&app, &profile, &env.homeserver, &env.username, || async {
        Ok("definitely-not-the-password".to_owned())
    })
    .await
    .unwrap_err();
    assert!(matches!(err, AppError::InvalidCredentials), "{err:?}");
    assert!(!profile.session_file.exists());
    assert!(!profile.sdk_store.exists());
}
