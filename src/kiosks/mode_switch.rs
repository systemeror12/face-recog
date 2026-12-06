//! Re-authenticated `Kiosk` mode switch (FR-001, NFR-002, NFR-005).
//!
//! From its own `Kiosk` session, a station changes its mode (`auto`,
//! `check_in`, `check_out`), its lock mode (`attended`, `unattended`), or
//! both, after `Operator` password or PIN re-authentication (see
//! [`super::control`]). The change and its `kiosk.mode_switch` `Audit Log`
//! entry commit together under the `kiosks` row lock.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sqlx::PgPool;

use super::control::{self, ReauthSummary};
use super::{AUDIT_ENTITY_TYPE, Kiosk, KioskMode, LockMode};
use crate::audit::{self, AuditEntry};
use crate::auth::{AuthSession, ReauthRequest};
use crate::error::AppError;

/// Default `Audit Log` reason for a mode switch.
pub const MODE_SWITCH_REASON: &str = "Kiosk mode changed after re-authentication.";

/// Mode switch body: the re-authentication fields, at least one of `mode`
/// or `lock_mode`, and an optional `Audit Log` reason.
#[derive(Debug, Clone, Deserialize)]
pub struct ModeSwitchRequest {
    #[serde(flatten)]
    pub reauth: ReauthRequest,
    #[serde(default)]
    pub mode: Option<KioskMode>,
    #[serde(default)]
    pub lock_mode: Option<LockMode>,
    #[serde(default)]
    pub reason: Option<String>,
}

impl ModeSwitchRequest {
    /// The mode and lock mode after this request, or `None` when nothing
    /// changes.
    fn apply(&self, mode: KioskMode, lock_mode: LockMode) -> Option<(KioskMode, LockMode)> {
        let next = (
            self.mode.unwrap_or(mode),
            self.lock_mode.unwrap_or(lock_mode),
        );
        (next != (mode, lock_mode)).then_some(next)
    }
}

/// A completed mode switch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ModeSwitched {
    pub kiosk: Kiosk,
    pub reauthenticated: ReauthSummary,
}

fn no_changes() -> AppError {
    AppError::Validation("No Kiosk mode changes to save.")
}

/// Switches the mode or lock mode of the session's `Kiosk` after
/// re-authentication and appends a `kiosk.mode_switch` `Audit Log` entry
/// with only the changed values.
pub async fn switch_mode(
    pool: &PgPool,
    session: &AuthSession,
    request: &ModeSwitchRequest,
) -> Result<ModeSwitched, AppError> {
    let kiosk_id = control::kiosk_of(session)?;
    let reason = super::audit_reason(request.reason.as_deref(), MODE_SWITCH_REASON)?;
    // Refuse a no-op before re-authentication spends a lockout attempt.
    let current = control::current(pool, kiosk_id).await?;
    if request.apply(current.mode, current.lock_mode).is_none() {
        return Err(no_changes());
    }
    let authorized = control::authorize(pool, session, &request.reauth).await?;

    let mut tx = pool.begin().await?;
    let locked = control::lock_live(&mut tx, &authorized).await?;
    let (mode, lock_mode) = request
        .apply(locked.mode, locked.lock_mode)
        .ok_or_else(no_changes)?;
    sqlx::query("UPDATE kiosks SET mode = $2, lock_mode = $3 WHERE id = $1")
        .bind(kiosk_id)
        .bind(mode.as_db_str())
        .bind(lock_mode.as_db_str())
        .execute(&mut *tx)
        .await?;

    let mut before = Map::new();
    let mut after = Map::new();
    if mode != locked.mode {
        before.insert("mode".into(), json!(locked.mode));
        after.insert("mode".into(), json!(mode));
    }
    if lock_mode != locked.lock_mode {
        before.insert("lock_mode".into(), json!(locked.lock_mode));
        after.insert("lock_mode".into(), json!(lock_mode));
    }
    audit::append(
        &mut tx,
        &AuditEntry::new(
            authorized.actor(),
            "kiosk.mode_switch",
            AUDIT_ENTITY_TYPE,
            reason,
        )
        .entity_id(kiosk_id.to_string())
        .before(Value::Object(before))
        .after(control::merge(
            Value::Object(after),
            authorized.audit_context(),
        )),
    )
    .await
    .map_err(|err| AppError::Internal(err.into()))?;

    let kiosk = super::get(&mut tx, kiosk_id)
        .await?
        .ok_or(AppError::NotFound)?;
    tx.commit().await?;

    tracing::info!(
        %kiosk_id,
        operator_id = %authorized.reauthed.operator_id,
        "kiosk mode switched"
    );
    Ok(ModeSwitched {
        kiosk,
        reauthenticated: ReauthSummary::from(&authorized.reauthed),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(value: Value) -> ModeSwitchRequest {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn nfr_002_mode_switch_applies_only_real_changes() {
        let both =
            request(json!({ "password": "x", "mode": "check_in", "lock_mode": "unattended" }));
        assert_eq!(
            both.apply(KioskMode::Auto, LockMode::Attended),
            Some((KioskMode::CheckIn, LockMode::Unattended))
        );
        let same = request(json!({ "pin": "480317", "mode": "auto" }));
        assert_eq!(same.apply(KioskMode::Auto, LockMode::Attended), None);
        let empty = request(json!({ "pin": "480317" }));
        assert_eq!(empty.apply(KioskMode::CheckOut, LockMode::Unattended), None);
    }
}
