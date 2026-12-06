//! HTTP routes for `Operator` sign-in, sessions, PINs, permissions, and
//! unlock (NFR-001, NFR-002).
//!
//! - `POST /api/auth/login`: `{username, password}` sets the session cookie
//!   and returns the `Operator` summary, effective permissions, and whether a
//!   PIN is set. 401 on bad credentials, 429 with `Retry-After` while locked
//!   out.
//! - `POST /api/auth/logout`: revokes the session and clears the cookie.
//! - `GET /api/auth/me`: the current session, extending dashboard idle time.
//! - `PUT /api/auth/pin`: `{password, pin}` sets or replaces the caller's PIN.
//! - `DELETE /api/auth/pin`: `{password}` removes the caller's PIN.
//!   Both need a dashboard session and return 204. A wrong password is 401
//!   `reauth_failed` and counts toward lockout (429 while locked).
//! - `GET /api/admin/operators`: every `Operator` with lockout state,
//!   toggles, and effective permissions. Needs `operators.manage`.
//! - `GET /api/admin/operators/{id}/permissions`: toggles and effective
//!   permissions. Needs `operators.manage`.
//! - `PUT /api/admin/operators/{id}/permissions`: `{permissions, reason}`
//!   replaces the toggles, audited. Needs `operators.manage`.
//! - `POST /api/admin/operators/{id}/unlock`: `{reason}`. Needs
//!   `operators.manage`.
//!
//! There is deliberately no setup or bootstrap route.

use std::collections::BTreeMap;

use axum::extract::{Path, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::lockout::{self, LockoutState, UnlockError};
use super::login::{self, LoginError};
use super::operators::{self, OperatorListItem};
use super::pin::{self, Pin};
use super::rbac::{self, OperatorPermissions, PermissionOverrides, PermissionSet, Require, perm};
use super::{AuthSession, OperatorSummary, Password, SessionKind};
use crate::app::AppState;
use crate::error::AppError;

/// Routes mounted under the application router.
pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/auth/login", post(login_handler))
        .route("/api/auth/logout", post(logout_handler))
        .route("/api/auth/me", get(me_handler))
        .route(
            "/api/auth/pin",
            put(set_pin_handler).delete(clear_pin_handler),
        )
        .route("/api/admin/operators", get(list_operators_handler))
        .route(
            "/api/admin/operators/{id}/permissions",
            get(get_permissions_handler).put(set_permissions_handler),
        )
        .route("/api/admin/operators/{id}/unlock", post(unlock_handler))
}

/// Sign-in body. `Debug` never shows the password.
#[derive(Debug, Deserialize)]
pub struct LoginRequest {
    pub username: String,
    pub password: Password,
}

/// Sign-in and `me` response body.
#[derive(Debug, Serialize)]
pub struct SessionResponse {
    pub operator: OperatorSummary,
    pub session: SessionInfo,
    /// Permission keys this session may use, sorted.
    pub permissions: PermissionSet,
    /// Whether the `Operator` has set a re-authentication PIN.
    pub has_pin: bool,
}

#[derive(Debug, Serialize)]
pub struct SessionInfo {
    pub kind: &'static str,
    pub idle_expires_at: DateTime<Utc>,
    pub absolute_expires_at: DateTime<Utc>,
}

async fn login_handler(
    State(state): State<AppState>,
    Json(body): Json<LoginRequest>,
) -> Result<Response, AppError> {
    let success = login::login(&state.pool, &body.username, body.password)
        .await
        .map_err(|err| match err {
            LoginError::InvalidCredentials => AppError::InvalidCredentials,
            LoginError::LockedOut { retry_after_secs } => AppError::LockedOut { retry_after_secs },
            LoginError::Database(err) => AppError::Database(err),
            LoginError::Session(err) => err.into(),
            LoginError::Hash(err) => AppError::Internal(err.into()),
        })?;

    let cookie = state
        .cookies
        .set_cookie(&success.session.token, success.session.kind);
    let body = SessionResponse {
        operator: success.operator,
        session: SessionInfo {
            kind: success.session.kind.as_db_str(),
            idle_expires_at: success.session.idle_expires_at,
            absolute_expires_at: success.session.absolute_expires_at,
        },
        permissions: success.permissions,
        has_pin: success.has_pin,
    };
    Ok(([(header::SET_COOKIE, cookie)], Json(body)).into_response())
}

