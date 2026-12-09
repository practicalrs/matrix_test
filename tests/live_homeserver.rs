//! Integration tests against a real homeserver: the local Synapse from
//! `docker-compose.yml`.
//!
//! They are `#[ignore]`d, so `cargo test` reports them as ignored instead
//! of passing without running. Run them explicitly; they then fail, rather
//! than skip, if the environment is missing:
//!
//! ```bash
//! MATRIX_HOMESERVER=http://localhost:8008 \
//!   MATRIX_USERNAME=alice MATRIX_PASSWORD=... \
//!   MATRIX_SECOND_USERNAME=bob MATRIX_SECOND_PASSWORD=... \
//!   cargo test --test live_homeserver -- --ignored --test-threads=1
//! ```
//!
//! Isolation: every test uses its own temporary data directory, so it
//! never touches real profiles, and logs in fresh devices that it logs out
//! at the end. The accounts are shared, so a test only checks rooms it
//! created itself. A test that fails partway leaves its device (and any
//! rooms it created) on the server.
//!
//! Synapse rate-limits logins (by default a burst of 5, then about one
//! every 5 minutes per address and per account). A full run logs in 4
//! times; the SDK waits out a 429 response, so repeated runs get slower
//! rather than failing.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use matrix_chat::app::authentication;
use matrix_chat::app::events::AppEvent;
use matrix_chat::app::models::{
    LeaveRoomResult, MessageBody, MessageEncryptionState, MessageLimit, RoomFilter, RoomMembership,
};
use matrix_chat::app::{Access, Application, Predecessors, SyncStart};
use matrix_chat::config::{AppPaths, ProfilePaths};
use matrix_chat::domain::{HomeserverUrl, LoginIdentifier, ProfileName, SyncMode};
use matrix_chat::error::AppError;
use matrix_chat::matrix::{MatrixClientFactory, PersistedClientSession};
use matrix_sdk::config::SyncSettings;
use matrix_sdk::ruma::api::client::room::create_room::v3::{
    Request as CreateRoomRequest, RoomPreset,
};
use matrix_sdk::ruma::events::InitialStateEvent;
use matrix_sdk::ruma::events::room::encryption::RoomEncryptionEventContent;
use matrix_sdk::ruma::events::room::message::RoomMessageEventContent;
use matrix_sdk::ruma::{OwnedRoomId, OwnedUserId};
use tempfile::TempDir;

const IGNORE_REASON: &str = "needs a local Synapse; see the module documentation";

struct Account {
    username: LoginIdentifier,
    password: String,
}

struct Env {
    homeserver: HomeserverUrl,
    first: Account,
    second: Option<Account>,
}

fn var(key: &str) -> Option<String> {
    std::env::var(key).ok().filter(|v| !v.is_empty())
}

/// The test environment. Panics, so the test fails, if it is incomplete:
/// these tests only run when asked for explicitly (`--ignored`).
fn env() -> Env {
    let required = |key: &str| {
        var(key).unwrap_or_else(|| {
            panic!("{key} is not set; the live tests need a homeserver ({IGNORE_REASON})")
        })
    };
    let account = |user: &str, password: &str| -> Option<Account> {
        Some(Account {
            username: var(user)?.parse().unwrap_or_else(|e| panic!("{user}: {e}")),
            password: var(password)?,
        })
    };
    Env {
        homeserver: required("MATRIX_HOMESERVER")
            .parse()
            .expect("MATRIX_HOMESERVER"),
        first: account("MATRIX_USERNAME", "MATRIX_PASSWORD")
            .unwrap_or_else(|| panic!("set MATRIX_USERNAME and MATRIX_PASSWORD")),
        second: account("MATRIX_SECOND_USERNAME", "MATRIX_SECOND_PASSWORD"),
    }
}

/// A logged-in profile in its own temporary data directory.
struct TestProfile {
    _tmp: TempDir,
    profile: ProfilePaths,
    user_id: OwnedUserId,
}

