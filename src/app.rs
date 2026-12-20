//! HTTP router: health probes, the API namespace, and the built SPA.

use std::path::Path;
use std::time::Duration;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get};
use axum::{Json, Router};
use serde::Serialize;
use sqlx::PgPool;
use tower_http::services::{ServeDir, ServeFile};
use tower_http::trace::TraceLayer;

use crate::attendance::{self, UndoTokenStore};
use crate::auth::{self, CookieSettings};
use crate::db;
use crate::error::AppError;
use crate::realtime::{self, RealtimeBus};
use crate::recognition::BiometricEngine;
use crate::{kiosks, settings, sync_exceptions, visitors};

/// Upper bound on the database probe inside `/health`.
pub const HEALTH_DB_TIMEOUT: Duration = Duration::from_secs(2);

/// Shared state handed to every handler.
#[derive(Clone)]
pub struct AppState {
    pub pool: PgPool,
    /// Session cookie flags. `Secure` is on unless explicitly disabled.
    pub cookies: CookieSettings,
    /// Live `Admin` dashboard event bus. Clones share one channel.
    pub realtime: RealtimeBus,
    /// Open Guard Undo windows. Clones share one store.
    pub undo_tokens: UndoTokenStore,
    /// Face detector and verifier for `Kiosk` scanning. `None` until the
    /// ONNX models are downloaded, in which case the scan WebSocket reports
    /// that face scanning is unavailable.
    pub biometrics: Option<BiometricEngine>,
}

impl AppState {
    pub fn new(pool: PgPool) -> Self {
        Self {
            pool,
            cookies: CookieSettings::default(),
            realtime: RealtimeBus::new(),
            undo_tokens: UndoTokenStore::new(),
            biometrics: None,
        }
    }

    /// Sets the face detector and verifier used by `Kiosk` scanning. Tests
    /// pass fakes here so they run without model weights.
    pub fn with_biometrics(mut self, engine: BiometricEngine) -> Self {
        self.biometrics = Some(engine);
        self
    }

    /// Sets whether session cookies carry `Secure` (see `COOKIE_SECURE`).
    pub fn with_cookie_secure(mut self, secure: bool) -> Self {
        self.cookies = CookieSettings { secure };
        self
    }

    /// Replaces the realtime bus, for example to share one with a caller or
    /// to shorten stream timings in tests.
    pub fn with_realtime(mut self, bus: RealtimeBus) -> Self {
        self.realtime = bus;
        self
    }
}

/// Builds the application router.
///
/// * `GET /health` and `GET /healthz` report process and database health.
/// * `/api/auth/*` and `/api/admin/*` hold `Operator` sign-in, sessions,
///   PINs, permission toggles, and unlock (see [`auth::routes`]). Protected
///   handlers authorize server-side with [`auth::Require`] (NFR-002).
/// * `/api/settings/*` holds `Kiosk` settings and the DepEd DO 003 checklist
///   (see [`settings::routes`]).
/// * `/api/kiosks/*` holds named `Kiosk` listing, activation with takeover,
///   and re-authenticated station controls (see [`kiosks::routes`]).
/// * `GET /api/kiosks/current/scan/ws` is the `Kiosk` face scan WebSocket
///   (see [`kiosks::scan_ws`]).
/// * `POST /api/kiosks/current/undo` is the audited Guard Undo (see
///   [`attendance::undo_http`]).
/// * `POST /api/kiosks/current/manual-check-in/lookup` and
///   `POST /api/kiosks/current/manual-check-in` are the `Guard`'s
///   `Manual Check-In` (see [`attendance::manual_lookup`] and
///   [`attendance::manual_checkin`]).
/// * `/api/kiosks/current/visitors*` is the `Guard`'s walk-in `Visitor`
///   search, registration, and returning check-in, with opt-in biometrics
///   (see [`visitors`]).
/// * `POST /api/kiosks/current/offline-replay` records or parks the entries a
///   `Kiosk` queued while offline (see [`sync_exceptions::replay`]).
/// * `/api/sync-exceptions*` lists and resolves the parked entries, for a
///   `Guard`'s own `Kiosk` or an `Admin`'s whole campus (see
///   [`sync_exceptions`]).
/// * `/api/realtime/*` holds the `Admin`-only live dashboard snapshot and
///   SSE stream (see [`realtime`]).
/// * `/api/*` is reserved for JSON endpoints; unknown paths return JSON 404.
/// * Everything else is served from `web_dist_dir`, falling back to
///   `index.html` so client-side routes load the SPA.
pub fn router(state: AppState, web_dist_dir: &Path) -> Router {
    let spa = ServeDir::new(web_dist_dir).fallback(ServeFile::new(web_dist_dir.join("index.html")));

    Router::new()
        .route("/health", get(health))
        .route("/healthz", get(health))
        .merge(auth::routes::routes())
        .merge(settings::routes::routes())
        .merge(kiosks::routes::routes())
        .merge(attendance::undo_http::routes())
        .merge(attendance::manual_lookup::routes())
        .merge(attendance::manual_checkin::routes())
        .merge(visitors::routes())
        .merge(sync_exceptions::routes())
        .merge(realtime::routes())
        .route("/api", any(api_not_found))
        .route("/api/{*rest}", any(api_not_found))
        .fallback_service(spa)
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

/// Body returned by the health probes.
#[derive(Debug, Serialize)]
pub struct HealthResponse {
    pub status: &'static str,
    pub database: &'static str,
    pub version: &'static str,
}

async fn health(State(state): State<AppState>) -> Response {
    let database_ok = matches!(
        tokio::time::timeout(HEALTH_DB_TIMEOUT, db::ping(&state.pool)).await,
        Ok(Ok(()))
    );

    let (status, body) = if database_ok {
        (
            StatusCode::OK,
            HealthResponse {
                status: "ok",
                database: "ok",
                version: env!("CARGO_PKG_VERSION"),
            },
        )
    } else {
        tracing::warn!("health probe could not reach PostgreSQL");
        (
            StatusCode::SERVICE_UNAVAILABLE,
            HealthResponse {
                status: "degraded",
                database: "unavailable",
                version: env!("CARGO_PKG_VERSION"),
            },
        )
    };

    (status, Json(body)).into_response()
}

async fn api_not_found() -> AppError {
    AppError::NotFound
}
