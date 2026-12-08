//! `matrix-chat rooms list|show|join`

use crate::app::models::{RoomFilter, RoomSummary};
use crate::app::{Access, Application};
use crate::cli::{RoomStateArg, RoomsJoinArgs, RoomsListArgs};
use crate::config::ProfilePaths;
use crate::error::Result;

use super::printable;

pub async fn list(profile: &ProfilePaths, args: &RoomsListArgs) -> Result<()> {
    let app = Application::open(profile, Access::ReadOnly).await?;
    let (filter, label) = match args.state {
        RoomStateArg::All => (RoomFilter::All, ""),
        RoomStateArg::Joined => (RoomFilter::Joined, "joined "),
        RoomStateArg::Invited => (RoomFilter::Invited, "invited "),
        RoomStateArg::Left => (RoomFilter::Left, "left "),
    };
    let rooms = app.rooms(filter).await;

    if rooms.is_empty() {
        if app.has_synced() {
            println!(
                "No {label}rooms in local state as of the last sync. Run `matrix-chat --profile {} sync once` to refresh.",
                app.profile_name()
            );
        } else {
            // An empty cache says nothing about the server: we never synced.
            println!(
                "No room information is available locally: this profile has not synced yet.\nRun `matrix-chat --profile {} sync once` first.",
                app.profile_name()
            );
        }
        return Ok(());
    }

    let id_width = rooms
        .iter()
        .map(|r| printable(&r.room_id).chars().count())
        .max()
        .unwrap_or(0);
    println!(
        "{:<8}  {:<13}  {:<id_width$}  NAME",
        "STATE", "ENCRYPTION", "ROOM ID"
    );
    for room in &rooms {
        println!(
            "{:<8}  {:<13}  {:<id_width$}  {}",
            room.membership.to_string(),
            room.encryption.to_string(),
            printable(&room.room_id),
            printable(&room.display_name)
        );
    }
    Ok(())
}

pub async fn show(profile: &ProfilePaths, room_id: &str) -> Result<()> {
    let app = Application::open(profile, Access::ReadOnly).await?;
    let room = app.room(room_id).await?;
    print_room(&room);
    Ok(())
}

pub async fn join(profile: &ProfilePaths, args: &RoomsJoinArgs) -> Result<()> {
    let mut app = Application::open(profile, Access::Exclusive).await?;
    let outcome = app.join(&args.room, &args.via).await?;
    println!("Joined {}", printable(&args.room));
    print_room(&outcome.room);
    if let Some(e) = outcome.sync_error {
        eprintln!(
            "warning: the follow-up sync failed ({e}); run `matrix-chat --profile {} sync once` to refresh local state",
            app.profile_name()
        );
    }
    Ok(())
}

fn print_room(room: &RoomSummary) {
    println!("Room ID:    {}", printable(&room.room_id));
    println!("Name:       {}", printable(&room.display_name));
    println!("Membership: {}", room.membership);
    println!("Encryption: {}", room.encryption);
}
