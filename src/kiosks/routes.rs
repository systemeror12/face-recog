//! HTTP routes for named `Kiosk` activation and station controls (FR-001,
//! NFR-001, NFR-002, NFR-005).
//!
//! Dashboard routes (the launcher):
//!
//! - `GET /api/kiosks`: every named [`Kiosk`] with its live session, if any.
//!   Needs `kiosk.activate`.
//! - `POST /api/kiosks`: `{name, reason?}` creates a named `Kiosk`. Needs
//!   `settings.kiosk.manage` (`Admin`). Audited. HTTP 409 `conflict` when the
//!   name is taken.
//! - `GET /api/kiosks/{id}`: one [`Kiosk`]. Needs `kiosk.activate`.
//! - `POST /api/kiosks/{id}/activate`: `{mode, lock_mode, takeover?, reason?}`
//!   (see [`ActivateRequest`]). Needs `kiosk.activate` in a dashboard
//!   session. Sets the 16-hour `Kiosk` session cookie in place of the
//!   dashboard cookie and returns [`ActivateResponse`]. HTTP 409
//!   `compliance_gate_blocked` when the DO 003 gate blocks, and HTTP 409
//!   `kiosk_takeover_required` when another session holds the `Kiosk` and
//!   `takeover` is not `true`. Audited.
//!
//! `Kiosk` session routes (the station itself):
//!
//! - `GET /api/kiosks/current`: the session's [`Kiosk`].
//! - `POST /api/kiosks/current/mode`: `{mode?, lock_mode?, reason?}` plus
//!   re-authentication fields. Returns [`ModeSwitched`]. Audited.
//! - `POST /api/kiosks/current/exit`: `{reason?}` plus re-authentication
//!   fields. Revokes the `Kiosk` session, clears the cookie, and returns
//!   [`FullscreenExited`]. Audited.
//! - `POST /api/kiosks/current/rail-unlock`: `{action?, reason?}` plus
//!   re-authentication fields. Returns [`RailUnlocked`]. HTTP 409 `conflict`
//!   on an `Attended` `Kiosk`. Audited.
//! - `GET /api/kiosks/current/scan/ws`: the face scan WebSocket. See
//!   [`scan_ws`](super::scan_ws) for the message protocol.
//!
//! Re-authentication fields are `password` or `pin` (exactly one) and an
//! optional `username`. A wrong secret answers HTTP 401 `reauth_failed` and
//! keeps the session; lockout answers HTTP 429 with `Retry-After`. A
//! dashboard session on a `current` route answers HTTP 403, and a revoked
//! `Kiosk` session answers HTTP 401.

use axum::extract::{Path, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use serde::Serialize;
use uuid::Uuid;

use super::activate::{self, ActivateRequest};
use super::control::{
    self, ExitFullscreenRequest, FullscreenExited, RailUnlockRequest, RailUnlocked,
};
use super::mode_switch::{self, ModeSwitchRequest, ModeSwitched};
use super::scan_ws;
use super::{CreateKioskRequest, Kiosk, LiveSession};
use crate::app::AppState;
use crate::auth::{AuthSession, Require, perm};
use crate::error::AppError;

/// Routes mounted under the application router.
pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/kiosks", get(list_kiosks).post(create_kiosk))
        .route("/api/kiosks/current", get(current_kiosk))
        .route("/api/kiosks/current/mode", post(switch_mode))
        .route("/api/kiosks/current/exit", post(exit_fullscreen))
        .route("/api/kiosks/current/rail-unlock", post(rail_unlock))
        .route(scan_ws::SCAN_WS_PATH, get(scan_ws::scan_ws))
        .route("/api/kiosks/{id}", get(get_kiosk))
        .route("/api/kiosks/{id}/activate", post(activate_kiosk))
}

async fn list_kiosks(
    State(state): State<AppState>,
    _launcher: Require<perm::KioskActivate>,
) -> Result<Json<Vec<Kiosk>>, AppError> {
    let mut conn = state.pool.acquire().await?;
    Ok(Json(super::list(&mut conn).await?))
}

async fn create_kiosk(
    State(state): State<AppState>,
    Require(admin, _): Require<perm::SettingsKioskManage>,
    Json(body): Json<CreateKioskRequest>,
) -> Result<(axum::http::StatusCode, Json<Kiosk>), AppError> {
    let kiosk = super::create(&state.pool, admin.operator.id, &body).await?;
    Ok((axum::http::StatusCode::CREATED, Json(kiosk)))
}

async fn get_kiosk(
    State(state): State<AppState>,
    _launcher: Require<perm::KioskActivate>,
    Path(kiosk_id): Path<Uuid>,
) -> Result<Json<Kiosk>, AppError> {
    let mut conn = state.pool.acquire().await?;
    super::get(&mut conn, kiosk_id)
        .await?
        .map(Json)
        .ok_or(AppError::NotFound)
}

/// Activation response body. The `Kiosk` session cookie rides in
/// `Set-Cookie`.
#[derive(Debug, Serialize)]
pub struct ActivateResponse {
    /// The `Kiosk` with its new live session.
    pub kiosk: Kiosk,
    pub session: KioskSessionInfo,
    /// The session that a confirmed takeover ended, if any.
    pub taken_over: Option<LiveSession>,
}

#[derive(Debug, Serialize)]
pub struct KioskSessionInfo {
    /// Always `kiosk`.
    pub kind: &'static str,
    pub absolute_expires_at: DateTime<Utc>,
}

async fn activate_kiosk(
    State(state): State<AppState>,
    Require(session, _): Require<perm::KioskActivate>,
    Path(kiosk_id): Path<Uuid>,
    Json(body): Json<ActivateRequest>,
) -> Result<Response, AppError> {
    let activated = activate::activate(&state.pool, &session, kiosk_id, &body).await?;
    let cookie = state
        .cookies
        .set_cookie(&activated.session.token, activated.session.kind);
    let body = ActivateResponse {
        kiosk: activated.kiosk,
        session: KioskSessionInfo {
            kind: activated.session.kind.as_db_str(),
            absolute_expires_at: activated.session.absolute_expires_at,
        },
        taken_over: activated.taken_over,
    };
    Ok(([(header::SET_COOKIE, cookie)], Json(body)).into_response())
}

async fn current_kiosk(
    State(state): State<AppState>,
    session: AuthSession,
) -> Result<Json<Kiosk>, AppError> {
    let kiosk_id = control::kiosk_of(&session)?;
    let mut conn = state.pool.acquire().await?;
    super::get(&mut conn, kiosk_id)
        .await?
        .map(Json)
        .ok_or(AppError::NotFound)
}

async fn switch_mode(
    State(state): State<AppState>,
    session: AuthSession,
    Json(body): Json<ModeSwitchRequest>,
) -> Result<Json<ModeSwitched>, AppError> {
    Ok(Json(
        mode_switch::switch_mode(&state.pool, &session, &body).await?,
    ))
}

async fn exit_fullscreen(
    State(state): State<AppState>,
    session: AuthSession,
    Json(body): Json<ExitFullscreenRequest>,
) -> Result<Response, AppError> {
    let exited: FullscreenExited = control::exit_fullscreen(&state.pool, &session, &body).await?;
    Ok((
        [(header::SET_COOKIE, state.cookies.clear_cookie())],
        Json(exited),
    )
        .into_response())
}

async fn rail_unlock(
    State(state): State<AppState>,
    session: AuthSession,
    Json(body): Json<RailUnlockRequest>,
) -> Result<Json<RailUnlocked>, AppError> {
    Ok(Json(
        control::rail_unlock(&state.pool, &session, &body).await?,
    ))
}
