use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use clap::{Args, Parser, Subcommand};
use surftap::client::{self, AdminClient};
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
        #[arg(long, env = "SURFTAP_BIND", default_value = "127.0.0.1:8277")]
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
        /// WebSocket URL extensions use to reach this hub, put in pairing
        /// strings (e.g. wss://hub.example.ts.net/ws). Defaults to
        /// ws://127.0.0.1:<port>/ws.
        #[arg(long, env = "SURFTAP_PUBLIC_URL", value_parser = parse_ws_url)]
        public_url: Option<String>,
    },
    /// Bridge a stdio MCP client to a running SurfTap hub. The token comes
    /// from SURFTAP_TOKEN or --token-file, never the command line.
    Mcp {
        #[arg(long, env = "SURFTAP_HUB_URL", default_value = "http://127.0.0.1:8277")]
        hub: String,
        /// A file holding the stp_ token; used instead of SURFTAP_TOKEN.
        #[arg(long)]
        token_file: Option<PathBuf>,
    },
    /// Pair a browser extension: print a pairing string, then confirm its code.
    Pair {
        #[command(flatten)]
        admin: AdminArgs,
    },
    /// List, rename, alias, or revoke paired browser targets.
    Targets {
        #[command(flatten)]
        admin: AdminArgs,
        #[command(subcommand)]
        action: Option<TargetsAction>,
    },
    /// Create, list, change, or revoke the named tokens MCP clients use.
    Tokens {
        #[command(flatten)]
        admin: AdminArgs,
        #[command(subcommand)]
        action: Option<TokensAction>,
    },
    /// Print a one-time sign-in link for the admin web UI.
    Admin {
        #[command(flatten)]
        admin: AdminArgs,
        #[command(subcommand)]
        action: Option<AdminAction>,
    },
    /// Show recent calls agents and the admin made to browsers.
    Activity {
        #[command(flatten)]
        admin: AdminArgs,
        /// How many calls to show, newest first.
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
    /// List, show, export, compare, or restore bookmark backups.
    Backups {
        #[command(flatten)]
        admin: AdminArgs,
        #[command(subcommand)]
        action: Option<BackupsAction>,
    },
}

#[derive(Debug, Subcommand)]
enum AdminAction {
    /// Sign out every admin web UI session.
    LogoutAll,
}

/// The running hub's data dir, holding its admin key and admin socket.
#[derive(Debug, Args)]
struct AdminArgs {
    /// Defaults to $XDG_DATA_HOME/surftap or ~/.local/share/surftap.
    #[arg(long, env = "SURFTAP_DATA_DIR")]
    data_dir: Option<PathBuf>,
}

impl AdminArgs {
    fn client(self) -> Result<AdminClient, Box<dyn std::error::Error + Send + Sync>> {
        let data_dir = self
            .data_dir
            .or_else(surftap::default_data_dir)
            .ok_or("no data dir: set SURFTAP_DATA_DIR or HOME")?;
        AdminClient::from_data_dir(&data_dir)
    }
}

#[derive(Debug, Subcommand)]
enum TargetsAction {
    /// List paired targets (the default).
    List,
    /// Set the name a target is shown under.
    Rename {
        instance_id: String,
        display_name: String,
    },
    /// Replace a target's aliases (extra words `surftap_list_targets` finds
    /// it by); give none to clear them.
    Alias {
        instance_id: String,
        aliases: Vec<String>,
    },
    /// Revoke a target's key and disconnect it.
    Revoke { instance_id: String },
}

#[derive(Debug, Subcommand)]
enum TokensAction {
    /// List tokens (the default).
    List,
    /// Create a token and print it once.
    Create {
        name: String,
        /// What the token may do: `read`, `write`, and `delete`, separated by
        /// commas. Read is always included.
        #[arg(long, default_value = "read")]
        access: surftap::TokenAccess,
        /// The browsers the token may use: instanceIds separated by commas,
        /// or `all`, which includes browsers paired later.
        #[arg(long, default_value = "all")]
        targets: surftap::TokenTargets,
    },
    /// Change what a token may do, for example `read,write`.
    Access {
        name: String,
        access: surftap::TokenAccess,
    },
    /// Replace the browsers a token may use: instanceIds separated by
    /// commas, or `all`, which includes browsers paired later.
    Targets {
        name: String,
        targets: surftap::TokenTargets,
    },
    /// Revoke a token; clients using it are refused from then on.
    Revoke { name: String },
}

#[derive(Debug, Subcommand)]
enum BackupsAction {
    /// List backups, newest first (the default).
    List {
        /// Only this browser's, by instanceId.
        #[arg(long)]
        target: Option<String>,
    },
    /// Print a backup as JSON.
    Show { backup_id: String },
    /// Print a backup as an HTML bookmark file that browsers import.
    Export { backup_id: String },
    /// Show what changed between two backups of one browser. Without
    /// `to`, compare with the browser's bookmarks now, which it may ask you
    /// to approve.
    Diff { from: String, to: Option<String> },
    /// Put the browser's bookmarks back as they were in a backup:
    /// recreate deleted items, move items back, and revert renames and URL
    /// changes. Nothing is deleted. Shows the plan first; the browser asks
    /// you to approve it.
    Restore {
        backup_id: String,
        /// Apply without asking here (the browser still asks).
        #[arg(long)]
        yes: bool,
    },
}

