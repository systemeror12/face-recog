//! Re-authenticated `Kiosk` station controls (NFR-002, NFR-005, FR-1 D2).
//!
//! Exiting fullscreen, switching mode (see [`super::mode_switch`]), and
//! unlocking the Guard rail of an `Unattended` `Kiosk` all run from the
//! `Kiosk` browser's own session and share one shape:
//!
//! 1. The session must be a live `Kiosk` session (HTTP 403 for a dashboard
//!    session, HTTP 401 once revoked, for example by a takeover).
//! 2. The body embeds a [`ReauthRequest`]: `password` or a 6-digit `pin`, and
//!    an optional `username` that defaults to the session's `Operator`, so a
//!    different `Guard` can step up to the station.
//! 3. Re-authentication runs outside any transaction (Argon2id is slow) and
//!    shares the sign-in lockout counter. The re-authenticated `Operator` must
//!    hold `kiosk.control`.
//! 4. One transaction locks the `kiosks` row, confirms the session is still
//!    live, applies the change, and appends the `Audit Log` entry, with the
//!    re-authenticated `Operator` as the actor.
//!
//! Fullscreen exit ends the `Kiosk` session: it revokes the session and
//! clears the cookie, and the browser returns to sign-in. It does not open a
//! dashboard session, because a PIN only re-authenticates and never signs in.
//!
//! Guard rail unlock only applies to an `Unattended` `Kiosk` (HTTP 409 on an
//! `Attended` one, whose rail is already open). It records who unlocked the
//! rail and returns the rail actions that `Operator` holds. It keeps no
//! unlock state on the server, so each Guard rail endpoint that acts on an
//! `Unattended` `Kiosk` still checks its own embedded re-authentication.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use super::{AUDIT_ENTITY_TYPE, LockMode, LockedKiosk};
use crate::audit::{self, AuditActor, AuditEntry};
use crate::auth::reauth::{self, ReauthMethod};
use crate::auth::{AuthSession, Permission, ReauthRequest, Reauthenticated, SessionKind};
use crate::error::AppError;

/// Default `Audit Log` reason for a fullscreen exit.
pub const EXIT_REASON: &str = "Kiosk fullscreen exited after re-authentication.";
/// Default `Audit Log` reason for a Guard rail unlock.
pub const RAIL_UNLOCK_REASON: &str =
    "Unattended Kiosk Guard rail unlocked after re-authentication.";

/// The `Kiosk` of a `Kiosk` session. HTTP 403 for a dashboard session.
pub fn kiosk_of(session: &AuthSession) -> Result<Uuid, AppError> {
    match session.kind {
        SessionKind::Kiosk(kiosk_id) => Ok(kiosk_id),
        SessionKind::Dashboard => Err(AppError::Forbidden),
    }
}

/// Who re-authenticated for a station control, as returned to the `Kiosk`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReauthSummary {
    pub operator_id: Uuid,
    pub username: String,
    pub method: ReauthMethod,
}

impl From<&Reauthenticated> for ReauthSummary {
    fn from(reauthed: &Reauthenticated) -> Self {
        Self {
            operator_id: reauthed.operator_id,
            username: reauthed.username.clone(),
            method: reauthed.method,
        }
    }
}

/// A `Kiosk` session whose control request passed re-authentication.
#[derive(Debug, Clone)]
pub struct Authorized {
    pub kiosk_id: Uuid,
    pub session_id: Uuid,
    /// The `Operator` who activated the `Kiosk`.
    pub session_operator_id: Uuid,
    /// The `Operator` who re-authenticated, who may differ.
    pub reauthed: Reauthenticated,
}

impl Authorized {
    pub fn actor(&self) -> AuditActor {
        AuditActor::Operator(self.reauthed.operator_id)
    }

    /// Fields every station control records in its `Audit Log` after state.
    pub(crate) fn audit_context(&self) -> serde_json::Value {
        json!({
            "reauth_method": self.reauthed.method,
            "session_operator_id": self.session_operator_id,
        })
    }
}

/// Re-authenticates the `Operator` behind a station control and requires
/// `kiosk.control`. Runs outside any transaction.
pub async fn authorize(
    pool: &PgPool,
    session: &AuthSession,
    request: &ReauthRequest,
) -> Result<Authorized, AppError> {
    let kiosk_id = kiosk_of(session)?;
    let credential = request.credential()?;
    let reauthed =
        reauth::reauthenticate(pool, request.target(session.operator.id), credential).await?;
    reauthed.require(Permission::KioskControl)?;
    Ok(Authorized {
        kiosk_id,
        session_id: session.session_id,
        session_operator_id: session.operator.id,
        reauthed,
    })
}

