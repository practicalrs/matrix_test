//! `matrix-chat messages history|send|watch`
//!
//! Message bodies are untrusted text: everything printed here goes through
//! `printable` / `printable_multiline`.

use crate::app::events::{AppEvent, ConnectionState};
use crate::app::models::{
    ChatMessage, MessageEncryptionState, MessageKind, RoomMembership, RoomSummary,
};
use crate::app::{Access, Application};
use crate::cli::{MessagesHistoryArgs, MessagesSendArgs, MessagesWatchArgs};
use crate::config::ProfilePaths;
use crate::error::{AppError, Result};

use super::{printable, printable_multiline};

pub async fn history(profile: &ProfilePaths, args: &MessagesHistoryArgs) -> Result<()> {
    // Exclusive: decrypting history may write to the SDK's crypto store.
    let app = Application::open(profile, Access::Exclusive).await?;
    let room = app.room(&args.room).await?;
    let page = app
        .message_history(&args.room, args.limit, args.from.as_ref())
        .await?;

    println!("Room: {}", room_label(&room));
    println!();

    if page.messages.is_empty() {
        println!("No messages in this page.");
    } else {
        print_table(&page.messages, args.event_ids);
        println!();
        let n = page.messages.len();
        println!("{n} message{} displayed.", if n == 1 { "" } else { "s" });
    }
    if page.skipped_events > 0 {
        println!(
            "{} other event{} in this page (reactions, edits, redacted or unreadable events) {} not shown.",
            page.skipped_events,
            if page.skipped_events == 1 { "" } else { "s" },
            if page.skipped_events == 1 {
                "is"
            } else {
                "are"
            },
        );
    }
    if page
        .messages
        .iter()
        .any(|m| m.encryption == MessageEncryptionState::Undecryptable)
    {
        println!(
            "Some messages could not be decrypted: this device does not have their keys. Running `matrix-chat --profile {} sync once` may fetch keys sent since the last sync.",
            app.profile_name()
        );
    }
    println!();
    match &page.next_page {
        Some(token) => {
            println!("More history available.");
            println!("Next page token: {}", printable(token.as_str()));
        }
        None => println!("No more history available."),
    }
    Ok(())
}

fn print_table(messages: &[ChatMessage], event_ids: bool) {
    let sender_width = messages
        .iter()
        .map(|m| m.sender.as_str().chars().count())
        .max()
        .unwrap_or(0)
        .max("SENDER".len());
    let id_width = messages
        .iter()
        .map(|m| m.event_id.as_str().chars().count())
        .max()
        .unwrap_or(0);

    let mut header = format!(
        "{:<19}  {:<sender_width$}  {:<5}  ",
        "TIME (UTC)", "SENDER", "ENC"
    );
    if event_ids {
        header.push_str(&format!("{:<id_width$}  ", "EVENT ID"));
    }
    let indent = header.chars().count();
    header.push_str("MESSAGE");
    println!("{header}");

    for m in messages {
        let mut line = format!(
            "{:<19}  {:<sender_width$}  {:<5}  ",
            m.timestamp.format_utc_datetime(),
            printable(m.sender.as_str()),
            encryption_tag(m.encryption),
        );
        if event_ids {
            line.push_str(&format!("{:<id_width$}  ", printable(m.event_id.as_str())));
        }
        // Continuation lines of a multi-line message line up under the
        // message column.
        let text = render_text(m).replace('\n', &format!("\n{}", " ".repeat(indent)));
        line.push_str(&text);
        println!("{line}");
    }
}

fn encryption_tag(state: MessageEncryptionState) -> &'static str {
    match state {
        MessageEncryptionState::Plaintext => "plain",
        MessageEncryptionState::Decrypted => "e2ee",
        MessageEncryptionState::Undecryptable => "utd",
        MessageEncryptionState::Unknown => "?",
    }
}

/// The message as text, safe for the terminal. Never shows ciphertext.
fn render_text(m: &ChatMessage) -> String {
    if m.encryption == MessageEncryptionState::Undecryptable {
        return "[unable to decrypt]".to_owned();
    }
    let body = m.body.as_ref().map(|b| printable_multiline(b.as_str()));
    match (m.kind, body) {
        (MessageKind::Text, Some(body)) => body,
        (MessageKind::Notice, Some(body)) => format!("[notice] {body}"),
        (MessageKind::Emote, Some(body)) => {
            format!("* {} {body}", printable(m.sender.as_str()))
        }
        _ => "[unsupported message type]".to_owned(),
    }
}

