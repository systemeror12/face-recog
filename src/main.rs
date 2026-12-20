//! `facerecog` command-line entry point.

use std::path::PathBuf;

use anyhow::Context;
use clap::{Parser, Subcommand};
use facerecog::auth::bootstrap::{self, BootstrapError, BootstrapRequest};
use facerecog::config::{self, EnvSource};
use facerecog::recognition::{
    BiometricEngine, DownloadOutcome, MODEL_MANIFEST, ModelDownloader, ModelSpec,
};
use facerecog::{AppState, Config, db, router, scheduler};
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
    /// Operator account administration.
    Admin {
        #[command(subcommand)]
        command: AdminCommand,
    },
    /// ONNX model weights management (ADR 0003).
    Models {
        #[command(subcommand)]
        command: ModelsCommand,
    },
}

#[derive(Debug, Subcommand)]
enum ModelsCommand {
    /// Download YuNet, AuraFace, and facenox weights and verify their SHA-256.
    ///
    /// Files that are already present and verified are skipped. Needs no
    /// database. See MODELS.md for licenses and provenance caveats.
    Download {
        /// Target directory. Defaults to MODELS_DIR, else `models`.
        #[arg(long, value_name = "DIR")]
        models_dir: Option<PathBuf>,
    },
}

#[derive(Debug, Subcommand)]
enum AdminCommand {
    /// Create the first Admin Operator. Runs once; refuses if any Admin exists.
    ///
    /// The password is read from FACERECOG_BOOTSTRAP_PASSWORD, else one line
    /// of piped stdin, else a hidden prompt. It is never accepted as a flag.
    Bootstrap {
        /// Sign-in username (3 to 64 letters, digits, '.', '_' or '-').
        #[arg(long)]
        username: String,
        /// Name shown in the dashboard and Audit Log.
        #[arg(long)]
        display_name: String,
    },
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let env = EnvSource::load();
    init_tracing(&env);

    let load_config = || Config::from_lookup(|key| env.get(key)).context("loading configuration");

    match cli.command.unwrap_or(Command::Serve) {
        Command::Serve => serve(load_config()?).await,
        Command::Migrate => migrate(load_config()?).await,
        Command::Admin {
            command:
                AdminCommand::Bootstrap {
                    username,
                    display_name,
                },
        } => bootstrap_admin(load_config()?, username, display_name).await,
        // Model setup runs before PostgreSQL exists, so it reads only
        // MODELS_DIR and never requires DATABASE_URL.
        Command::Models {
            command: ModelsCommand::Download { models_dir },
        } => {
            let models_dir =
                models_dir.unwrap_or_else(|| config::models_dir_from_lookup(|key| env.get(key)));
            download_models(models_dir).await
        }
    }
}

async fn download_models(models_dir: PathBuf) -> anyhow::Result<()> {
    println!("Fetching ONNX models into {}", models_dir.display());
    let reports = tokio::task::spawn_blocking(move || {
        let mut reporter = ProgressReporter::default();
        ModelDownloader::new().download_all(&models_dir, &MODEL_MANIFEST, &mut |spec, received| {
            reporter.update(spec, received)
        })
    })
    .await
    .context("model download task panicked")?
    .context("downloading models")?;

    for report in &reports {
        let status = match report.outcome {
            DownloadOutcome::AlreadyVerified => "already verified, skipped",
            DownloadOutcome::Downloaded => "downloaded and verified",
            DownloadOutcome::Replaced => "replaced a file that failed verification",
        };
        println!("{}: {status} ({})", report.spec.name, report.path.display());
    }
    println!(
        "All {} models verified. See MODELS.md for licenses.",
        reports.len()
    );
    Ok(())
}

/// Prints download progress to stderr in 10% steps.
#[derive(Default)]
struct ProgressReporter {
    current: Option<&'static str>,
    last_step: u64,
}

impl ProgressReporter {
    fn update(&mut self, spec: &ModelSpec, received: u64) {
        if self.current != Some(spec.file_name) {
            self.current = Some(spec.file_name);
            self.last_step = 0;
            eprintln!(
                "{}: downloading {:.1} MB from {}",
                spec.name,
                spec.size_bytes as f64 / 1_000_000.0,
                spec.url
            );
        }
        let step = received.saturating_mul(10) / spec.size_bytes.max(1);
        if step > self.last_step {
            self.last_step = step;
            eprintln!("{}: {}%", spec.name, step * 10);
        }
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

async fn bootstrap_admin(
    config: Config,
    username: String,
    display_name: String,
) -> anyhow::Result<()> {
    let password = bootstrap::read_password().context("reading the Admin password")?;

    let pool = db::connect(&config.database_url, 2)
        .await
        .context("connecting to PostgreSQL")?;
    if config.run_migrations {
        db::migrate(&pool).await.context("applying migrations")?;
    }

    let result = bootstrap::bootstrap_admin(
        &pool,
        BootstrapRequest {
            username,
            display_name,
            password,
        },
    )
    .await;
    pool.close().await;

    match result {
        Ok(operator) => {
            tracing::info!(operator_id = %operator.id, "initial Admin Operator created");
            println!(
                "Created Admin Operator {} ({}).",
                operator.username, operator.id
            );
            Ok(())
        }
        Err(
            err
            @ (BootstrapError::Database(_) | BootstrapError::Audit(_) | BootstrapError::Hash(_)),
        ) => Err(anyhow::Error::new(err).context("bootstrapping the Admin Operator")),
        Err(err) => anyhow::bail!("bootstrap refused: {err}"),
    }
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

    if !config.cookie_secure {
        tracing::warn!("COOKIE_SECURE=false: session cookies are sent over plain HTTP");
    }

    let mut state = AppState::new(pool.clone()).with_cookie_secure(config.cookie_secure);
    let models_dir = config.models_dir.clone();
    let engine_pool = pool.clone();
    match tokio::task::spawn_blocking(move || BiometricEngine::load(&models_dir, engine_pool)).await
    {
        Ok(Ok(engine)) => {
            tracing::info!("face models loaded; Kiosk face scanning is available");
            state = state.with_biometrics(engine);
        }
        Ok(Err(err)) => tracing::warn!(
            dir = %config.models_dir.display(),
            %err,
            "face models not loaded; Kiosk face scanning reports unavailable until \
             `facerecog models download` runs and the server restarts"
        ),
        Err(err) => tracing::error!(%err, "face model loading task failed"),
    }
    let realtime = state.realtime.clone();
    let scheduler = scheduler::for_server(&state);
    let app = router(state, &config.web_dist_dir);
    let listener = tokio::net::TcpListener::bind(config.bind_addr)
        .await
        .with_context(|| format!("binding {}", config.bind_addr))?;
    tracing::info!(addr = %config.bind_addr, "listening");

    // Runs the catch-up pass now, then once per operational day (FR-013).
    let scheduler = scheduler.spawn();
    let served = axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            shutdown_signal().await;
            realtime.shutdown();
        })
        .await;

    // Let a job in progress commit before its connections close.
    scheduler.shutdown().await;
    served.context("serving HTTP")?;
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
