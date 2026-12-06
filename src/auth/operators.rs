//! `Admin` list of every `Operator` with lockout state and permissions
//! (NFR-001, NFR-002).
//!
//! Backs `GET /api/admin/operators`, so the Operators page can show who is
//! locked out and which switches each `Operator` has. It never returns
//! password or PIN hashes, only whether a PIN is set.

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;
use sqlx::PgConnection;
use uuid::Uuid;

use super::rbac::{self, PermissionOverrides, PermissionSet};
use super::{OperatorSummary, RolePreset};

/// One `Operator` as shown to an `Admin`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OperatorListItem {
    #[serde(flatten)]
    pub operator: OperatorSummary,
    pub is_active: bool,
    /// Whether the `Operator` has set a re-authentication PIN.
    pub has_pin: bool,
    pub failed_login_attempts: i32,
    pub lockout_tier: i16,
    pub locked_until: Option<DateTime<Utc>>,
    /// Whole seconds until the lock lifts, or `None` when not locked now.
    pub retry_after_secs: Option<u64>,
    /// Stored per-`Operator` toggles.
    pub overrides: PermissionOverrides,
    /// Effective permissions in a dashboard session.
    pub permissions: PermissionSet,
}

#[derive(sqlx::FromRow)]
struct OperatorRow {
    id: Uuid,
    username: String,
    display_name: String,
    role_preset: String,
    last_login_at: Option<DateTime<Utc>>,
    is_active: bool,
    has_pin: bool,
    failed_login_attempts: i32,
    lockout_tier: i16,
    locked_until: Option<DateTime<Utc>>,
    retry_after_secs: Option<i64>,
    permissions: Value,
}

impl OperatorRow {
    fn into_item(self) -> Option<OperatorListItem> {
        let role_preset = RolePreset::from_db(&self.role_preset)?;
        let overrides = PermissionOverrides::from_stored(&self.permissions);
        Some(OperatorListItem {
            operator: OperatorSummary {
                id: self.id,
                username: self.username,
                display_name: self.display_name,
                role_preset,
                last_login_at: self.last_login_at,
            },
            is_active: self.is_active,
            has_pin: self.has_pin,
            failed_login_attempts: self.failed_login_attempts,
            lockout_tier: self.lockout_tier,
            locked_until: self.locked_until,
            retry_after_secs: self.retry_after_secs.map(i64::unsigned_abs),
            permissions: rbac::resolve(role_preset, &overrides),
            overrides,
        })
    }
}

/// Every `Operator`, sorted by display name.
pub async fn list(conn: &mut PgConnection) -> Result<Vec<OperatorListItem>, sqlx::Error> {
    let rows: Vec<OperatorRow> = sqlx::query_as(
        "SELECT id, username, display_name, role_preset, last_login_at, is_active,
                pin_hash IS NOT NULL AS has_pin,
                failed_login_attempts, lockout_tier, locked_until,
                CASE WHEN locked_until > now()
                     THEN GREATEST(1, ceil(EXTRACT(EPOCH FROM locked_until - now())))::bigint
                END AS retry_after_secs,
                permissions
         FROM operators
         ORDER BY lower(display_name), username",
    )
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(OperatorRow::into_item)
        .collect())
}
