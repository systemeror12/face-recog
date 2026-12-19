//! Dismissing an Offline Sync Exception with a mandatory reason (FR-010,
//! NFR-005, FR-3 D4).
//!
//! `POST /api/sync-exceptions/{exception_id}/dismiss`:
//!
//! ```json
//! {
//!   "reason": "required, at most 1000 characters, without an LRN",
//!   "username": "optional", "password": "or pin, on an Unattended Kiosk", "pin": "6 digits"
//! }
//! ```
//!
//! It records no attendance. See [`super::resolve`] for the response and
//! refusals. A missing or blank reason is HTTP 422.

use axum::extract::{Path, State};
use axum::routing::post;
use axum::{Json, Router};
use serde::Deserialize;
use uuid::Uuid;

use super::resolve::{ResolveError, Resolved, Resolver, check_audit_text};
use crate::app::AppState;
use crate::auth::{AuthSession, ReauthRequest};
use crate::error::AppError;
use crate::settings;

/// Path of the dismissal endpoint.
pub const DISMISS_PATH: &str = "/api/sync-exceptions/{exception_id}/dismiss";
/// `audit_log.action` for a dismissed exception.
pub const AUDIT_ACTION: &str = "offline_sync.exception_dismissed";

/// Dismissal body. See the module docs for the JSON shape.
#[derive(Debug, Clone, Deserialize)]
pub struct DismissRequest {
    /// Missing counts as blank.
    #[serde(default)]
    pub reason: String,
    #[serde(flatten)]
    pub reauth: ReauthRequest,
}

pub(super) fn routes() -> Router<AppState> {
    Router::new().route(DISMISS_PATH, post(dismiss_handler))
}

async fn dismiss_handler(
    State(state): State<AppState>,
    session: AuthSession,
    Path(exception_id): Path<Uuid>,
    Json(body): Json<DismissRequest>,
) -> Result<Json<Resolved>, ResolveError> {
    settings::check_reason(&body.reason).map_err(AppError::from)?;
    let reason = body.reason.trim();
    check_audit_text(reason)?;
    let resolver = Resolver::begin(&state, &session, exception_id, &body.reauth).await?;
    Ok(Json(resolver.dismiss(reason.to_owned()).await?))
}
