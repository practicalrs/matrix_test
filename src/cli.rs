//! Command-line interface definition.
//!
//! This is the boundary where external input becomes typed values: clap
//! parses each argument with its type's `FromStr` (Ruma identifiers and the
//! domain newtypes), so invalid input is rejected with a usage error before
//! any command runs, and nothing past this point handles raw strings.

use std::path::PathBuf;

use clap::{Parser, Subcommand};
use matrix_sdk::ruma::{OwnedRoomId, OwnedRoomOrAliasId, OwnedServerName};

use crate::domain::{HomeserverUrl, LoginIdentifier, ProfileName};

/// Minimal headless Matrix client: login, sync and room discovery.
#[derive(Debug, Parser)]
#[command(name = "matrix-chat", version, about)]
pub struct Cli {
    /// Profile to use. Each profile has its own session, device and store.
    #[arg(long, global = true, default_value = "default")]
    pub profile: ProfileName,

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
    /// Synchronize local state with the homeserver.
    #[command(subcommand)]
    Sync(SyncCommand),
    /// List, inspect, join and leave rooms.
    #[command(subcommand)]
    Rooms(RoomsCommand),
}

#[derive(Debug, Subcommand)]
pub enum SyncCommand {
    /// Run one sync from the saved checkpoint, save the new one, and exit.
    Once(SyncOnceArgs),
    /// Sync continuously until Ctrl+C, saving a checkpoint after each response.
    Watch,
}

#[derive(Debug, clap::Args)]
pub struct SyncOnceArgs {
    /// Ignore the saved checkpoint and run a full initial sync.
    #[arg(long)]
    pub initial: bool,
}

#[derive(Debug, Subcommand)]
pub enum RoomsCommand {
    /// List rooms known locally (run `sync once` first to refresh).
    List(RoomsListArgs),
    /// Show one room from local state.
    Show {
        /// Room ID, e.g. `!abc:matrix.localhost` or `!abc` (room version 12).
        room_id: OwnedRoomId,
    },
    /// Join a room by ID or alias, or accept an invitation.
    Join(RoomsJoinArgs),
    /// Leave a joined room, or reject an invitation.
    Leave(RoomsLeaveArgs),
}

#[derive(Debug, clap::Args)]
pub struct RoomsListArgs {
    /// Which rooms to list.
    #[arg(long, value_enum, default_value_t = RoomStateArg::All)]
    pub state: RoomStateArg,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum RoomStateArg {
    All,
    Joined,
    Invited,
    Left,
}

#[derive(Debug, clap::Args)]
pub struct RoomsJoinArgs {
    /// Room ID (`!abc:server`) or alias (`#name:server`).
    pub room: OwnedRoomOrAliasId,

    /// Server to join through (repeatable). Only needed for a room ID on
    /// another server.
    #[arg(long, value_name = "SERVER")]
    pub via: Vec<OwnedServerName>,
}

#[derive(Debug, clap::Args)]
pub struct RoomsLeaveArgs {
    /// Room ID, e.g. `!abc:matrix.localhost` or `!abc` (room version 12).
    /// Aliases are not accepted.
    pub room_id: OwnedRoomId,

    /// Also leave the older rooms this room replaced. The SDK always leaves
    /// the whole upgrade chain, so without this flag such a room is refused.
    #[arg(long)]
    pub include_predecessors: bool,
}

#[derive(Debug, clap::Args)]
pub struct LoginArgs {
    /// Homeserver base URL (not the Matrix server name).
    #[arg(long, default_value = "http://localhost:8008")]
    pub homeserver: HomeserverUrl,

    /// Username: a localpart like `alice` or a full ID like `@alice:matrix.localhost`.
    #[arg(long)]
    pub user: LoginIdentifier,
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
        assert_eq!(cli.profile.as_str(), "alice");
        let Command::Login(args) = cli.command else {
            panic!("expected login");
        };
        assert_eq!(args.user, LoginIdentifier::Localpart("alice".to_owned()));
        assert_eq!(args.homeserver.as_str(), "http://localhost:8008/");
    }

