use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use clap::{Parser, Subcommand};
use surftap::{Hub, HubConfig};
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
        /// Defaults to $XDG_DATA_HOME/surftap or ~/.local/share/surftap.
        #[arg(long, env = "SURFTAP_DATA_DIR")]
        data_dir: Option<PathBuf>,
        /// Hostnames accepted in the Host header besides loopback (comma-separated).
        #[arg(
            long = "allowed-host",
            env = "SURFTAP_ALLOWED_HOSTS",
            value_delimiter = ','
        )]
        allowed_hosts: Vec<String>,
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
    // Logs go to stderr: `surftap mcp` speaks JSON-RPC on stdout.
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .init();

    let cli = Cli::parse();
    match cli.command {
        Command::Serve {
            bind,
            data_dir,
            allowed_hosts,
        } => {
            let data_dir = data_dir
                .or_else(surftap::default_data_dir)
                .ok_or("no data dir: set SURFTAP_DATA_DIR or HOME")?;
            let hub = Arc::new(Hub::load(HubConfig {
                data_dir: data_dir.clone(),
                allowed_hosts,
            })?);
            let listener = TcpListener::bind(bind).await?;
            let local_addr = listener.local_addr()?;
            let shutdown = surftap::shutdown_signal()?;
            info!(
                %local_addr,
                data_dir = %data_dir.display(),
                hub_id = %hub.identity.hub_id,
                paired = hub.extensions.len(),
                "surftap hub listening"
            );
            surftap::serve_with_shutdown(listener, hub, shutdown).await?;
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
