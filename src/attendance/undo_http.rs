//! HTTP endpoint for the audited Guard Undo (FR-006, NFR-002, NFR-005).
//!
//! `POST /api/kiosks/current/undo`, from the `Kiosk` browser's own session.
//!
//! Request body ([`UndoRequest`]):
//!
//! ```json
//! {
//!   "undo_token": "32 hex characters from the scan's Undo grant",
//!   "reason": "wrong_person_matched | accidental_scan | other",
//!   "note": "required and non-blank when reason is other, else optional",
//!   "username": "optional, defaults to the Kiosk session's Operator",
//!   "password": "exactly one of password or pin, to re-authenticate",
//!   "pin": "6 digits"
//! }
//! ```
//!
//! Re-authentication fields are required on an `Unattended` `Kiosk` and
//! optional on an `Attended` one. Without them, the `Kiosk` session's
//! `Operator` must hold `kiosk.undo`. With them, the re-authenticated
//! `Operator` must hold it and becomes the `Audit Log` actor.
//!
//! HTTP 200 returns [`Undone`]:
//!
//! ```json
//! {
//!   "action": "check_in | check_out",
//!   "status": "voided | open",
//!   "record": { "record_id", "person_id", "attendance_date", "time_in", "time_out": null },
//!   "reason": "wrong_person_matched",
//!   "audit_reason": "Wrong person matched",
//!   "audit_log_id": 42,
//!   "undone_at": "2026-03-10T00:00:05Z",
//!   "undone_by": { "operator_id", "username", "reauth_method": "password | pin | null" }
//! }
//! ```
//!
//! Errors use the usual `{"error", "message"}` body:
//!
//! - 409 `conflict`: the window closed ([`super::undo::UNDO_EXPIRED_MESSAGE`]),
//!   the token is unknown, used, or from another `Kiosk`
//!   ([`super::undo::UNDO_UNAVAILABLE_MESSAGE`]), the check-in already has a
//!   check-out, the record changed, or a newer session is open.
//! - 422 `validation`: bad reason or note, re-authentication missing on an
//!   `Unattended` `Kiosk`, or both or neither of `password` and `pin` when
//!   re-authenticating.
//! - 401 `reauth_failed` for a wrong secret (the session stays), 429
//!   `locked_out` with `Retry-After`, 401 `unauthorized` without a live
//!   session, and 403 `forbidden` for a dashboard session or an `Operator`
//!   without `kiosk.undo`.

use axum::extract::State;
use axum::routing::post;
use axum::{Json, Router};
use chrono::Utc;
use serde::Deserialize;

use super::undo::{self, UndoReason, UndoReasonCode, Undone};
use crate::app::AppState;
use crate::auth::{AuthSession, ReauthRequest};
use crate::error::AppError;

/// Path of the Guard Undo endpoint.
pub const UNDO_PATH: &str = "/api/kiosks/current/undo";

/// Guard Undo body. See the module docs for the JSON shape.
#[derive(Debug, Clone, Deserialize)]
pub struct UndoRequest {
    pub undo_token: String,
    pub reason: UndoReasonCode,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(flatten)]
    pub reauth: ReauthRequest,
}

impl UndoRequest {
    /// The validated reason. HTTP 422 when `other` has no note.
    pub fn reason(&self) -> Result<UndoReason, AppError> {
        Ok(UndoReason::new(self.reason, self.note.as_deref())?)
    }
}

/// Routes mounted under the application router.
pub fn routes() -> Router<AppState> {
    Router::new().route(UNDO_PATH, post(undo_handler))
}

async fn undo_handler(
    State(state): State<AppState>,
    session: AuthSession,
    Json(body): Json<UndoRequest>,
) -> Result<Json<Undone>, AppError> {
    // The window is judged at arrival, so a slow re-authentication does not
    // eat into it.
    let requested_at = Utc::now();
    let reason = body.reason()?;
    let authority = undo::authorize(
        &state.pool,
        &state.undo_tokens,
        &session,
        &body.undo_token,
        &body.reauth,
        requested_at,
    )
    .await?;
    let undone = undo::undo(
        &state.pool,
        &state.realtime,
        &state.undo_tokens,
        &authority,
        &body.undo_token,
        &reason,
        requested_at,
    )
    .await?;
    Ok(Json(undone))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn fr_006_undo_request_parses_reason_note_and_reauth_fields() {
        let body: UndoRequest = serde_json::from_value(json!({
            "undo_token": "00112233445566778899aabbccddeeff",
            "reason": "other",
            "note": "Twin siblings",
            "username": "guard.two",
            "pin": "480317",
        }))
        .unwrap();
        assert_eq!(body.reason, UndoReasonCode::Other);
        assert_eq!(body.reason().unwrap().audit_text(), "Other: Twin siblings");
        assert!(body.reauth.credential().is_ok());
        assert!(!format!("{body:?}").contains("480317"));

        let bare: UndoRequest = serde_json::from_value(json!({
            "undo_token": "x",
            "reason": "accidental_scan",
        }))
        .unwrap();
        assert!(bare.reauth.password.is_none() && bare.reauth.pin.is_none());

        let missing_note: UndoRequest =
            serde_json::from_value(json!({ "undo_token": "x", "reason": "other" })).unwrap();
        assert!(matches!(
            missing_note.reason(),
            Err(AppError::Validation(_))
        ));
        assert!(
            serde_json::from_value::<UndoRequest>(json!({ "undo_token": "x", "reason": "oops" }))
                .is_err()
        );
    }
}
