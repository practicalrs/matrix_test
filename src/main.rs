use std::process::ExitCode;

use clap::Parser;
use tracing_subscriber::EnvFilter;

use matrix_chat::cli::{Cli, Command};
use matrix_chat::commands;
use matrix_chat::config::AppPaths;
use matrix_chat::error::Result;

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
        .with_writer(std::io::stderr)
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

async fn run(cli: Cli) -> Result<()> {
    let app = AppPaths::resolve(cli.data_dir)?;
    let profile = app.profile(&cli.profile)?;
    match &cli.command {
        Command::Login(args) => commands::login::run(&app, &profile, args).await,
        Command::Whoami => commands::whoami::run(&profile).await,
        Command::Logout => commands::logout::run(&profile).await,
    }
}
