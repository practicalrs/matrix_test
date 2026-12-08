//! Regression tests: session files written by Phase 1, Phase 2 and Phase 2.5
//! must still load, and saving them again must not change their format.

use std::path::{Path, PathBuf};

use matrix_chat::domain::ProfileName;
use matrix_chat::error::AppError;
use matrix_chat::matrix::PersistedClientSession;
use serde_json::Value;

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

fn read_json(path: &Path) -> Value {
    serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
}

fn load(name: &str) -> PersistedClientSession {
    let profile = ProfileName::try_from("fixture").unwrap();
    PersistedClientSession::load(&fixture(name), &profile).unwrap()
}

/// Saves `session` to a temporary file and returns what was written.
fn resave(session: &PersistedClientSession) -> Value {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("session.json");
    session.save(&path).unwrap();
    read_json(&path)
}

#[test]
fn phase1_file_loads() {
    let s = load("session_phase1.json");
    assert_eq!(s.version, 1);
    assert_eq!(s.homeserver_url.as_str(), "http://localhost:8008/");
    assert_eq!(
        s.sdk_store_path,
        Path::new("/home/user/.local/share/matrix-chat/profiles/alice/sdk-store")
    );
    assert_eq!(
        s.sdk_store_passphrase.expose_secret(),
        "0f1e2d3c4b5a69788796a5b4c3d2e1f00f1e2d3c4b5a69788796a5b4c3d2e1f0"
    );
    assert_eq!(s.matrix_session.meta.user_id, "@alice:matrix.localhost");
    assert_eq!(s.matrix_session.meta.device_id, "ALICEDEVIC");
    assert_eq!(s.sync_token, None);
}

#[test]
fn phase1_file_keeps_its_format_when_saved_again() {
    let original = read_json(&fixture("session_phase1.json"));
    let mut expected = original.clone();
    // As before this refactoring, saving adds the (empty) sync checkpoint.
    expected["sync_token"] = Value::Null;
    assert_eq!(resave(&load("session_phase1.json")), expected);
}

#[test]
fn phase2_file_loads_with_its_checkpoint() {
    let path = fixture("session_phase2.json");
    let s = load("session_phase2.json");
    assert_eq!(s.matrix_session.meta.user_id, "@bob:matrix.localhost");
    let token = s
        .checked_sync_token(&path)
        .unwrap()
        .expect("checkpoint present");
    // The token is handed to the SDK exactly as it was stored.
    assert_eq!(
        token.into_request_value(),
        "s72594_4483_1934_25_3_1_7_812_0_1"
    );
}

#[test]
fn phase2_file_is_unchanged_when_saved_again() {
    let original = read_json(&fixture("session_phase2.json"));
    assert_eq!(resave(&load("session_phase2.json")), original);
}

#[test]
fn https_url_with_path_prefix_and_refresh_token_round_trip() {
    let s = load("session_https_path_prefix.json");
    assert_eq!(s.homeserver_url.as_url().path(), "/matrix/");
    assert_eq!(s.sync_token, None);
    assert!(s.matrix_session.tokens.refresh_token.is_some());
    let original = read_json(&fixture("session_https_path_prefix.json"));
    assert_eq!(resave(&s), original);
}

#[test]
fn every_typed_field_is_stored_as_a_plain_string() {
    let v = resave(&load("session_phase2.json"));
    for key in [
        "homeserver_url",
        "sdk_store_path",
        "sdk_store_passphrase",
        "sync_token",
    ] {
        assert!(v[key].is_string(), "{key} is {}", v[key]);
    }
    for key in ["user_id", "device_id", "access_token"] {
        assert!(v["matrix_session"][key].is_string(), "{key}");
    }
}

#[test]
fn invalid_homeserver_url_is_reported_without_leaking_secrets() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("session.json");
    let mut v = read_json(&fixture("session_phase2.json"));
    v["homeserver_url"] = "ftp://localhost/".into();
    std::fs::write(&path, serde_json::to_vec(&v).unwrap()).unwrap();

    let profile = ProfileName::try_from("fixture").unwrap();
    let err = PersistedClientSession::load(&path, &profile).unwrap_err();
    assert!(matches!(err, AppError::SessionMalformed { .. }), "{err:?}");

    let mut text = format!("{err} {err:?}");
    let mut source = std::error::Error::source(&err);
    while let Some(cause) = source {
        text.push_str(&cause.to_string());
        source = cause.source();
    }
    assert!(!text.contains("a1b2c3d4e5f6"), "passphrase leaked: {text}");
    assert!(!text.contains("syt_fixture"), "access token leaked: {text}");
    assert!(!text.contains("s72594"), "sync token leaked: {text}");
}

#[test]
fn debug_output_of_loaded_session_hides_secrets() {
    let s = load("session_phase2.json");
    let out = format!("{s:?}");
    assert!(!out.contains("a1b2c3d4e5f6"));
    assert!(!out.contains("syt_fixture"));
    assert!(!out.contains("s72594"));
    assert!(out.contains("@bob:matrix.localhost"));
}
