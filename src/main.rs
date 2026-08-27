mod api;
mod auth;
mod config;
mod ha;
mod models;
mod stats;
mod storage;

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{bail, Context, Result};
use chrono::{DateTime, Utc};
use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "tempest-aggregator", about, version)]
struct Cli {
    /// Path to the TOML config file.
    #[arg(short, long, default_value = "config.toml", env = "TWA_CONFIG")]
    config: PathBuf,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Run the HTTP server and the Home Assistant poller (default).
    Serve,
    /// Manage API tokens.
    Token {
        #[command(subcommand)]
        command: TokenCommand,
    },
}

#[derive(Subcommand)]
enum TokenCommand {
    /// Create a token. The token value is printed once and never stored in
    /// plaintext.
    Create {
        #[arg(long)]
        name: String,
        /// Comma-separated scopes: read, write.
        #[arg(long, default_value = "read")]
        scopes: String,
    },
    /// List token names and scopes.
    List,
    /// Revoke a token by name.
    Revoke {
        #[arg(long)]
        name: String,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "tempest_aggregator=info,tower_http=info".into()),
        )
        .init();

    let cli = Cli::parse();
    let config = config::load(&cli.config)?;
    let storage = storage::open(&config.storage).await?;

    match cli.command.unwrap_or(Command::Serve) {
        Command::Serve => serve(config, storage).await,
        Command::Token { command } => token_command(command, storage).await,
    }
}

async fn serve(config: config::Config, storage: Arc<dyn storage::Storage>) -> Result<()> {
    let state = api::AppState {
        storage: storage.clone(),
        config: Arc::new(config.clone()),
    };

    ha::spawn_poller(config.home_assistant.clone(), storage);

    let app = api::router(state);
    let listener = tokio::net::TcpListener::bind(&config.server.bind)
        .await
        .with_context(|| format!("binding to {}", config.server.bind))?;
    tracing::info!("listening on {}", config.server.bind);

    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            tokio::signal::ctrl_c().await.ok();
            tracing::info!("shutting down");
        })
        .await?;
    Ok(())
}

async fn token_command(command: TokenCommand, storage: Arc<dyn storage::Storage>) -> Result<()> {
    match command {
        TokenCommand::Create { name, scopes } => {
            let scopes: Vec<String> = scopes
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            if scopes.is_empty() {
                bail!("at least one scope is required");
            }
            for scope in &scopes {
                if scope != auth::SCOPE_READ && scope != auth::SCOPE_WRITE {
                    bail!("unknown scope {scope}; valid scopes: read, write");
                }
            }

            let token = auth::generate_token();
            storage
                .create_token(
                    &name,
                    &auth::hash_token(&token),
                    &scopes,
                    Utc::now().timestamp(),
                )
                .await?;
            println!("Token created. This value is shown only once:");
            println!("{token}");
        }
        TokenCommand::List => {
            let tokens = storage.list_tokens().await?;
            if tokens.is_empty() {
                println!("No tokens.");
            }
            for info in tokens {
                let created = DateTime::<Utc>::from_timestamp(info.created_at, 0)
                    .map(|dt| dt.to_rfc3339())
                    .unwrap_or_default();
                println!(
                    "{}\tscopes={}\tcreated={}",
                    info.name,
                    info.scopes.join(","),
                    created
                );
            }
        }
        TokenCommand::Revoke { name } => {
            if storage.revoke_token(&name).await? {
                println!("Revoked {name}.");
            } else {
                bail!("no token named {name}");
            }
        }
    }
    Ok(())
}
