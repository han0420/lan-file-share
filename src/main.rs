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
    version = option_env!("LAN_FILE_SHARE_BUILD_VERSION").unwrap_or(env!("CARGO_PKG_VERSION")),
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
    /// Start the password-protected owner site behind an HTTPS proxy
    Private {
        #[arg(long)]
        config: std::path::PathBuf,
    },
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

async fn serve(private_config: Option<std::path::PathBuf>) -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();
    let private = private_config
        .as_deref()
        .map(lan_file_share::private_site::PrivateSite::load)
        .transpose()?;
    let mut cfg = Config::from_env();
    if private.is_some() {
        cfg.allow_remote_admin = false;
        cfg.public_dir = None;
    }
    let port = cfg.port;
    let host = cfg.host.clone();
    let addr: SocketAddr = format!("{host}:{port}").parse()?;
    let listener = tokio::net::TcpListener::bind(addr).await.map_err(|error| {
        if error.kind() == std::io::ErrorKind::AddrInUse {
            anyhow::anyhow!("端口 {port} 已被占用。请检查服务是否已经启动，或设置 PORT 后重试。")
        } else {
            anyhow::anyhow!("无法监听 {addr}，请检查地址和端口设置。{error}")
        }
    })?;
    let app_dir = cfg.app_dir.clone();
    let state = AppState::new(cfg).await.map_err(|error| {
        anyhow::anyhow!(
            "无法初始化 {}。请确认目录可写，且磁盘空间充足。{}",
            app_dir.display(),
            error.message
        )
    })?;
    let mut router = build_router(Arc::clone(&state));
    if let Some(site) = private {
        println!(
            "私有站点已启动，登录入口为 https://{}/auth/login",
            site.host()
        );
        router = site.protect(router);
    } else {
        print_local_urls(&state, addr, &host, port);
    }
    println!("按 Ctrl+C 停止服务。");
    run_server(listener, router).await
}

fn print_local_urls(state: &AppState, addr: SocketAddr, host: &str, port: u16) {
    println!("局域网文件共享服务已启动。");
    let local = if addr.ip().is_unspecified() {
        format!("127.0.0.1:{port}")
    } else {
        addr.to_string()
    };
    println!("本机管理页：http://{local}/manage");
    println!("AI 协作板：http://{local}/agent");
    if state.cfg.allow_remote_admin {
        println!("已开启协作板远程管理。可访问服务的设备可获取管理密钥。");
    }
    let addresses = http_common::lan_addresses(host);
    if addr.ip().is_loopback() {
        println!("仅监听本机地址。");
    } else if addresses.is_empty() {
        println!("未发现局域网 IPv4 地址；可稍后在管理页查看。");
    } else {
        println!("局域网下载页：");
        for (name, address) in addresses {
            println!("  {name}  http://{address}:{port}/");
        }
        #[cfg(windows)]
        println!("同网设备无法连接时，请检查 Windows 防火墙的专用网络权限。");
    }
    println!("共享文件夹：{}", state.cfg.shared_dir.display());
}

async fn run_server(listener: tokio::net::TcpListener, router: axum::Router) -> Result<()> {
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
        Commands::Serve => serve(None).await,
        Commands::Private { config } => serve(Some(config)).await,
        Commands::Backup { dir } => lan_file_share::backup::run_backup(dir).await,
        Commands::Agent { profile, args } => lan_file_share::cli_agent::run(profile, args).await,
        Commands::MigrateNodeData { source } => lan_file_share::migrate::run_migrate(source).await,
    }
}
