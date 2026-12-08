pub mod login;
pub mod logout;
pub mod whoami;

use crate::config::ProfilePaths;
use crate::error::{AppError, Result};
use crate::matrix::PersistedClientSession;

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
