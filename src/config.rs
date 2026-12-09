//! Profiles and filesystem layout.
//!
//! ```text
//! <data dir>/profiles/<profile>/session.json
//! <data dir>/profiles/<profile>/sdk-store/
//! <data dir>/profiles/<profile>/lock          (held while a command writes)
//! ```
//!
//! This module knows nothing about the Matrix SDK.

use std::path::{Path, PathBuf};

use directories::ProjectDirs;

use crate::domain::ProfileName;
use crate::error::{AppError, Result};

const APP_NAME: &str = "matrix-chat";
const PROFILES_DIR: &str = "profiles";
const SESSION_FILE: &str = "session.json";
const SDK_STORE_DIR: &str = "sdk-store";
const LOCK_FILE: &str = "lock";

/// Root of the application's data directory.
#[derive(Debug, Clone)]
pub struct AppPaths {
    root: PathBuf,
}

impl AppPaths {
    /// Uses `override_dir` when given, otherwise the platform data directory
    /// (`$XDG_DATA_HOME/matrix-chat` on Linux).
    pub fn resolve(override_dir: Option<PathBuf>) -> Result<Self> {
        let root = match override_dir {
            Some(dir) => dir,
            None => ProjectDirs::from("", "", APP_NAME)
                .ok_or(AppError::DataDirUnavailable)?
                .data_dir()
                .to_path_buf(),
        };
        Ok(Self::new(root))
    }

    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn profiles_dir(&self) -> PathBuf {
        self.root.join(PROFILES_DIR)
    }

    /// Paths for one profile. `ProfileName` is validated on construction,
    /// so the result always lies inside the profiles directory.
    pub fn profile(&self, name: &ProfileName) -> ProfilePaths {
        let dir = self.profiles_dir().join(name.as_str());
        ProfilePaths {
            name: name.clone(),
            session_file: dir.join(SESSION_FILE),
            sdk_store: dir.join(SDK_STORE_DIR),
            lock_file: dir.join(LOCK_FILE),
            dir,
        }
    }
}

/// Filesystem locations belonging to a single profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfilePaths {
    pub name: ProfileName,
    pub dir: PathBuf,
    pub session_file: PathBuf,
    pub sdk_store: PathBuf,
    pub lock_file: PathBuf,
}

impl ProfilePaths {
    /// Creates the profile directory (and its parents) with owner-only
    /// permissions. The SDK store directory is not created.
    pub fn create_profile_dir(&self, app: &AppPaths) -> Result<()> {
        for dir in [app.root(), &app.profiles_dir(), &self.dir] {
            create_private_dir(dir)?;
        }
        Ok(())
    }

    /// Like [`create_profile_dir`](Self::create_profile_dir), and also
    /// creates the SDK store directory.
    pub fn create_dirs(&self, app: &AppPaths) -> Result<()> {
        self.create_profile_dir(app)?;
        create_private_dir(&self.sdk_store)
    }
}

/// An exclusive, advisory lock on a profile, held until dropped.
///
/// Only one process per profile may log in, sync, join, leave, send or log
/// out at a time: two sync loops would race on the saved sync checkpoint,
/// and two logins on the profile's SDK store. The OS releases the
/// lock if the process dies, so a stale lock file is harmless.
#[derive(Debug)]
pub struct ProfileLock {
    _file: std::fs::File,
}

impl ProfileLock {
    pub fn acquire(profile: &ProfilePaths) -> Result<Self> {
        let path = &profile.lock_file;
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options
            .open(path)
            .map_err(|e| AppError::io("opening lock file", path, e))?;
        match file.try_lock() {
            Ok(()) => Ok(Self { _file: file }),
            Err(std::fs::TryLockError::WouldBlock) => Err(AppError::ProfileLocked {
                profile: profile.name.clone(),
                path: path.clone(),
            }),
            Err(std::fs::TryLockError::Error(e)) => Err(AppError::io("locking", path, e)),
        }
    }
}

/// Creates `dir` if needed and restricts it to the owner (0700 on Unix).
pub fn create_private_dir(dir: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
            .map_err(|e| AppError::io("creating directory", dir, e))?;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
            .map_err(|e| AppError::io("setting permissions on", dir, e))?;
    }
    #[cfg(not(unix))]
    std::fs::create_dir_all(dir).map_err(|e| AppError::io("creating directory", dir, e))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(s: &str) -> ProfileName {
        ProfileName::try_from(s).unwrap()
    }

    #[test]
    fn profile_paths_follow_layout() {
        let app = AppPaths::new("/data/matrix-chat");
        let p = app.profile(&name("alice"));
        assert_eq!(p.dir, Path::new("/data/matrix-chat/profiles/alice"));
        assert_eq!(
            p.session_file,
            Path::new("/data/matrix-chat/profiles/alice/session.json")
        );
        assert_eq!(
            p.sdk_store,
            Path::new("/data/matrix-chat/profiles/alice/sdk-store")
        );
    }

    #[test]
    fn profiles_are_isolated() {
        let app = AppPaths::new("/data");
        let alice = app.profile(&name("alice"));
        let bob = app.profile(&name("bob"));
        assert_ne!(alice.dir, bob.dir);
        assert_ne!(alice.session_file, bob.session_file);
        assert_ne!(alice.sdk_store, bob.sdk_store);
        assert!(!alice.sdk_store.starts_with(&bob.dir));
        assert!(!bob.sdk_store.starts_with(&alice.dir));
    }

    #[test]
    fn profile_dir_stays_inside_profiles_dir() {
        let app = AppPaths::new("/data");
        for good in ["alice", "alice-dev_2", "x"] {
            let p = app.profile(&name(good));
            assert_eq!(p.dir.parent(), Some(app.profiles_dir().as_path()));
        }
    }

    #[test]
    fn profile_lock_is_exclusive() {
        let tmp = tempfile::tempdir().unwrap();
        let app = AppPaths::new(tmp.path());
        let p = app.profile(&name("alice"));
        p.create_dirs(&app).unwrap();
        let lock = ProfileLock::acquire(&p).unwrap();
        assert!(matches!(
            ProfileLock::acquire(&p),
            Err(AppError::ProfileLocked { .. })
        ));
        // Another profile is unaffected.
        let bob = app.profile(&name("bob"));
        bob.create_dirs(&app).unwrap();
        let _bob_lock = ProfileLock::acquire(&bob).unwrap();
        drop(lock);
        assert!(ProfileLock::acquire(&p).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn create_dirs_uses_owner_only_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let app = AppPaths::new(tmp.path().join("root"));
        let p = app.profile(&name("alice"));
        p.create_dirs(&app).unwrap();
        for dir in [app.root(), &app.profiles_dir(), &p.dir, &p.sdk_store] {
            let mode = std::fs::metadata(dir).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o700, "{}", dir.display());
        }
    }
}