async fn login(homeserver: &HomeserverUrl, account: &Account, name: &str) -> TestProfile {
    let tmp = tempfile::tempdir().unwrap();
    let app = AppPaths::new(tmp.path());
    let profile = app.profile(&ProfileName::try_from(name).unwrap());
    let password = account.password.clone();
    let session = authentication::login(&app, &profile, homeserver, &account.username, || async {
        Ok(password)
    })
    .await
    .expect("login");
    TestProfile {
        _tmp: tmp,
        profile,
        user_id: session.user_id,
    }
}

/// A suffix that keeps room names from different runs apart.
fn run_id() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis()
}

#[tokio::test]
#[ignore = "needs a local Synapse; see the module documentation"]
async fn login_restore_logout() {
    let env = env();
    let p = login(&env.homeserver, &env.first, "it").await;
    assert!(p.profile.session_file.is_file());
    assert!(p.profile.sdk_store.is_dir());

    // Simulate a restart: read everything back from disk into a new client.
    let loaded = PersistedClientSession::load(&p.profile.session_file, &p.profile.name).unwrap();
    assert_eq!(loaded.matrix_session.meta.user_id, p.user_id);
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

    // The application's view of the same check.
    let report = authentication::whoami(&p.profile).await.expect("whoami");
    assert_eq!(
        report.access_token,
        matrix_chat::app::models::AccessTokenStatus::Accepted
    );
    assert_eq!(report.session.user_id, p.user_id);

    authentication::logout(&p.profile).await.expect("logout");
    assert!(!p.profile.session_file.exists());
    assert!(!p.profile.sdk_store.exists());
    assert!(!p.profile.dir.exists());
}

#[tokio::test]
#[ignore = "needs a local Synapse; see the module documentation"]
async fn wrong_password_leaves_no_session() {
    let env = env();
    let tmp = tempfile::tempdir().unwrap();
    let app = AppPaths::new(tmp.path());
    let profile = app.profile(&ProfileName::try_from("bad").unwrap());

    let err = authentication::login(
        &app,
        &profile,
        &env.homeserver,
        &env.first.username,
        || async { Ok("definitely-not-the-password".to_owned()) },
    )
    .await
    .unwrap_err();
    assert!(matches!(err, AppError::InvalidCredentials), "{err:?}");
    assert!(!profile.session_file.exists());
    assert!(!profile.sdk_store.exists());
    assert!(!profile.dir.exists());
}

