//! Persisted session metadata (`session.json`).
//!
//! This is the only module that reads or writes secrets to disk. It stores
//! them in a plain JSON file with owner-only permissions, which is acceptable
//! for local development only. To move secrets into an OS keyring later,
//! replace `save`/`load`/`delete` here and keep the rest of the app unchanged.

use std::fmt;
use std::io::Write;
use std::path::{Path, PathBuf};

use matrix_sdk::authentication::matrix::MatrixSession;
use serde::{Deserialize, Serialize};

use crate::domain::{HomeserverUrl, ProfileName, StorePassphrase, SyncToken};
use crate::error::{AppError, Result};

pub const SESSION_FORMAT_VERSION: u32 = 1;

/// Everything needed to rebuild a client and restore its session.
///
/// The metadata file and the SDK store at `sdk_store_path` form one unit:
/// they are created, kept and removed together.
///
/// The on-disk format is unchanged since Phase 1: every typed field
/// serializes as the JSON string it replaced.
///
/// Not `Clone`: it holds the store passphrase and the access token.
#[derive(PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedClientSession {
    pub version: u32,
    pub homeserver_url: HomeserverUrl,
    pub sdk_store_path: PathBuf,
    #[serde(with = "passphrase_serde")]
    pub sdk_store_passphrase: StorePassphrase,
    pub matrix_session: MatrixSession,
    /// The `next_batch` token of the last sync whose response the SDK
    /// processed successfully. `None` until the first sync. Absent in Phase 1
    /// files, which therefore still load.
    #[serde(default)]
    pub sync_token: Option<SyncToken>,
}

/// The only place the store passphrase is turned into, or read from, a
/// string for persistence. `StorePassphrase` itself has no serde support.
mod passphrase_serde {
    use serde::{Deserialize, Deserializer, Serializer};

    use crate::domain::StorePassphrase;

    pub fn serialize<S: Serializer>(p: &StorePassphrase, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(p.expose_secret())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<StorePassphrase, D::Error> {
        String::deserialize(d).map(StorePassphrase::from_persisted)
    }
}

/// Redacts the passphrase and tokens.
impl fmt::Debug for PersistedClientSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PersistedClientSession")
            .field("version", &self.version)
            .field("homeserver_url", &self.homeserver_url)
            .field("sdk_store_path", &self.sdk_store_path)
            .field("sdk_store_passphrase", &self.sdk_store_passphrase)
            .field("user_id", &self.matrix_session.meta.user_id)
            .field("device_id", &self.matrix_session.meta.device_id)
            .field("tokens", &"<redacted>")
            .field("sync_token", &self.sync_token)
            .finish()
    }
}

impl PersistedClientSession {
    pub fn new(
        homeserver_url: HomeserverUrl,
        sdk_store_path: PathBuf,
        sdk_store_passphrase: StorePassphrase,
        matrix_session: MatrixSession,
    ) -> Self {
        Self {
            version: SESSION_FORMAT_VERSION,
            homeserver_url,
            sdk_store_path,
            sdk_store_passphrase,
            matrix_session,
            sync_token: None,
        }
    }

    /// Records a new sync checkpoint and writes it to `path` atomically.
    ///
    /// `self` is only changed when the write succeeded, so a failed write
    /// leaves both the file and the in-memory copy at the previous token.
    pub fn save_sync_token(&mut self, path: &Path, token: SyncToken) -> Result<()> {
        if self.sync_token.as_ref() == Some(&token) {
            return Ok(());
        }
        token
            .check()
            .map_err(|reason| AppError::InvalidSyncCheckpoint {
                path: path.to_owned(),
                reason,
            })?;
        let previous = self.sync_token.replace(token);
        if let Err(e) = self.save(path) {
            self.sync_token = previous;
            return Err(AppError::CheckpointPersist(Box::new(e)));
        }
        Ok(())
    }