/// Locks the `Kiosk` row and checks that the session is still live. A
/// session revoked by a takeover since the request began answers HTTP 401.
pub(crate) async fn lock_live(
    conn: &mut PgConnection,
    authorized: &Authorized,
) -> Result<LockedKiosk, AppError> {
    let kiosk = super::lock_kiosk(conn, authorized.kiosk_id)
        .await?
        .ok_or(AppError::NotFound)?;
    let live: bool = sqlx::query_scalar(
        "SELECT EXISTS (
             SELECT 1 FROM sessions
             WHERE id = $1 AND kiosk_id = $2
               AND revoked_at IS NULL
               AND idle_expires_at > now()
               AND absolute_expires_at > now())",
    )
    .bind(authorized.session_id)
    .bind(authorized.kiosk_id)
    .fetch_one(&mut *conn)
    .await?;
    if live {
        Ok(kiosk)
    } else {
        Err(AppError::Unauthorized)
    }
}

/// Reads the `Kiosk` of `session` without locking, for checks that should
/// fail before re-authentication spends a lockout attempt.
pub(crate) async fn current(pool: &PgPool, kiosk_id: Uuid) -> Result<super::Kiosk, AppError> {
    let mut conn = pool.acquire().await?;
    match super::get(&mut conn, kiosk_id).await? {
        Some(kiosk) if kiosk.is_active => Ok(kiosk),
        _ => Err(AppError::NotFound),
    }
}

/// Fullscreen exit body: the re-authentication fields and an optional
/// `Audit Log` reason.
#[derive(Debug, Clone, Deserialize)]
pub struct ExitFullscreenRequest {
    #[serde(flatten)]
    pub reauth: ReauthRequest,
    #[serde(default)]
    pub reason: Option<String>,
}

/// A completed fullscreen exit. The `Kiosk` session is revoked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FullscreenExited {
    pub kiosk_id: Uuid,
    pub session_ended_at: DateTime<Utc>,
    pub reauthenticated: ReauthSummary,
}

/// Ends the `Kiosk` session after re-authentication and appends a
/// `kiosk.exit_fullscreen` `Audit Log` entry. The caller clears the cookie.
pub async fn exit_fullscreen(
    pool: &PgPool,
    session: &AuthSession,
    request: &ExitFullscreenRequest,
) -> Result<FullscreenExited, AppError> {
    kiosk_of(session)?;
    let reason = super::audit_reason(request.reason.as_deref(), EXIT_REASON)?;
    let authorized = authorize(pool, session, &request.reauth).await?;

    let mut tx = pool.begin().await?;
    let kiosk = lock_live(&mut tx, &authorized).await?;
    let ended_at: DateTime<Utc> = sqlx::query_scalar(
        "UPDATE sessions SET revoked_at = now() WHERE id = $1 RETURNING revoked_at",
    )
    .bind(authorized.session_id)
    .fetch_one(&mut *tx)
    .await?;
    audit::append(
        &mut tx,
        &AuditEntry::new(
            authorized.actor(),
            "kiosk.exit_fullscreen",
            AUDIT_ENTITY_TYPE,
            reason,
        )
        .entity_id(authorized.kiosk_id.to_string())
        .before(json!({
            "mode": kiosk.mode,
            "lock_mode": kiosk.lock_mode,
            "session_active": true,
        }))
        .after(merge(
            json!({ "session_active": false }),
            authorized.audit_context(),
        )),
    )
    .await
    .map_err(|err| AppError::Internal(err.into()))?;
    tx.commit().await?;

    tracing::info!(
        kiosk_id = %authorized.kiosk_id,
        operator_id = %authorized.reauthed.operator_id,
        "kiosk fullscreen exited"
    );
    Ok(FullscreenExited {
        kiosk_id: authorized.kiosk_id,
        session_ended_at: ended_at,
        reauthenticated: ReauthSummary::from(&authorized.reauthed),
    })
}

/// A Guard rail action on a `Kiosk`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RailAction {
    /// Guard Undo of a just-logged `Attendance Record`.
    Undo,
    ManualCheckIn,
    /// Walk-in `Visitor` registration.
    VisitorRegister,
}

impl RailAction {
    pub const ALL: [RailAction; 3] = [Self::Undo, Self::ManualCheckIn, Self::VisitorRegister];

