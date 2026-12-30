use anyhow::Result;
use clap::{Parser, Subcommand};
use lan_file_share::config::Config;
use lan_file_share::state::AppState;
use lan_file_share::{build_router, http_common};
use std::net::SocketAddr;
use std::sync::Arc;

#[derive(Parser, Debug)]
#[command(
    name = "lan-file-share",
    version,
    about = "LAN file share + multi-AI collaboration board"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Start HTTP server
    Serve,
    /// Backup data to a timestamped directory
    Backup {
        #[arg(long)]
        dir: Option<std::path::PathBuf>,
    },
    /// Agent CLI (profile-based)
    Agent {
        #[arg(long)]
        profile: Option<String>,
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Import legacy Node data directory into new SQLite/blob storage
    MigrateNodeData { source: std::path::PathBuf },
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut signal) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            signal.recv().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}

fn local_addresses() -> Vec<(String, String)> {
    let mut addresses = Vec::new();
    if let Ok(interfaces) = if_addrs::get_if_addrs() {
        for interface in interfaces {
            if let std::net::IpAddr::V4(ip) = interface.addr.ip() {
                if ip.is_loopback() || (ip.octets()[0] == 169 && ip.octets()[1] == 254) {
                    continue;
                }
                addresses.push((interface.name, ip.to_string()));
            }
        }
    }
    addresses.sort_by(|a, b| {
        let ae = a.0.starts_with("en");
        let be = b.0.starts_with("en");
        if ae != be {
            return if ae {
                std::cmp::Ordering::Less
            } else {
                std::cmp::Ordering::Greater
            };
        }
        a.0.cmp(&b.0)
    });
    addresses
}

async fn serve() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();
    let cfg = Config::from_env();
    let port = cfg.port;
    let host = cfg.host.clone();
    let state = AppState::new(cfg)
        .await
        .map_err(|error| anyhow::anyhow!(error.message))?;
    let router = build_router(Arc::clone(&state));
    let addr: SocketAddr = format!("{host}:{port}").parse()?;
    let listener = tokio::net::TcpListener::bind(addr).await?;
    println!("局域网文件共享服务已启动。");
    println!("本机管理页：http://127.0.0.1:{port}/manage");
    let addresses = local_addresses();
    if addresses.is_empty() {
        println!("未发现局域网 IPv4 地址；可稍后在管理页查看。");
    } else {
        println!("局域网下载页：");
        for (name, address) in addresses {
            println!("  {name}  http://{address}:{port}/");
        }
    }
    println!("共享文件夹：{}", state.cfg.shared_dir.display());
    println!("按 Ctrl+C 停止服务。");
    let _ = http_common::method_is_head;
    let (signal_tx, signal_rx) = tokio::sync::oneshot::channel::<()>();
    let graceful = async move {
        shutdown_signal().await;
        let _ = signal_tx.send(());
    };
    let server = axum::serve(
        listener,
        router.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(graceful);
    tokio::select! {
        result = server => { result?; }
        _ = async move {
            let _ = signal_rx.await;
            tokio::time::sleep(std::time::Duration::from_secs(3)).await;
        } => {}
    }
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.command.unwrap_or(Commands::Serve) {
        Commands::Serve => serve().await,
        Commands::Backup { dir } => lan_file_share::backup::run_backup(dir).await,
        Commands::Agent { profile, args } => lan_file_share::cli_agent::run(profile, args).await,
        Commands::MigrateNodeData { source } => lan_file_share::migrate::run_migrate(source).await,
    }
}