    /// Writes the metadata atomically: a 0600 temporary file in the same
    /// directory is written and synced, then renamed over `path`.
    pub fn save(&self, path: &Path) -> Result<()> {
        let json = serde_json::to_vec_pretty(self).map_err(AppError::Serialize)?;
        let dir = path.parent().unwrap_or_else(|| Path::new("."));
        let file_name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "session.json".to_owned());
        let tmp = dir.join(format!(".{file_name}.tmp-{}", std::process::id()));
        // A crashed process with the same PID may have left this file
        // behind; `write_private_file` refuses to reuse an existing file.
        match std::fs::remove_file(&tmp) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                return Err(AppError::io("removing stale", &tmp, e));
            }
            _ => {}
        }

        let result = write_private_file(&tmp, &json)
            .and_then(|()| {
                std::fs::rename(&tmp, path).map_err(|e| AppError::io("renaming into", path, e))
            })
            .and_then(|()| sync_dir(dir));
        if result.is_err() {
            // Best effort: the temp file holds secrets.
            let _ = std::fs::remove_file(&tmp);
        }
        result
    }

    /// Reads and validates the metadata file.
    pub fn load(path: &Path, profile: &ProfileName) -> Result<Self> {
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(AppError::SessionMissing {
                    profile: profile.clone(),
                    path: path.to_owned(),
                });
            }
            Err(e) => return Err(AppError::io("reading", path, e)),
        };
        warn_if_readable_by_others(path);

        // Check the version before parsing the full structure, so a future
        // format gives a clear error instead of a confusing parse failure.
        #[derive(Deserialize)]
        struct VersionOnly {
            version: u32,
        }
        let VersionOnly { version } =
            serde_json::from_slice(&bytes).map_err(|source| AppError::SessionMalformed {
                path: path.to_owned(),
                source,
            })?;
        if version != SESSION_FORMAT_VERSION {
            return Err(AppError::UnsupportedSessionVersion {
                path: path.to_owned(),
                found: version,
                expected: SESSION_FORMAT_VERSION,
            });
        }
        // The sync token is not validated here: a bad checkpoint must not
        // make the profile unusable (login data is still fine, and
        // `sync once --initial` must be able to replace it).
        serde_json::from_slice(&bytes).map_err(|source| AppError::SessionMalformed {
            path: path.to_owned(),
            source,
        })
    }

    /// The saved sync checkpoint, validated. `path` is only used in the
    /// error message.
    pub fn checked_sync_token(&self, path: &Path) -> Result<Option<SyncToken>> {
        match &self.sync_token {
            None => Ok(None),
            Some(token) => {
                token
                    .check()
                    .map_err(|reason| AppError::InvalidSyncCheckpoint {
                        path: path.to_owned(),
                        reason,
                    })?;
                Ok(Some(token.clone()))
            }
        }
    }
}

fn write_private_file(path: &Path, contents: &[u8]) -> Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(path)
        .map_err(|e| AppError::io("creating", path, e))?;
    file.write_all(contents)
        .and_then(|()| file.sync_all())
        .map_err(|e| AppError::io("writing", path, e))
}

fn sync_dir(dir: &Path) -> Result<()> {
    #[cfg(unix)]
    std::fs::File::open(dir)
        .and_then(|d| d.sync_all())
        .map_err(|e| AppError::io("syncing directory", dir, e))?;
    #[cfg(not(unix))]
    let _ = dir;
    Ok(())
}

fn warn_if_readable_by_others(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = std::fs::metadata(path)
            && meta.permissions().mode() & 0o077 != 0
        {
            tracing::warn!(
                path = %path.display(),
                "session file is accessible by other users; expected mode 0600"
            );
        }
    }
    #[cfg(not(unix))]
    let _ = path;
}

#[cfg(test)]
mod tests {
    use super::*;
    use matrix_sdk::{SessionMeta, SessionTokens, ruma::owned_device_id, ruma::owned_user_id};

    fn profile(name: &str) -> ProfileName {
        ProfileName::try_from(name).unwrap()
    }

    fn token(s: &str) -> SyncToken {
        SyncToken::from_sync_response(s.to_owned())
    }