    /// The permission an `Operator` needs for this action.
    pub const fn permission(self) -> Permission {
        match self {
            Self::Undo => Permission::KioskUndo,
            Self::ManualCheckIn => Permission::KioskManualCheckIn,
            Self::VisitorRegister => Permission::KioskVisitorRegister,
        }
    }
}

/// Guard rail unlock body: the re-authentication fields, the action the
/// `Operator` is about to take (optional), and an optional reason.
#[derive(Debug, Clone, Deserialize)]
pub struct RailUnlockRequest {
    #[serde(flatten)]
    pub reauth: ReauthRequest,
    /// When given, the re-authenticated `Operator` must also hold this
    /// action's permission (HTTP 403 otherwise).
    #[serde(default)]
    pub action: Option<RailAction>,
    #[serde(default)]
    pub reason: Option<String>,
}

/// A recorded Guard rail unlock.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RailUnlocked {
    pub kiosk_id: Uuid,
    pub lock_mode: LockMode,
    pub reauthenticated: ReauthSummary,
    /// The requested action, if any.
    pub action: Option<RailAction>,
    /// Every rail action the re-authenticated `Operator` holds.
    pub actions: Vec<RailAction>,
}

/// Records a Guard rail unlock on an `Unattended` `Kiosk` after
/// re-authentication and appends a `kiosk.rail_unlock` `Audit Log` entry.
pub async fn rail_unlock(
    pool: &PgPool,
    session: &AuthSession,
    request: &RailUnlockRequest,
) -> Result<RailUnlocked, AppError> {
    let kiosk_id = kiosk_of(session)?;
    let reason = super::audit_reason(request.reason.as_deref(), RAIL_UNLOCK_REASON)?;
    if current(pool, kiosk_id).await?.lock_mode != LockMode::Unattended {
        return Err(rail_open());
    }
    let authorized = authorize(pool, session, &request.reauth).await?;
    if let Some(action) = request.action {
        authorized.reauthed.require(action.permission())?;
    }
    let actions: Vec<RailAction> = RailAction::ALL
        .into_iter()
        .filter(|action| {
            authorized
                .reauthed
                .permissions
                .contains(action.permission())
        })
        .collect();

    let mut tx = pool.begin().await?;
    let kiosk = lock_live(&mut tx, &authorized).await?;
    if kiosk.lock_mode != LockMode::Unattended {
        return Err(rail_open());
    }
    audit::append(
        &mut tx,
        &AuditEntry::new(
            authorized.actor(),
            "kiosk.rail_unlock",
            AUDIT_ENTITY_TYPE,
            reason,
        )
        .entity_id(kiosk_id.to_string())
        .after(merge(
            json!({ "lock_mode": kiosk.lock_mode, "action": request.action }),
            authorized.audit_context(),
        )),
    )
    .await
    .map_err(|err| AppError::Internal(err.into()))?;
    tx.commit().await?;

    tracing::info!(
        %kiosk_id,
        operator_id = %authorized.reauthed.operator_id,
        "kiosk guard rail unlocked"
    );
    Ok(RailUnlocked {
        kiosk_id,
        lock_mode: kiosk.lock_mode,
        reauthenticated: ReauthSummary::from(&authorized.reauthed),
        action: request.action,
        actions,
    })
}

fn rail_open() -> AppError {
    AppError::Conflict("The Guard rail is only locked on an Unattended Kiosk.")
}

/// Adds the keys of `extra` to the JSON object `base`.
pub(crate) fn merge(mut base: serde_json::Value, extra: serde_json::Value) -> serde_json::Value {
    if let (Some(base), serde_json::Value::Object(extra)) = (base.as_object_mut(), extra) {
        base.extend(extra);
    }
    base
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nfr_002_rail_actions_map_to_kiosk_scoped_permissions() {
        for action in RailAction::ALL {
            assert!(action.permission().is_kiosk_scoped(), "{action:?}");
        }
        let parsed: RailUnlockRequest = serde_json::from_value(json!({
            "pin": "480317",
            "username": "guard.two",
            "action": "manual_check_in",
        }))
        .unwrap();
        assert_eq!(parsed.action, Some(RailAction::ManualCheckIn));
        assert_eq!(parsed.reauth.username.as_deref(), Some("guard.two"));
        assert!(parsed.reauth.credential().is_ok());
        assert!(!format!("{parsed:?}").contains("480317"));
    }

    #[test]
    fn nfr_005_merge_adds_audit_context_keys() {
        assert_eq!(
            merge(json!({ "a": 1 }), json!({ "b": 2 })),
            json!({ "a": 1, "b": 2 })
        );
    }
}
