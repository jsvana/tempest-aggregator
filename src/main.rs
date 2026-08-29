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
        /// Metric namespace this token owns (e.g. a house name). When set, the
        /// token may only write metrics under `<prefix>.`. Omit for an
        /// unrestricted (admin) token.
        #[arg(long)]
        prefix: Option<String>,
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

    let backend = config.storage.backend;
    match cli.command.unwrap_or(Command::Serve) {
        Command::Serve => serve(config, storage).await,
        Command::Token { command } => token_command(command, storage, backend).await,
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

    // connect-info makes the peer socket address available to the per-IP rate
    // limiter as a fallback when no forwarded-for header is present.
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown_signal())
    .await?;
    Ok(())
}

/// Resolves when the process receives SIGINT or SIGTERM. As PID 1 in the
/// container the kernel applies no default disposition, so SIGTERM (sent by
/// `docker stop` / Kubernetes) must be handled explicitly or shutdown never runs.
async fn shutdown_signal() {
    let ctrl_c = async {
        tokio::signal::ctrl_c().await.ok();
    };

    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut sig) => {
                sig.recv().await;
            }
            Err(err) => {
                tracing::error!("failed to install SIGTERM handler: {err}");
                std::future::pending::<()>().await;
            }
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {}
        _ = terminate => {}
    }
    tracing::info!("shutting down");
}

async fn token_command(
    command: TokenCommand,
    storage: Arc<dyn storage::Storage>,
    backend: config::StorageBackend,
) -> Result<()> {
    // The memory backend constructs a fresh, empty store per process, so a token
    // written by this CLI invocation is dropped when it exits and never reaches
    // the serving process. Fail loudly instead of reporting a phantom success.
    if backend == config::StorageBackend::Memory {
        bail!(
            "the token CLI does not work with the memory backend (each process gets a \
             separate in-memory store). Use [[auth.static_tokens]] in the config instead."
        );
    }
    match command {
        TokenCommand::Create {
            name,
            scopes,
            prefix,
        } => {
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
                    prefix.as_deref(),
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
                    "{}\tscopes={}\tprefix={}\tcreated={}",
                    info.name,
                    info.scopes.join(","),
                    info.prefix.as_deref().unwrap_or("*"),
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