    fn sample() -> PersistedClientSession {
        PersistedClientSession::new(
            HomeserverUrl::parse("http://localhost:8008/").unwrap(),
            PathBuf::from("/data/profiles/alice/sdk-store"),
            StorePassphrase::from_persisted("s3cret-passphrase".to_owned()),
            MatrixSession {
                meta: SessionMeta {
                    user_id: owned_user_id!("@alice:matrix.localhost"),
                    device_id: owned_device_id!("ABCDEFGHIJ"),
                },
                tokens: SessionTokens {
                    access_token: "syt_secret_token".to_owned(),
                    refresh_token: None,
                },
            },
        )
    }

    #[test]
    fn serialization_round_trip() {
        let session = sample();
        let json = serde_json::to_string(&session).unwrap();
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(value["version"], 1);
        assert_eq!(value["homeserver_url"], "http://localhost:8008/");
        assert_eq!(
            value["matrix_session"]["user_id"],
            "@alice:matrix.localhost"
        );
        assert_eq!(value["matrix_session"]["device_id"], "ABCDEFGHIJ");
        let back: PersistedClientSession = serde_json::from_str(&json).unwrap();
        assert_eq!(back, session);
    }

    #[test]
    fn deserializes_known_document() {
        let json = r#"{
            "version": 1,
            "homeserver_url": "http://localhost:8008/",
            "sdk_store_path": "/data/profiles/bob/sdk-store",
            "sdk_store_passphrase": "pp",
            "matrix_session": {
                "user_id": "@bob:matrix.localhost",
                "device_id": "BOBDEVICE",
                "access_token": "tok"
            }
        }"#;
        let s: PersistedClientSession = serde_json::from_str(json).unwrap();
        assert_eq!(s.matrix_session.meta.user_id, "@bob:matrix.localhost");
        assert_eq!(s.matrix_session.meta.device_id, "BOBDEVICE");
        assert_eq!(s.matrix_session.tokens.refresh_token, None);
    }

    #[test]
    fn phase1_file_without_sync_token_loads() {
        let json = r#"{
            "version": 1,
            "homeserver_url": "http://localhost:8008/",
            "sdk_store_path": "/data/profiles/bob/sdk-store",
            "sdk_store_passphrase": "pp",
            "matrix_session": {
                "user_id": "@bob:matrix.localhost",
                "device_id": "BOBDEVICE",
                "access_token": "tok"
            }
        }"#;
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("session.json");
        std::fs::write(&path, json).unwrap();
        let s = PersistedClientSession::load(&path, &profile("bob")).unwrap();
        assert_eq!(s.sync_token, None);
    }

    #[test]
    fn sync_token_is_persisted_and_restored() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("session.json");
        let mut session = sample();
        session.save(&path).unwrap();
        session
            .save_sync_token(&path, token("s72594_4483_1934"))
            .unwrap();
        assert_eq!(session.sync_token, Some(token("s72594_4483_1934")));
        let loaded = PersistedClientSession::load(&path, &profile("alice")).unwrap();
        assert_eq!(loaded, session);
    }

    #[test]
    fn failed_checkpoint_write_keeps_previous_token() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("session.json");
        let mut session = sample();
        session.sync_token = Some(token("old_token"));
        session.save(&path).unwrap();

        // Make the rename fail: the target becomes a non-empty directory.
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        std::fs::write(path.join("keep"), b"x").unwrap();
        let err = session
            .save_sync_token(&path, token("new_token"))
            .unwrap_err();
        assert!(matches!(err, AppError::CheckpointPersist(_)), "{err:?}");
        assert_eq!(session.sync_token, Some(token("old_token")));
    }

    #[test]
    fn invalid_sync_tokens_are_rejected() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("session.json");
        for bad in ["", "has space", "line\nbreak"] {
            let mut session = sample();
            session.sync_token = Some(token(bad));
            session.save(&path).unwrap();
            // The file still loads, but the checkpoint is refused.
            let loaded = PersistedClientSession::load(&path, &profile("alice")).unwrap();
            let err = loaded.checked_sync_token(&path).unwrap_err();
            assert!(
                matches!(err, AppError::InvalidSyncCheckpoint { .. }),
                "{bad:?}: {err:?}"
            );
            let mut session = sample();
            assert!(session.save_sync_token(&path, token(bad)).is_err());
            assert_eq!(session.sync_token, None);
        }
    }

    #[test]
    fn debug_output_hides_secrets() {
        let mut session = sample();
        session.sync_token = Some(token("s123_secret_batch"));
        let out = format!("{session:?}");
        assert!(!out.contains("s123_secret_batch"));
        assert!(!out.contains("s3cret-passphrase"));
        assert!(!out.contains("syt_secret_token"));
        assert!(out.contains("@alice:matrix.localhost"));
    }

    #[test]
    fn save_then_load() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("session.json");
        let session = sample();
        session.save(&path).unwrap();
        assert_eq!(
            PersistedClientSession::load(&path, &profile("alice")).unwrap(),
            session
        );
        // No temporary files left behind.
        let entries: Vec<_> = std::fs::read_dir(tmp.path()).unwrap().collect();
        assert_eq!(entries.len(), 1);
    }

    #[test]
    fn stale_temp_file_of_this_process_does_not_block_saving() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("session.json");
        let stale = tmp
            .path()
            .join(format!(".session.json.tmp-{}", std::process::id()));
        std::fs::write(&stale, b"left by a crashed process").unwrap();
        let session = sample();
        session.save(&path).unwrap();
        assert!(!stale.exists());
        assert_eq!(
            PersistedClientSession::load(&path, &profile("alice")).unwrap(),
            session
        );
    }

    #[test]
    fn save_replaces_existing_file_atomically() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("session.json");
        std::fs::write(&path, b"old contents").unwrap();
        let session = sample();
        session.save(&path).unwrap();
        assert_eq!(
            PersistedClientSession::load(&path, &profile("alice")).unwrap(),
            session
        );
    }

    #[test]
    fn save_failure_leaves_existing_file_untouched() {
        let tmp = tempfile::tempdir().unwrap();
        // Target is a directory: rename fails after the temp file is written.
        let path = tmp.path().join("session.json");
        std::fs::create_dir(&path).unwrap();
        std::fs::write(path.join("keep"), b"x").unwrap();
        assert!(sample().save(&path).is_err());
        assert!(path.join("keep").exists());
        let names: Vec<_> = std::fs::read_dir(tmp.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, vec!["session.json"], "temp file not cleaned up");
    }

    #[cfg(unix)]
    #[test]
    fn saved_file_is_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("session.json");
        sample().save(&path).unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    #[test]
    fn missing_file_is_reported() {
        let tmp = tempfile::tempdir().unwrap();
        let err = PersistedClientSession::load(&tmp.path().join("session.json"), &profile("alice"))
            .unwrap_err();
        assert!(matches!(err, AppError::SessionMissing { .. }), "{err:?}");
    }

    #[test]
    fn malformed_file_is_reported() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("session.json");
        for contents in [&b"not json"[..], b"{\"version\": 1}", b""] {
            std::fs::write(&path, contents).unwrap();
            let err = PersistedClientSession::load(&path, &profile("alice")).unwrap_err();
            assert!(matches!(err, AppError::SessionMalformed { .. }), "{err:?}");
            // The way out names the directory to delete, since `login`
            // refuses while the file exists.
            let msg = err.to_string();
            assert!(
                msg.contains(&format!(
                    "delete the profile directory ({})",
                    tmp.path().display()
                )),
                "{msg}"
            );
        }
    }

    #[test]
    fn unknown_version_is_reported() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("session.json");
        std::fs::write(&path, br#"{"version": 99}"#).unwrap();
        let err = PersistedClientSession::load(&path, &profile("alice")).unwrap_err();
        assert!(
            matches!(err, AppError::UnsupportedSessionVersion { found: 99, .. }),
            "{err:?}"
        );
    }
}
