use std::net::SocketAddr;
use std::path::PathBuf;

use clap::{Parser, Subcommand};
use tokio::net::TcpListener;
use tracing::info;
use tracing_subscriber::EnvFilter;

#[derive(Debug, Parser)]
#[command(name = "surftap", version, about = "Cross-browser MCP hub and CLI")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Start the SurfTap hub server (WebSocket + MCP).
    Serve {
        #[arg(long, env = "SURFTAP_BIND", default_value = "127.0.0.1:47831")]
        bind: SocketAddr,
        #[arg(long, env = "SURFTAP_DATA_DIR")]
        data_dir: Option<PathBuf>,
    },
    /// Bridge stdio MCP clients to a running SurfTap hub.
    Mcp {
        #[arg(
            long,
            env = "SURFTAP_HUB_URL",
            default_value = "http://127.0.0.1:47831"
        )]
        hub: String,
    },
    /// Generate a short-lived pairing code for a browser extension.
    Pair,
    /// List paired browser targets and their status.
    Targets,
    /// Manage saved pre-mutation bookmark snapshots.
    Snapshots,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let cli = Cli::parse();
    match cli.command {
        Command::Serve { bind, data_dir } => {
            let listener = TcpListener::bind(bind).await?;
            let local_addr = listener.local_addr()?;
            info!(%local_addr, ?data_dir, "surftap hub listening");
            surftap::serve_with_shutdown(listener, shutdown_signal()).await?;
        }
        Command::Mcp { hub } => {
            eprintln!("surftap mcp bridge to {hub} is not implemented in the initial scaffold yet");
            std::process::exit(2);
        }
        Command::Pair | Command::Targets | Command::Snapshots => {
            eprintln!("command is not implemented in the initial scaffold yet");
            std::process::exit(2);
        }
    }

    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sig.recv().await;
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}