pub async fn send(profile: &ProfilePaths, args: &MessagesSendArgs) -> Result<()> {
    let app = Application::open(profile, Access::Exclusive).await?;
    let room = require_joined(app.room(&args.room).await?)?;

    println!("Sending message...");
    println!();
    println!("Room:       {}", room_label(&room));
    println!("Sender:     {}", app.user_id());
    println!(
        "Message:    {}",
        printable_multiline(args.body.as_str()).replace('\n', "\n            ")
    );
    println!();

    let sent = app.send_text_message(&args.room, args.body.clone()).await?;
    println!("Status:     {}", sent.status);
    println!("Event ID:   {}", printable(sent.event_id.as_str()));
    Ok(())
}

pub async fn watch(profile: &ProfilePaths, args: &MessagesWatchArgs) -> Result<()> {
    let mut app = Application::open(profile, Access::LongRunning).await?;
    if !app.has_synced() {
        return Err(AppError::NoSyncCheckpoint {
            profile: app.profile_name().clone(),
        });
    }
    let room = require_joined(app.room(&args.room).await?)?;
    println!("Connected as {}", app.user_id());
    println!();
    println!(
        "Watching room: {}. Press Ctrl+C to stop.",
        room_label(&room)
    );
    println!();

    let shutdown = async {
        tokio::signal::ctrl_c().await.map_err(AppError::Signal)?;
        Ok(())
    };
    let event_ids = args.event_ids;
    let watched = args.room.clone();
    app.watch_messages(&args.room, shutdown, |event| match event {
        AppEvent::MessageReceived(m) => {
            if event_ids {
                println!(
                    "[{}] {} ({}):",
                    m.timestamp.format_utc_time(),
                    printable(m.sender.as_str()),
                    printable(m.event_id.as_str())
                );
            } else {
                println!(
                    "[{}] {}:",
                    m.timestamp.format_utc_time(),
                    printable(m.sender.as_str())
                );
            }
            println!("{}", render_text(&m));
            println!();
        }
        AppEvent::TimelineGap(_) => {
            println!("(The server skipped some earlier messages in this room; use `messages history` to read them.)");
            println!();
        }
        AppEvent::RoomUpdated { previous, current }
            if current.room_id == watched && previous.membership != current.membership =>
        {
            println!(
                "(Your membership in this room changed: {} -> {}.)",
                previous.membership, current.membership
            );
            println!();
        }
        AppEvent::ConnectionStateChanged(ConnectionState::Disconnected) => {
            eprintln!("Disconnected.");
        }
        AppEvent::SyncStopped => println!("Stopped watching."),
        _ => {}
    })
    .await
}

/// Refuses a room the user has not joined before anything is printed. The
/// Matrix adapter checks again right before it acts.
fn require_joined(room: RoomSummary) -> Result<RoomSummary> {
    if room.membership == RoomMembership::Joined {
        Ok(room)
    } else {
        Err(AppError::RoomNotJoined {
            room: room.room_id,
            membership: room.membership,
        })
    }
}

fn room_label(room: &RoomSummary) -> String {
    let name = printable(room.display_name.as_str());
    let id = printable(room.room_id.as_str());
    if name == id {
        id
    } else {
        format!("{name} ({id})")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::models::{MessageBody, MessageTimestamp};
    use matrix_sdk::ruma::{owned_event_id, owned_room_id, owned_user_id};

    fn message(kind: MessageKind, body: Option<&str>, enc: MessageEncryptionState) -> ChatMessage {
        ChatMessage {
            event_id: owned_event_id!("$e"),
            room_id: owned_room_id!("!r:x"),
            sender: owned_user_id!("@bob:x"),
            timestamp: MessageTimestamp::from_millis(0),
            kind,
            body: body.map(|b| MessageBody::from_received(b.to_owned())),
            encryption: enc,
        }
    }

    #[test]
    fn renders_each_kind_safely() {
        use MessageEncryptionState::*;
        assert_eq!(
            render_text(&message(
                MessageKind::Text,
                Some("hi\n\u{1b}[31mred"),
                Plaintext
            )),
            "hi\n\u{FFFD}[31mred"
        );
        assert_eq!(
            render_text(&message(MessageKind::Notice, Some("bot"), Decrypted)),
            "[notice] bot"
        );
        assert_eq!(
            render_text(&message(MessageKind::Emote, Some("waves"), Plaintext)),
            "* @bob:x waves"
        );
        assert_eq!(
            render_text(&message(MessageKind::Unsupported, None, Plaintext)),
            "[unsupported message type]"
        );
        assert_eq!(
            render_text(&message(MessageKind::Unsupported, None, Undecryptable)),
            "[unable to decrypt]"
        );
    }
}