    #[test]
    fn parses_sync_and_rooms() {
        let cli =
            Cli::try_parse_from(["matrix-chat", "--profile", "alice", "sync", "once"]).unwrap();
        assert!(matches!(
            cli.command,
            Command::Sync(SyncCommand::Once(SyncOnceArgs { initial: false }))
        ));
        let cli = Cli::try_parse_from(["matrix-chat", "sync", "watch"]).unwrap();
        assert!(matches!(cli.command, Command::Sync(SyncCommand::Watch)));

        let cli = Cli::try_parse_from(["matrix-chat", "rooms", "list"]).unwrap();
        let Command::Rooms(RoomsCommand::List(args)) = cli.command else {
            panic!("expected rooms list");
        };
        assert_eq!(args.state, RoomStateArg::All);
        for (arg, want) in [
            ("joined", RoomStateArg::Joined),
            ("invited", RoomStateArg::Invited),
            ("left", RoomStateArg::Left),
            ("all", RoomStateArg::All),
        ] {
            let cli =
                Cli::try_parse_from(["matrix-chat", "rooms", "list", "--state", arg]).unwrap();
            let Command::Rooms(RoomsCommand::List(args)) = cli.command else {
                panic!("expected rooms list");
            };
            assert_eq!(args.state, want);
        }
        assert!(Cli::try_parse_from(["matrix-chat", "rooms", "list", "--state", "x"]).is_err());

        let cli = Cli::try_parse_from([
            "matrix-chat",
            "rooms",
            "join",
            "#rust-playground:matrix.localhost",
        ])
        .unwrap();
        let Command::Rooms(RoomsCommand::Join(args)) = cli.command else {
            panic!("expected rooms join");
        };
        assert_eq!(args.room.as_str(), "#rust-playground:matrix.localhost");
        assert!(args.room.is_room_alias_id());
        assert!(args.via.is_empty());

        // Room IDs are kept exactly as typed, legacy or room version 12.
        for id in [
            "!abc:matrix.localhost",
            "!9M9DRnIiOU0wSJrMXQGvvwl2nMfkZ8KbMt_IrbzEkIg",
        ] {
            let cli = Cli::try_parse_from(["matrix-chat", "rooms", "leave", id]).unwrap();
            let Command::Rooms(RoomsCommand::Leave(args)) = cli.command else {
                panic!("expected rooms leave");
            };
            assert_eq!(args.room_id.as_str(), id);
            assert!(!args.include_predecessors);
        }
        let cli = Cli::try_parse_from([
            "matrix-chat",
            "rooms",
            "leave",
            "!abc",
            "--include-predecessors",
        ])
        .unwrap();
        let Command::Rooms(RoomsCommand::Leave(args)) = cli.command else {
            panic!("expected rooms leave");
        };
        assert!(args.include_predecessors);
    }

    #[test]
    fn rejects_invalid_input_at_the_boundary() {
        for args in [
            &["matrix-chat", "--profile", "../bob", "whoami"][..],
            &["matrix-chat", "--profile", "", "whoami"],
            &["matrix-chat", "rooms", "show", "#alias:matrix.localhost"],
            &["matrix-chat", "rooms", "show", "abc"],
            &["matrix-chat", "rooms", "leave", "#alias:matrix.localhost"],
            &["matrix-chat", "rooms", "join", "abc"],
            &[
                "matrix-chat",
                "rooms",
                "join",
                "!a:x",
                "--via",
                "bad server",
            ],
            &[
                "matrix-chat",
                "login",
                "--user",
                "alice",
                "--homeserver",
                "ftp://x",
            ],
            &["matrix-chat", "login", "--user", "@alice"],
        ] {
            assert!(Cli::try_parse_from(args).is_err(), "accepted {args:?}");
        }
    }

    #[test]
    fn parses_join_by_id_with_via() {
        let cli = Cli::try_parse_from([
            "matrix-chat",
            "rooms",
            "join",
            "!abc:other.example",
            "--via",
            "other.example",
        ])
        .unwrap();
        let Command::Rooms(RoomsCommand::Join(args)) = cli.command else {
            panic!("expected rooms join");
        };
        assert!(args.room.is_room_id());
        assert_eq!(args.via[0].as_str(), "other.example");
    }

    #[test]
    fn has_no_password_argument() {
        let result =
            Cli::try_parse_from(["matrix-chat", "login", "--user", "alice", "--password", "x"]);
        assert!(result.is_err());
    }
}
