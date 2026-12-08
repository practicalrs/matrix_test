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

use crate::error::{AppError, Result};

pub const SESSION_FORMAT_VERSION: u32 = 1;

/// Everything needed to rebuild a client and restore its session.
///
/// The metadata file and the SDK store at `sdk_store_path` form one unit:
/// they are created, kept and removed together.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedClientSession {
    pub version: u32,
    pub homeserver_url: String,
    pub sdk_store_path: PathBuf,
    pub sdk_store_passphrase: String,
    pub matrix_session: MatrixSession,
}

/// Redacts the passphrase and tokens.
impl fmt::Debug for PersistedClientSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PersistedClientSession")
            .field("version", &self.version)
            .field("homeserver_url", &self.homeserver_url)
            .field("sdk_store_path", &self.sdk_store_path)
            .field("sdk_store_passphrase", &"<redacted>")
            .field("user_id", &self.matrix_session.meta.user_id)
            .field("device_id", &self.matrix_session.meta.device_id)
            .field("tokens", &"<redacted>")
            .finish()
    }
}

impl PersistedClientSession {
    pub fn new(
        homeserver_url: String,
        sdk_store_path: PathBuf,
        sdk_store_passphrase: String,
        matrix_session: MatrixSession,
    ) -> Self {
        Self {
            version: SESSION_FORMAT_VERSION,
            homeserver_url,
            sdk_store_path,
            sdk_store_passphrase,
            matrix_session,
        }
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
    pub fn load(path: &Path, profile: &str) -> Result<Self> {
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Err(AppError::SessionMissing {
                    profile: profile.to_owned(),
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
        serde_json::from_slice(&bytes).map_err(|source| AppError::SessionMalformed {
            path: path.to_owned(),
            source,
        })
    }
}

/// Generates a random store passphrase: 32 bytes from the thread-local
/// CSPRNG (ChaCha seeded from the OS), hex-encoded.
pub fn generate_store_passphrase() -> String {
    let mut bytes = [0u8; 32];
    rand::fill(&mut bytes);
    bytes.iter().map(|b| format!("{b:02x}")).collect()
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

    fn sample() -> PersistedClientSession {
        PersistedClientSession::new(
            "http://localhost:8008/".to_owned(),
            PathBuf::from("/data/profiles/alice/sdk-store"),
            "s3cret-passphrase".to_owned(),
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
    fn debug_output_hides_secrets() {
        let out = format!("{:?}", sample());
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
            PersistedClientSession::load(&path, "alice").unwrap(),
            session
        );
        // No temporary files left behind.
        let entries: Vec<_> = std::fs::read_dir(tmp.path()).unwrap().collect();
        assert_eq!(entries.len(), 1);
    }

    #[test]
    fn save_replaces_existing_file_atomically() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("session.json");
        std::fs::write(&path, b"old contents").unwrap();
        let session = sample();
        session.save(&path).unwrap();
        assert_eq!(
            PersistedClientSession::load(&path, "alice").unwrap(),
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
        let err =
            PersistedClientSession::load(&tmp.path().join("session.json"), "alice").unwrap_err();
        assert!(matches!(err, AppError::SessionMissing { .. }), "{err:?}");
    }

    #[test]
    fn malformed_file_is_reported() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("session.json");
        for contents in [&b"not json"[..], b"{\"version\": 1}", b""] {
            std::fs::write(&path, contents).unwrap();
            let err = PersistedClientSession::load(&path, "alice").unwrap_err();
            assert!(matches!(err, AppError::SessionMalformed { .. }), "{err:?}");
        }
    }

    #[test]
    fn unknown_version_is_reported() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("session.json");
        std::fs::write(&path, br#"{"version": 99}"#).unwrap();
        let err = PersistedClientSession::load(&path, "alice").unwrap_err();
        assert!(
            matches!(err, AppError::UnsupportedSessionVersion { found: 99, .. }),
            "{err:?}"
        );
    }

    #[test]
    fn passphrases_are_random_and_long() {
        let a = generate_store_passphrase();
        let b = generate_store_passphrase();
        assert_eq!(a.len(), 64);
        assert!(a.chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }
}
