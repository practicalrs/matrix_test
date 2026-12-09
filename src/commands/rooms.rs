//! `matrix-chat rooms list|show|join|leave`

use matrix_sdk::ruma::RoomId;

use crate::app::models::{LeaveOutcome, LeaveRoomResult, RoomFilter, RoomMembership, RoomSummary};
use crate::app::{Access, Application, Predecessors};
use crate::cli::{RoomStateArg, RoomsJoinArgs, RoomsLeaveArgs, RoomsListArgs};
use crate::config::ProfilePaths;
use crate::domain::ProfileName;
use crate::error::Result;

use super::{error_chain, printable};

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
        .map(|r| printable(r.room_id.as_str()).chars().count())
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
            printable(room.room_id.as_str()),
            printable(room.display_name.as_str())
        );
    }
    Ok(())
}

pub async fn show(profile: &ProfilePaths, room_id: &RoomId) -> Result<()> {
    let app = Application::open(profile, Access::ReadOnly).await?;
    let room = app.room(room_id).await?;
    print_room(&room);
    Ok(())
}

pub async fn join(profile: &ProfilePaths, args: &RoomsJoinArgs) -> Result<()> {
    let mut app = Application::open(profile, Access::Exclusive).await?;
    let outcome = app.join(&args.room, &args.via).await?;
    println!("Joined {}", printable(args.room.as_str()));
    print_room(&outcome.room);
    if let Some(e) = outcome.sync_error {
        eprintln!(
            "warning: the follow-up sync failed ({}); run `matrix-chat --profile {} sync once` to refresh local state",
            error_chain(&e),
            app.profile_name()
        );
    }
    Ok(())
}

pub async fn leave(profile: &ProfilePaths, args: &RoomsLeaveArgs) -> Result<()> {
    let mut app = Application::open(profile, Access::Exclusive).await?;
    let predecessors = if args.include_predecessors {
        Predecessors::Include
    } else {
        Predecessors::Refuse
    };
    let plan = app.leave_plan(&args.room_id, predecessors).await?;

    match plan.previous {
        RoomMembership::Invited => println!("Rejecting invitation..."),
        _ => println!("Leaving room..."),
    }
    for p in plan.affected_predecessors() {
        println!(
            "Also leaving predecessor {} ({})",
            printable(p.room_id.as_str()),
            p.membership
        );
    }
    println!();

    let outcome = app.leave(&plan).await?;
    print_leave(&outcome, app.profile_name());
    if let Some(id) = &plan.unknown_predecessor {
        println!(
            "\nNote: this room's predecessor {} is not known locally, so it was not left.",
            printable(id.as_str())
        );
    }
    Ok(())
}

fn print_leave(outcome: &LeaveOutcome, profile: &ProfileName) {
    println!("Room ID:    {}", printable(outcome.room_id.as_str()));
    println!("Previous:   {}", outcome.previous);
    println!("Result:     {}", outcome.result);
    println!(
        "Local:      {}",
        match (&outcome.local_membership, outcome.result) {
            (None, LeaveRoomResult::InvitationRejected) => {
                "not retained (the SDK forgets rejected invitations)".to_owned()
            }
            (None, LeaveRoomResult::Left) => "not retained locally".to_owned(),
            (Some(m), _) if outcome.forgotten_before_sync => format!(
                "{m} (the SDK forgot the room, then the follow-up sync recorded the leave again)"
            ),
            (Some(m), _) => m.to_string(),
        }
    );
    for p in &outcome.predecessors {
        println!(
            "Predecessor {}: {} -> {}",
            printable(p.room_id.as_str()),
            p.previous,
            match &p.local_membership {
                _ if !p.succeeded() => "NOT left (the SDK only logs this failure)".to_owned(),
                Some(m) => m.to_string(),
                None => "not retained locally".to_owned(),
            }
        );
    }
    println!();

    if let Some(e) = &outcome.sync_error {
        println!("Leave operation: successful");
        println!("Synchronization: failed");
        println!();
        println!("The homeserver accepted the leave operation, but the");
        println!("local room state could not be refreshed.");
        println!("Run `matrix-chat --profile {profile} sync once` to refresh it.");
        eprintln!("warning: {}", error_chain(e));
        return;
    }
    match (outcome.result, &outcome.local_membership) {
        (LeaveRoomResult::InvitationRejected, _) => {
            println!("Successfully rejected the invitation.")
        }
        (LeaveRoomResult::Left, None) => println!(
            "Successfully left the room. It is no longer retained locally (the homeserver no longer reports it)."
        ),
        (LeaveRoomResult::Left, Some(_)) => println!("Successfully left the room."),
    }
    if outcome.predecessors.iter().any(|p| !p.succeeded()) {
        println!("Some predecessor rooms could not be left; see above.");
    }
}

fn print_room(room: &RoomSummary) {
    println!("Room ID:    {}", printable(room.room_id.as_str()));
    println!("Name:       {}", printable(room.display_name.as_str()));
    println!("Membership: {}", room.membership);
    println!("Encryption: {}", room.encryption);
}