async fn logout_handler(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
) -> Result<Response, AppError> {
    if let Some(token) = state.cookies.token_from_headers(&headers) {
        super::session::revoke(&state.pool, &token).await?;
    }
    Ok((
        StatusCode::NO_CONTENT,
        [(header::SET_COOKIE, state.cookies.clear_cookie())],
    )
        .into_response())
}

async fn me_handler(session: AuthSession) -> Json<SessionResponse> {
    Json(SessionResponse {
        session: SessionInfo {
            kind: session.kind.as_db_str(),
            idle_expires_at: session.idle_expires_at,
            absolute_expires_at: session.absolute_expires_at,
        },
        permissions: session.permissions,
        has_pin: session.has_pin,
        operator: session.operator,
    })
}

/// PIN set body. `Debug` never shows the password or PIN.
#[derive(Debug, Deserialize)]
pub struct SetPinRequest {
    pub password: Password,
    pub pin: Pin,
}

/// PIN clear body. `Debug` never shows the password.
#[derive(Debug, Deserialize)]
pub struct ClearPinRequest {
    pub password: Password,
}

/// PINs are managed from the dashboard, never from a `Kiosk` station.
fn require_dashboard(session: &AuthSession) -> Result<(), AppError> {
    if session.kind == SessionKind::Dashboard {
        Ok(())
    } else {
        Err(AppError::Forbidden)
    }
}

async fn set_pin_handler(
    State(state): State<AppState>,
    session: AuthSession,
    Json(body): Json<SetPinRequest>,
) -> Result<StatusCode, AppError> {
    require_dashboard(&session)?;
    pin::set_pin(&state.pool, session.operator.id, body.password, body.pin).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn clear_pin_handler(
    State(state): State<AppState>,
    session: AuthSession,
    Json(body): Json<ClearPinRequest>,
) -> Result<StatusCode, AppError> {
    require_dashboard(&session)?;
    pin::clear_pin(&state.pool, session.operator.id, body.password).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Permission toggle update body: the complete new set of toggles.
#[derive(Debug, Deserialize)]
pub struct SetPermissionsRequest {
    pub permissions: BTreeMap<String, bool>,
    pub reason: String,
}

async fn list_operators_handler(
    State(state): State<AppState>,
    _admin: Require<perm::OperatorsManage>,
) -> Result<Json<Vec<OperatorListItem>>, AppError> {
    let mut conn = state.pool.acquire().await?;
    Ok(Json(operators::list(&mut conn).await?))
}

async fn get_permissions_handler(
    State(state): State<AppState>,
    _admin: Require<perm::OperatorsManage>,
    Path(target_id): Path<Uuid>,
) -> Result<Json<OperatorPermissions>, AppError> {
    let mut conn = state.pool.acquire().await?;
    rbac::load(&mut conn, target_id)
        .await?
        .map(Json)
        .ok_or(AppError::NotFound)
}

async fn set_permissions_handler(
    State(state): State<AppState>,
    Require(admin, _): Require<perm::OperatorsManage>,
    Path(target_id): Path<Uuid>,
    Json(body): Json<SetPermissionsRequest>,
) -> Result<Json<OperatorPermissions>, AppError> {
    let overrides = PermissionOverrides::from_request(&body.permissions)?;
    let updated = rbac::set_overrides(
        &state.pool,
        admin.operator.id,
        target_id,
        &overrides,
        &body.reason,
    )
    .await?;
    Ok(Json(updated))
}

/// `Admin` unlock body.
#[derive(Debug, Deserialize)]
pub struct UnlockRequest {
    pub reason: String,
}

#[derive(Debug, Serialize)]
pub struct UnlockResponse {
    pub operator_id: Uuid,
    pub lockout: LockoutState,
}

async fn unlock_handler(
    State(state): State<AppState>,
    Require(admin, _): Require<perm::OperatorsManage>,
    Path(target_id): Path<Uuid>,
    Json(body): Json<UnlockRequest>,
) -> Result<Json<UnlockResponse>, AppError> {
    let lockout = lockout::unlock(&state.pool, admin.operator.id, target_id, &body.reason)
        .await
        .map_err(|err| match err {
            UnlockError::BlankReason => AppError::Validation("A non-empty reason is required."),
            UnlockError::NotFound => AppError::NotFound,
            UnlockError::Database(err) => AppError::Database(err),
            UnlockError::Audit(err) => AppError::Internal(err.into()),
        })?;
    Ok(Json(UnlockResponse {
        operator_id: target_id,
        lockout,
    }))
}
