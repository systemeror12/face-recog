//! Single-session takeover of a named `Kiosk` (FR-001, NFR-001, FR-1 D4).
//!
//! A `Kiosk` has at most one live session. Activating a `Kiosk` that already
//! has one fails with [`TakeoverRequired`] (HTTP 409
//! `kiosk_takeover_required`) until the caller resends the activation with
//! `takeover: true`. The confirmed takeover then revokes the prior session
//! inside the activation transaction, under the `kiosks` row lock.
//!
//! An expired session that was never revoked does not count as live. It is
//! revoked without asking for confirmation.

use serde_json::{Value, json};
use sqlx::PgConnection;
use uuid::Uuid;

use super::{KioskOperator, LiveSession};

/// `error` code of an activation that needs takeover confirmation.
pub const TAKEOVER_REQUIRED_ERROR: &str = "kiosk_takeover_required";
/// `message` of an activation that needs takeover confirmation.
pub const TAKEOVER_REQUIRED_MESSAGE: &str =
    "This Kiosk is already active. Confirm the takeover to end the other session.";

/// The `Kiosk` already has a live session. Converts into
/// [`crate::AppError::KioskTakeoverRequired`] (HTTP 409).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("kiosk {kiosk_id} already has a live session")]
pub struct TakeoverRequired {
    pub kiosk_id: Uuid,
    pub active_session: LiveSession,
}

impl TakeoverRequired {
    /// JSON error body: the standard `error` and `message`, the `Kiosk`, and
    /// who holds it until when.
    pub fn response_body(&self) -> Value {
        json!({
            "error": TAKEOVER_REQUIRED_ERROR,
            "message": TAKEOVER_REQUIRED_MESSAGE,
            "kiosk_id": self.kiosk_id,
            "active_session": self.active_session,
        })
    }
}

#[derive(sqlx::FromRow)]
struct LiveRow {
    operator_id: Uuid,
    username: String,
    display_name: String,
    activated_at: chrono::DateTime<chrono::Utc>,
    absolute_expires_at: chrono::DateTime<chrono::Utc>,
}

/// The live session on `kiosk_id`, if any. Call it after locking the
/// `kiosks` row, so the answer holds until the transaction ends.
pub async fn live_session(
    conn: &mut PgConnection,
    kiosk_id: Uuid,
) -> Result<Option<LiveSession>, sqlx::Error> {
    let row: Option<LiveRow> = sqlx::query_as(
        "SELECT o.id AS operator_id, o.username, o.display_name,
                s.created_at AS activated_at, s.absolute_expires_at
         FROM sessions AS s
         JOIN operators AS o ON o.id = s.operator_id AND o.is_active
         WHERE s.kiosk_id = $1
           AND s.revoked_at IS NULL
           AND s.idle_expires_at > now()
           AND s.absolute_expires_at > now()",
    )
    .bind(kiosk_id)
    .fetch_optional(&mut *conn)
    .await?;
    Ok(row.map(|row| LiveSession {
        operator: KioskOperator {
            id: row.operator_id,
            username: row.username,
            display_name: row.display_name,
        },
        activated_at: row.activated_at,
        expires_at: row.absolute_expires_at,
    }))
}

/// `Ok` when nobody holds `kiosk_id` or the caller confirmed the takeover.
/// Returns the session being taken over, if any.
pub async fn confirm(
    conn: &mut PgConnection,
    kiosk_id: Uuid,
    confirmed: bool,
) -> Result<Option<LiveSession>, crate::AppError> {
    match live_session(conn, kiosk_id).await? {
        Some(active_session) if !confirmed => Err(TakeoverRequired {
            kiosk_id,
            active_session,
        }
        .into()),
        live => Ok(live),
    }
}
