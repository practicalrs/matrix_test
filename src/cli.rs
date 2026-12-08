//! Command-line interface definition.

use std::path::PathBuf;

use clap::{Parser, Subcommand};

/// Minimal Matrix client: login, session restore and logout.
#[derive(Debug, Parser)]
#[command(name = "matrix-chat", version, about)]
pub struct Cli {
    /// Profile to use. Each profile has its own session, device and store.
    #[arg(long, global = true, default_value = "default")]
    pub profile: String,

    /// Override the application data directory.
    #[arg(long, global = true, value_name = "DIR")]
    pub data_dir: Option<PathBuf>,

    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Log in with a username and password (the password is prompted for).
    Login(LoginArgs),
    /// Restore the saved session and show who is logged in.
    Whoami,
    /// Log out on the homeserver and delete the profile's local data.
    Logout,
}

#[derive(Debug, clap::Args)]
pub struct LoginArgs {
    /// Homeserver base URL (not the Matrix server name).
    #[arg(long, default_value = "http://localhost:8008")]
    pub homeserver: String,

    /// Username: a localpart like `alice` or a full ID like `@alice:matrix.localhost`.
    #[arg(long)]
    pub user: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn cli_is_well_formed() {
        Cli::command().debug_assert();
    }

    #[test]
    fn parses_login() {
        let cli = Cli::try_parse_from([
            "matrix-chat",
            "--profile",
            "alice",
            "login",
            "--homeserver",
            "http://localhost:8008",
            "--user",
            "alice",
        ])
        .unwrap();
        assert_eq!(cli.profile, "alice");
        let Command::Login(args) = cli.command else {
            panic!("expected login");
        };
        assert_eq!(args.user, "alice");
    }

    #[test]
    fn has_no_password_argument() {
        let result =
            Cli::try_parse_from(["matrix-chat", "login", "--user", "alice", "--password", "x"]);
        assert!(result.is_err());
    }
}
