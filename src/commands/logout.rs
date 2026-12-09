//! `matrix-chat logout`

use crate::app::authentication;
use crate::config::ProfilePaths;
use crate::error::Result;

pub async fn run(profile: &ProfilePaths) -> Result<()> {
    authentication::logout(profile).await?;
    println!("Logged out profile `{}`", profile.name);
    Ok(())
}
