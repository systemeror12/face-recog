//! `facerecog` command-line entry point.

use anyhow::Context;
use clap::{Parser, Subcommand};
use facerecog::config::EnvSource;
use facerecog::{AppState, Config, db, router};
use tracing_subscriber::EnvFilter;

const DEFAULT_LOG_FILTER: &str = "facerecog=info,tower_http=info";

#[derive(Debug, Parser)]
#[command(
    name = "facerecog",
    version,
    about = "FaceRecog campus attendance server"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Apply pending migrations, then serve the API and SPA (default).
    Serve,
    /// Apply pending database migrations and exit.
    Migrate,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let env = EnvSource::load();
    init_tracing(&env);

    let config = Config::from_lookup(|key| env.get(key)).context("loading configuration")?;

    match cli.command.unwrap_or(Command::Serve) {
        Command::Serve => serve(config).await,
        Command::Migrate => migrate(config).await,
    }
}

fn init_tracing(env: &EnvSource) {
    let filter = env
        .get("RUST_LOG")
        .and_then(|raw| EnvFilter::try_new(raw).ok())
        .unwrap_or_else(|| EnvFilter::new(DEFAULT_LOG_FILTER));
    tracing_subscriber::fmt().with_env_filter(filter).init();
}

async fn migrate(config: Config) -> anyhow::Result<()> {
    let pool = db::connect(&config.database_url, 1)
        .await
        .context("connecting to PostgreSQL")?;
    db::migrate(&pool).await.context("applying migrations")?;
    tracing::info!("migrations applied");
    pool.close().await;
    Ok(())
}

async fn serve(config: Config) -> anyhow::Result<()> {
    let pool = db::connect(&config.database_url, config.database_max_connections)
        .await
        .context("connecting to PostgreSQL")?;

    if config.run_migrations {
        db::migrate(&pool).await.context("applying migrations")?;
        tracing::info!("migrations applied");
    }

    if !config.web_dist_dir.join("index.html").is_file() {
        tracing::warn!(
            dir = %config.web_dist_dir.display(),
            "SPA build not found; run `pnpm build` in web/ or set WEB_DIST_DIR"
        );
    }

    let app = router(AppState::new(pool.clone()), &config.web_dist_dir);
    let listener = tokio::net::TcpListener::bind(config.bind_addr)
        .await
        .with_context(|| format!("binding {}", config.bind_addr))?;
    tracing::info!(addr = %config.bind_addr, "listening");

    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .context("serving HTTP")?;

    pool.close().await;
    tracing::info!("shut down cleanly");
    Ok(())
}

async fn shutdown_signal() {
    let ctrl_c = async {
        if let Err(err) = tokio::signal::ctrl_c().await {
            tracing::error!(%err, "failed to listen for Ctrl+C");
            std::future::pending::<()>().await;
        }
    };

    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(err) => {
                tracing::error!(%err, "failed to listen for SIGTERM");
                std::future::pending::<()>().await;
            }
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = ctrl_c => {},
        () = terminate => {},
    }
    tracing::info!("shutdown signal received");
}