/// Every feature, end to end, with two users. The first account ("Alice")
/// goes through the application layer, as the CLI does. The second
/// ("Bob") is a plain SDK client that sets the scene: it creates and
/// encrypts rooms, invites Alice and sends messages. The app has no
/// commands for those.
#[tokio::test]
#[ignore = "needs a local Synapse; see the module documentation"]
async fn two_users_rooms_and_messages() {
    let env = env();
    let second = env.second.as_ref().unwrap_or_else(|| {
        panic!("set MATRIX_SECOND_USERNAME and MATRIX_SECOND_PASSWORD for this test")
    });
    let alice = login(&env.homeserver, &env.first, "alice-it").await;
    let bob = login(&env.homeserver, second, "bob-it").await;
    let bob_client = MatrixClientFactory::restore(
        &PersistedClientSession::load(&bob.profile.session_file, &bob.profile.name).unwrap(),
    )
    .await
    .expect("restore bob");
    let run = run_id();

    // --- Initial and incremental synchronization ------------------------
    let mut app = Application::open(&alice.profile, Access::Exclusive)
        .await
        .expect("open");
    assert!(!app.has_synced());
    let summary = app.sync_once(SyncStart::Checkpoint).await.expect("sync");
    assert_eq!(summary.mode, SyncMode::Initial);
    assert!(app.has_synced());
    let summary = app.sync_once(SyncStart::Checkpoint).await.expect("sync");
    assert_eq!(summary.mode, SyncMode::Incremental);
    drop(app);

    // --- Bob creates three rooms and invites Alice ----------------------
    let create = |name: String, encrypted: bool| {
        let mut request = CreateRoomRequest::new();
        request.name = Some(name);
        request.preset = Some(RoomPreset::PrivateChat);
        request.invite = vec![alice.user_id.clone()];
        if encrypted {
            request.initial_state = vec![
                InitialStateEvent::with_empty_state_key(
                    RoomEncryptionEventContent::with_recommended_defaults(),
                )
                .to_raw_any(),
            ];
        }
        let client = bob_client.clone();
        async move { client.create_room(request).await.expect("create room") }
    };
    let plain = create(format!("p31 plain {run}"), false).await;
    let rejected = create(format!("p31 rejected {run}"), false).await;
    let secret = create(format!("p31 secret {run}"), true).await;
    let plain_id: OwnedRoomId = plain.room_id().to_owned();
    let rejected_id: OwnedRoomId = rejected.room_id().to_owned();
    let secret_id: OwnedRoomId = secret.room_id().to_owned();

    // --- Session restoration, invitations and room listing --------------
    let mut app = Application::open(&alice.profile, Access::Exclusive)
        .await
        .expect("reopen");
    assert!(app.has_synced(), "the checkpoint survived the restart");
    let summary = app.sync_once(SyncStart::Checkpoint).await.expect("sync");
    assert_eq!(summary.mode, SyncMode::Incremental);
    let invited: Vec<_> = app
        .rooms(RoomFilter::Invited)
        .await
        .into_iter()
        .map(|r| r.room_id)
        .collect();
    for id in [&plain_id, &rejected_id, &secret_id] {
        assert!(invited.contains(id), "{id} not listed as invited");
    }
    let room = app.room(&plain_id).await.expect("room");
    assert_eq!(room.membership, RoomMembership::Invited);

    // --- Rejecting an invitation ----------------------------------------
    let plan = app
        .leave_plan(&rejected_id, Predecessors::Refuse)
        .await
        .expect("plan");
    assert_eq!(plan.previous, RoomMembership::Invited);
    let outcome = app.leave(&plan).await.expect("reject");
    assert_eq!(outcome.result, LeaveRoomResult::InvitationRejected);
    assert!(outcome.sync_error.is_none(), "{:?}", outcome.sync_error);
    assert_ne!(outcome.local_membership, Some(RoomMembership::Invited));

    // --- Joining ---------------------------------------------------------
    for id in [&plain_id, &secret_id] {
        let target: &matrix_sdk::ruma::RoomOrAliasId = (&**id).into();
        let outcome = app.join(target, &[]).await.expect("join");
        assert_eq!(outcome.room.membership, RoomMembership::Joined);
        assert!(outcome.sync_error.is_none(), "{:?}", outcome.sync_error);
    }

    // --- Bob writes; Alice reads history, page by page -------------------
    for body in ["m1", "m2", "m3"] {
        plain
            .send(RoomMessageEventContent::text_plain(body))
            .await
            .expect("bob send");
    }
    // Bob learns that Alice joined, so the room key is shared with her.
    bob_client
        .sync_once(SyncSettings::default().timeout(Duration::ZERO))
        .await
        .expect("bob sync");
    secret
        .send(RoomMessageEventContent::text_plain("secret m1"))
        .await
        .expect("bob encrypted send");
    // Alice receives the room key (a to-device event) through sync.
    app.sync_once(SyncStart::Checkpoint).await.expect("sync");

    let limit = MessageLimit::new(2).unwrap();
    let page = app
        .message_history(&plain_id, limit, None)
        .await
        .expect("history");
    let bodies = |page: &matrix_chat::app::models::MessagePage| -> Vec<String> {
        page.messages
            .iter()
            .filter_map(|m| m.body.as_ref().map(|b| b.as_str().to_owned()))
            .collect()
    };
    assert_eq!(bodies(&page), ["m2", "m3"], "oldest first");
    assert!(page.messages.iter().all(|m| m.sender == bob.user_id));
    assert!(
        page.messages
            .iter()
            .all(|m| m.encryption == MessageEncryptionState::Plaintext)
    );
    let older = app
        .message_history(&plain_id, limit, page.next_page.as_ref())
        .await
        .expect("older history");
    assert_eq!(bodies(&older), ["m1"]);

    let page = app
        .message_history(&secret_id, MessageLimit::DEFAULT, None)
        .await
        .expect("encrypted history");
    let m = page
        .messages
        .iter()
        .find(|m| m.body.as_ref().is_some_and(|b| b.as_str() == "secret m1"))
        .unwrap_or_else(|| panic!("encrypted message missing or undecrypted: {page:?}"));
    assert_eq!(m.encryption, MessageEncryptionState::Decrypted);

    // --- Alice sends ---------------------------------------------------
    let sent = app
        .send_text_message(
            &plain_id,
            MessageBody::new("hello from alice".to_owned()).unwrap(),
        )
        .await
        .expect("send");
    assert_eq!(sent.sender, alice.user_id);
    let page = app
        .message_history(&plain_id, MessageLimit::new(1).unwrap(), None)
        .await
        .expect("history after send");
    assert_eq!(page.messages.len(), 1);
    assert_eq!(page.messages[0].event_id, sent.event_id);
    assert_eq!(bodies(&page), ["hello from alice"]);

    // --- Incoming messages, live, in the encrypted room -----------------
    let sender = secret.clone();
    let bob_writes = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(2)).await;
        sender
            .send(RoomMessageEventContent::text_plain("live hello"))
            .await
            .expect("bob live send");
    });
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
    let mut stop_tx = Some(stop_tx);
    let mut received = Vec::new();
    let shutdown = async {
        // A dropped sender also stops the loop.
        let _ = stop_rx.await;
        Ok(())
    };
    tokio::time::timeout(
        Duration::from_secs(60),
        app.watch_messages(&secret_id, shutdown, |event| {
            if let AppEvent::MessageReceived(m) = event {
                received.push(m);
                if let Some(tx) = stop_tx.take() {
                    let _ = tx.send(());
                }
            }
        }),
    )
    .await
    .expect("no live message within 60 s")
    .expect("watch");
    bob_writes.await.unwrap();
    // Only the new message: everything before the checkpoint was not
    // delivered again.
    assert_eq!(received.len(), 1, "{received:?}");
    let live = &received[0];
    assert_eq!(live.body.as_ref().unwrap().as_str(), "live hello");
    assert_eq!(live.sender, bob.user_id);
    assert_eq!(live.room_id, secret_id);
    assert_eq!(live.encryption, MessageEncryptionState::Decrypted);

    // --- Leaving ---------------------------------------------------------
    for id in [&plain_id, &secret_id] {
        let plan = app
            .leave_plan(id, Predecessors::Refuse)
            .await
            .expect("plan");
        assert_eq!(plan.previous, RoomMembership::Joined);
        let outcome = app.leave(&plan).await.expect("leave");
        assert_eq!(outcome.result, LeaveRoomResult::Left);
        assert!(outcome.sync_error.is_none(), "{:?}", outcome.sync_error);
        assert_ne!(outcome.local_membership, Some(RoomMembership::Joined));
    }
    // Leaving again is refused locally, without a request.
    let plan_err = app
        .leave_plan(&plain_id, Predecessors::Refuse)
        .await
        .unwrap_err();
    assert!(
        matches!(plan_err, AppError::RoomAlreadyLeft { .. }),
        "{plan_err:?}"
    );
    // History is refused for a room that is no longer joined.
    let err = app
        .message_history(&plain_id, MessageLimit::DEFAULT, None)
        .await
        .unwrap_err();
    assert!(matches!(err, AppError::RoomNotJoined { .. }), "{err:?}");
    drop(app);

    // --- Cleanup ---------------------------------------------------------
    for room in [&plain, &rejected, &secret] {
        if let Err(e) = room.leave().await {
            eprintln!("bob could not leave {}: {e}", room.room_id());
        }
    }
    drop((plain, rejected, secret, bob_client));
    authentication::logout(&alice.profile)
        .await
        .expect("logout alice");
    authentication::logout(&bob.profile)
        .await
        .expect("logout bob");
}