fn parse_ws_url(value: &str) -> Result<String, String> {
    let url = reqwest::Url::parse(value)
        .map_err(|err| format!("must be a ws:// or wss:// URL with a host ({err})"))?;
    if !matches!(url.scheme(), "ws" | "wss") || url.host_str().is_none_or(str::is_empty) {
        return Err("must be a ws:// or wss:// URL with a host".into());
    }
    if url.fragment().is_some() {
        return Err("must not have a #fragment (the pairing secret goes there)".into());
    }
    Ok(value.to_owned())
}

#[tokio::main]
async fn main() {
    // Logs go to stderr: `surftap mcp` speaks JSON-RPC on stdout.
    // `rmcp::service` warns with the full text of every tool error, which can
    // hold bookmark titles and paths.
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(
            EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| EnvFilter::new("info,rmcp::service=error")),
        )
        .init();

    if let Err(err) = run(Cli::parse()).await {
        eprintln!("surftap: {err}");
        std::process::exit(1);
    }
}

async fn run(cli: Cli) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    match cli.command {
        Command::Serve {
            bind,
            data_dir,
            allowed_hosts,
            public_url,
        } => {
            let data_dir = data_dir
                .or_else(surftap::default_data_dir)
                .ok_or("no data dir: set SURFTAP_DATA_DIR or HOME")?;
            let _lock = surftap::lock_data_dir(&data_dir)?;
            let hub = Arc::new(Hub::load(HubConfig {
                data_dir: data_dir.clone(),
                allowed_hosts,
                public_url: public_url
                    .unwrap_or_else(|| format!("ws://127.0.0.1:{}/ws", bind.port())),
            })?);
            let listener = TcpListener::bind(bind).await?;
            let local_addr = listener.local_addr()?;
            let shutdown = surftap::shutdown_signal()?;
            info!(
                %local_addr,
                data_dir = %data_dir.display(),
                hub_id = %hub.identity.hub_id,
                paired = hub.extensions().len(),
                "surftap hub listening"
            );
            surftap::serve_with_shutdown(listener, hub, shutdown).await?;
        }
        Command::Mcp { hub, token_file } => {
            let token =
                surftap::bridge::token(token_file.as_deref(), std::env::var("SURFTAP_TOKEN").ok())?;
            let (bridge, warning) = surftap::bridge::Bridge::new(&hub, token)?;
            if let Some(warning) = warning {
                eprintln!("surftap: {warning}");
            }
            bridge
                .run(
                    tokio::io::BufReader::new(tokio::io::stdin()),
                    tokio::io::stdout(),
                )
                .await?;
        }
        Command::Pair { admin } => {
            let client = admin.client()?;
            client::pair(
                &client,
                &mut std::io::stdin().lock(),
                &mut std::io::stdout(),
            )
            .await?;
        }
        Command::Targets { admin, action } => {
            let client = admin.client()?;
            let mut out = std::io::stdout();
            match action.unwrap_or(TargetsAction::List) {
                TargetsAction::List => client::list_targets(&client, &mut out).await?,
                TargetsAction::Rename {
                    instance_id,
                    display_name,
                } => {
                    client::rename_target(&client, &instance_id, &display_name, &mut out).await?;
                }
                TargetsAction::Alias {
                    instance_id,
                    aliases,
                } => client::set_aliases(&client, &instance_id, &aliases, &mut out).await?,
                TargetsAction::Revoke { instance_id } => {
                    client::revoke_target(&client, &instance_id, &mut out).await?;
                }
            }
        }
        Command::Tokens { admin, action } => {
            let client = admin.client()?;
            let mut out = std::io::stdout();
            match action.unwrap_or(TokensAction::List) {
                TokensAction::List => client::list_tokens(&client, &mut out).await?,
                TokensAction::Create {
                    name,
                    access,
                    targets,
                } => {
                    client::create_token(&client, &name, &access, &targets, &mut out).await?;
                }
                TokensAction::Access { name, access } => {
                    client::set_token_access(&client, &name, &access, &mut out).await?;
                }
                TokensAction::Targets { name, targets } => {
                    client::set_token_targets(&client, &name, &targets, &mut out).await?;
                }
                TokensAction::Revoke { name } => {
                    client::revoke_token(&client, &name, &mut out).await?;
                }
            }
        }
        Command::Admin { admin, action } => {
            let client = admin.client()?;
            let mut out = std::io::stdout();
            match action {
                None => {
                    client::admin_link(&client, &mut out).await?;
                }
                Some(AdminAction::LogoutAll) => client::logout_all(&client, &mut out).await?,
            }
        }
        Command::Activity { admin, limit } => {
            let client = admin.client()?;
            client::list_activity(&client, limit, &mut std::io::stdout()).await?;
        }
        Command::Backups { admin, action } => {
            let client = admin.client()?;
            let mut out = std::io::stdout();
            match action.unwrap_or(BackupsAction::List { target: None }) {
                BackupsAction::List { target } => {
                    client::list_backups(&client, target.as_deref(), &mut out).await?;
                }
                BackupsAction::Show { backup_id } => {
                    client::show_backup(&client, &backup_id, &mut out).await?;
                }
                BackupsAction::Export { backup_id } => {
                    client::export_backup(&client, &backup_id, &mut out).await?;
                }
                BackupsAction::Restore { backup_id, yes } => {
                    client::restore_backup(
                        &client,
                        &backup_id,
                        yes,
                        &mut std::io::stdin().lock(),
                        &mut out,
                    )
                    .await?;
                }
                BackupsAction::Diff { from, to } => {
                    let mut err = std::io::stderr();
                    client::diff_backups(&client, &from, to.as_deref(), &mut out, &mut err).await?;
                }
            }
        }
    }

    Ok(())
}
