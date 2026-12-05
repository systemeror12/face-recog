//! HTTP routes for `Operator` sign-in, sessions, and `Admin` unlock (NFR-001).
//!
//! - `POST /api/auth/login`: `{username, password}` sets the session cookie
//!   and returns the `Operator` summary. 401 on bad credentials, 429 with
//!   `Retry-After` while locked out.
//! - `POST /api/auth/logout`: revokes the session and clears the cookie.
//! - `GET /api/auth/me`: the current session, extending dashboard idle time.
//! - `POST /api/admin/operators/{id}/unlock`: `{reason}`, `Admin` only.
//!
//! There is deliberately no setup or bootstrap route.

use axum::extract::{Path, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::lockout::{self, LockoutState, UnlockError};
use super::login::{self, LoginError};
use super::{AdminSession, AuthSession, OperatorSummary, Password};
use crate::app::AppState;
use crate::error::AppError;

/// Routes mounted under the application router.
pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/auth/login", post(login_handler))
        .route("/api/auth/logout", post(logout_handler))
        .route("/api/auth/me", get(me_handler))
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
        operator: session.operator,
    })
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
    AdminSession(admin): AdminSession,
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
