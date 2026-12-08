//! `matrix-chat sync once` and `matrix-chat sync watch`

use crate::app::events::{AppEvent, ConnectionState};
use crate::app::models::{RoomCounts, RoomSummary};
use crate::app::{Access, Application};
use crate::cli::SyncOnceArgs;
use crate::config::ProfilePaths;
use crate::error::{AppError, Result};

use super::printable;

pub async fn once(profile: &ProfilePaths, args: &SyncOnceArgs) -> Result<()> {
    let mut app = Application::open(profile, Access::Exclusive).await?;
    let summary = app.sync_once(args.initial).await?;

    println!("Profile:    {}", app.profile_name());
    println!("User ID:    {}", app.user_id());
    println!(
        "Sync:       {}",
        if summary.initial {
            "initial (no checkpoint used)"
        } else {
            "incremental (resumed from saved checkpoint)"
        }
    );
    println!(
        "Updated:    {}",
        describe_counts(&summary.rooms_in_response, "room")
    );
    println!(
        "Known:      {}",
        describe_counts(&summary.local_rooms, "room")
    );
    println!("Checkpoint: saved");
    Ok(())
}

pub async fn watch(profile: &ProfilePaths) -> Result<()> {
    let mut app = Application::open(profile, Access::LongRunning).await?;
    println!(
        "Syncing profile `{}` as {}. Press Ctrl+C to stop.",
        app.profile_name(),
        app.user_id()
    );

    let shutdown = async {
        tokio::signal::ctrl_c().await.map_err(AppError::Signal)?;
        Ok(())
    };
    app.watch(shutdown, print_event).await
}

fn print_event(event: AppEvent) {
    match event {
        AppEvent::SyncStarted { resumed: true } => {
            println!("Resuming from the saved checkpoint")
        }
        AppEvent::SyncStarted { resumed: false } => {
            println!("No checkpoint saved; running an initial sync")
        }
        AppEvent::ConnectionStateChanged(ConnectionState::Connecting) => {
            println!("Connecting...")
        }
        AppEvent::ConnectionStateChanged(ConnectionState::Connected) => {
            println!("Connected; synchronized")
        }
        AppEvent::ConnectionStateChanged(ConnectionState::Disconnected) => {
            println!("Disconnected")
        }
        AppEvent::RoomAdded(room) => println!("+ {}", describe_room(&room)),
        AppEvent::RoomUpdated { previous, current } => {
            let mut changes = Vec::new();
            if previous.membership != current.membership {
                changes.push(format!(
                    "membership {} -> {}",
                    previous.membership, current.membership
                ));
            }
            if previous.display_name != current.display_name {
                changes.push(format!(
                    "name \"{}\" -> \"{}\"",
                    printable(&previous.display_name),
                    printable(&current.display_name)
                ));
            }
            if previous.encryption != current.encryption {
                changes.push(format!(
                    "encryption {} -> {}",
                    previous.encryption, current.encryption
                ));
            }
            println!("~ {}: {}", printable(&current.room_id), changes.join(", "));
        }
        AppEvent::RoomRemoved(room_id) => println!("- {}", printable(&room_id)),
        AppEvent::SyncStopped => println!("Synchronization stopped"),
    }
}

fn describe_room(room: &RoomSummary) -> String {
    format!(
        "{} \"{}\" ({}, {})",
        printable(&room.room_id),
        printable(&room.display_name),
        room.membership,
        room.encryption
    )
}

pub(crate) fn describe_counts(counts: &RoomCounts, noun: &str) -> String {
    let total = counts.total();
    let mut s = format!("{total} {noun}{}", if total == 1 { "" } else { "s" });
    if total > 0 {
        s.push_str(&format!(
            " (joined {}, invited {}, left {}",
            counts.joined, counts.invited, counts.left
        ));
        if counts.other > 0 {
            s.push_str(&format!(", other {}", counts.other));
        }
        s.push(')');
    }
    s
}
