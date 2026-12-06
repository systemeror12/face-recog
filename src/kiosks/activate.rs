//! Named `Kiosk` activation (FR-001, NFR-001, NFR-002, NFR-005, FR-1 D1,
//! FR-1 D4).
//!
//! An `Operator` with `kiosk.activate`, signed into the dashboard, activates
//! a named `Kiosk` with a mode and a lock mode. One transaction:
//!
//! 1. locks the `kiosks` row `FOR UPDATE`, so concurrent activations and
//!    takeovers of one `Kiosk` run one at a time,
//! 2. checks the DepEd DO 003 Compliance Gate (HTTP 409
//!    `compliance_gate_blocked` with the checklist link),
//! 3. refuses a live session on the `Kiosk` unless the takeover is confirmed
//!    (HTTP 409 `kiosk_takeover_required`, see [`super::takeover`]),
//! 4. creates the 16-hour `Kiosk` session, which revokes any prior session,
//! 5. stores the mode and lock mode on the `Kiosk`,
//! 6. revokes the caller's dashboard session, because the `Kiosk` cookie
//!    replaces it in this browser, and
//! 7. appends a `kiosk.activate` or `kiosk.takeover` `Audit Log` entry.

use serde::Deserialize;
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

use super::{AUDIT_ENTITY_TYPE, Kiosk, KioskMode, LiveSession, LockMode, takeover};
use crate::audit::{self, AuditActor, AuditEntry};
use crate::auth::session::{self, NewSession};
use crate::auth::{AuthSession, SessionKind};
use crate::error::AppError;
use crate::settings::compliance;

/// Default `Audit Log` reason for an activation.
pub const ACTIVATE_REASON: &str = "Kiosk activated.";
/// Default `Audit Log` reason for a confirmed takeover.
pub const TAKEOVER_REASON: &str = "Kiosk taken over after confirmation.";

/// Activation body.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActivateRequest {
    pub mode: KioskMode,
    pub lock_mode: LockMode,
    /// Confirms ending a live session on the `Kiosk`. Without it, a live
    /// session answers HTTP 409 `kiosk_takeover_required`.
    #[serde(default)]
    pub takeover: bool,
    /// Optional `Audit Log` reason. Defaults to [`ACTIVATE_REASON`] or
    /// [`TAKEOVER_REASON`].
    #[serde(default)]
    pub reason: Option<String>,
}

/// A successful activation.
#[derive(Debug)]
pub struct Activated {
    /// The `Kiosk` with its new live session.
    pub kiosk: Kiosk,
    /// The session that was taken over, if any.
    pub taken_over: Option<LiveSession>,
    /// The new `Kiosk` session, with the token for the cookie.
    pub session: NewSession,
}

/// Activates `kiosk_id` for the `Operator` of the dashboard session
/// `caller`. The caller must already hold `kiosk.activate`.
pub async fn activate(
    pool: &PgPool,
    caller: &AuthSession,
    kiosk_id: Uuid,
    request: &ActivateRequest,
) -> Result<Activated, AppError> {
    if caller.kind != SessionKind::Dashboard {
        return Err(AppError::Forbidden);
    }
    let reason = super::optional_reason(request.reason.as_deref())?;
    let operator_id = caller.operator.id;

    let mut tx = pool.begin().await?;
    let before = super::lock_kiosk(&mut tx, kiosk_id)
        .await?
        .ok_or(AppError::NotFound)?;
    compliance::check_gate(&mut tx).await?;
    let taken_over = takeover::confirm(&mut tx, kiosk_id, request.takeover).await?;

    let new_session = session::create(&mut tx, operator_id, SessionKind::Kiosk(kiosk_id)).await?;
    sqlx::query(
        "UPDATE kiosks SET mode = $2, lock_mode = $3, last_seen_at = now()
         WHERE id = $1",
    )
    .bind(kiosk_id)
    .bind(request.mode.as_db_str())
    .bind(request.lock_mode.as_db_str())
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE sessions SET revoked_at = now()
         WHERE id = $1 AND session_kind = 'dashboard' AND revoked_at IS NULL",
    )
    .bind(caller.session_id)
    .execute(&mut *tx)
    .await?;

    let (action, default_reason) = match taken_over {
        Some(_) => ("kiosk.takeover", TAKEOVER_REASON),
        None => ("kiosk.activate", ACTIVATE_REASON),
    };
    audit::append(
        &mut tx,
        &AuditEntry::new(
            AuditActor::Operator(operator_id),
            action,
            AUDIT_ENTITY_TYPE,
            reason.unwrap_or_else(|| default_reason.to_owned()),
        )
        .entity_id(kiosk_id.to_string())
        .before(json!({
            "mode": before.mode,
            "lock_mode": before.lock_mode,
            "active_session": taken_over.as_ref().map(|live| json!({
                "operator_id": live.operator.id,
                "activated_at": live.activated_at,
                "expires_at": live.expires_at,
            })),
        }))
        .after(json!({
            "mode": request.mode,
            "lock_mode": request.lock_mode,
            "operator_id": operator_id,
            "expires_at": new_session.absolute_expires_at,
        })),
    )
    .await
    .map_err(|err| AppError::Internal(err.into()))?;

    let kiosk = super::get(&mut tx, kiosk_id)
        .await?
        .ok_or(AppError::NotFound)?;
    tx.commit().await?;

    tracing::info!(
        %operator_id,
        %kiosk_id,
        takeover = taken_over.is_some(),
        "kiosk activated"
    );
    Ok(Activated {
        kiosk,
        taken_over,
        session: new_session,
    })
}
