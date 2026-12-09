use std::process::ExitCode;

use clap::Parser;
use tracing_subscriber::EnvFilter;

use matrix_chat::cli::{Cli, Command, MessagesCommand, RoomsCommand, SyncCommand};
use matrix_chat::commands;
use matrix_chat::config::AppPaths;
use matrix_chat::error::Result;
use matrix_chat::matrix::synchronization::redact_sync_token;

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();

    // Logs go to stderr. Default: this app's warnings only; override with
    // RUST_LOG (e.g. `RUST_LOG=info`).
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("matrix_chat=warn")),
        )
        .with_writer(|| RedactingStderr)
        .init();

    match run(cli).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            let mut source = std::error::Error::source(&err);
            while let Some(cause) = source {
                eprintln!("  caused by: {cause}");
                source = cause.source();
            }
            ExitCode::FAILURE
        }
    }
}

/// Log writer that removes sync tokens. The SDK's own HTTP logs include
/// request URLs, and `/sync` URLs carry the token as `since=`. Each log
/// event arrives here as one formatted write.
struct RedactingStderr;

impl std::io::Write for RedactingStderr {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let mut stderr = std::io::stderr().lock();
        match std::str::from_utf8(buf) {
            Ok(text) if text.contains("since=") => {
                stderr.write_all(redact_sync_token(text).as_bytes())?
            }
            _ => stderr.write_all(buf)?,
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        std::io::stderr().flush()
    }
}

async fn run(cli: Cli) -> Result<()> {
    let app = AppPaths::resolve(cli.data_dir)?;
    let profile = app.profile(&cli.profile);
    match &cli.command {
        Command::Login(args) => commands::login::run(&app, &profile, args).await,
        Command::Whoami => commands::whoami::run(&profile).await,
        Command::Logout => commands::logout::run(&profile).await,
        Command::Sync(SyncCommand::Once(args)) => commands::sync::once(&profile, args).await,
        Command::Sync(SyncCommand::Watch) => commands::sync::watch(&profile).await,
        Command::Rooms(RoomsCommand::List(args)) => commands::rooms::list(&profile, args).await,
        Command::Rooms(RoomsCommand::Show { room_id }) => {
            commands::rooms::show(&profile, room_id).await
        }
        Command::Rooms(RoomsCommand::Join(args)) => commands::rooms::join(&profile, args).await,
        Command::Rooms(RoomsCommand::Leave(args)) => commands::rooms::leave(&profile, args).await,
        Command::Messages(MessagesCommand::History(args)) => {
            commands::messages::history(&profile, args).await
        }
        Command::Messages(MessagesCommand::Send(args)) => {
            commands::messages::send(&profile, args).await
        }
        Command::Messages(MessagesCommand::Watch(args)) => {
            commands::messages::watch(&profile, args).await
        }
    }
}
