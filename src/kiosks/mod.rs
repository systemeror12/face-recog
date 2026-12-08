//! Named `Kiosk` lifecycle: activation, takeover, and re-authenticated
//! station controls (FR-001, NFR-001, NFR-002, NFR-005, FR-1 D1, FR-1 D4).
//!
//! - [`activate`]: binds a 16-hour `Kiosk` session to a named `Kiosk`, its
//!   mode (`auto`, `check_in`, `check_out`), and lock mode (`attended`,
//!   `unattended`), behind the DepEd DO 003 Compliance Gate.
//! - [`takeover`]: detects a live session on the `Kiosk` and the typed
//!   conflict that asks the caller to confirm a takeover.
//! - [`mode_switch`]: changes the mode or lock mode of the active `Kiosk`
//!   after `Operator` re-authentication.
//! - [`control`]: fullscreen exit and `Unattended` Guard rail unlock, both
//!   after `Operator` re-authentication, plus the shared re-authentication
//!   step.
//! - [`scan_ws`]: the face scan WebSocket with the `YuNet` stability lock,
//!   multi-face guard, and post-lock verification and attendance pipeline
//!   (`T24`, `FR-004` to `FR-008`, `NFR-003`).
//! - [`routes`]: the HTTP API under `/api/kiosks`.
//!
//! Every state change locks the `kiosks` row first, so activation, takeover,
//! mode switches, and fullscreen exit on one `Kiosk` run one at a time, and
//! appends an `Audit Log` entry in the same transaction.

pub mod activate;
pub mod control;
pub mod mode_switch;
pub mod routes;
pub mod scan_ws;
pub mod takeover;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::audit::{self, AuditActor, AuditEntry};
use crate::error::AppError;
use crate::settings;

/// `audit_log.entity_type` for `Kiosk` changes.
pub const AUDIT_ENTITY_TYPE: &str = "kiosk";
/// Longest accepted `Kiosk` name, in characters.
pub const MAX_KIOSK_NAME_CHARS: usize = 64;

/// What a `Kiosk` records on a verified scan (`kiosks.mode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KioskMode {
    /// Opens a new session or closes an open one.
    Auto,
    CheckIn,
    CheckOut,
}

impl KioskMode {
    pub fn as_db_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::CheckIn => "check_in",
            Self::CheckOut => "check_out",
        }
    }

    pub fn from_db(value: &str) -> Option<Self> {
        match value {
            "auto" => Some(Self::Auto),
            "check_in" => Some(Self::CheckIn),
            "check_out" => Some(Self::CheckOut),
            _ => None,
        }
    }
}

/// Whether Guard rail actions need re-authentication (`kiosks.lock_mode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LockMode {
    /// A `Guard` stands at the station. Guard rail actions open directly.
    Attended,
    /// Nobody stands at the station. Guard rail actions need re-authentication.
    Unattended,
}

impl LockMode {
    pub fn as_db_str(self) -> &'static str {
        match self {
            Self::Attended => "attended",
            Self::Unattended => "unattended",
        }
    }

    pub fn from_db(value: &str) -> Option<Self> {
        match value {
            "attended" => Some(Self::Attended),
            "unattended" => Some(Self::Unattended),
            _ => None,
        }
    }
}

/// The `Operator` behind a live `Kiosk` session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct KioskOperator {
    pub id: Uuid,
    pub username: String,
    pub display_name: String,
}

/// The live (unrevoked and unexpired) session on a `Kiosk`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LiveSession {
    pub operator: KioskOperator,
    pub activated_at: DateTime<Utc>,
    /// The session's hard 16-hour deadline.
    pub expires_at: DateTime<Utc>,
}

/// A named `Kiosk` and its live session, if any.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Kiosk {
    pub id: Uuid,
    pub name: String,
    pub mode: KioskMode,
    pub lock_mode: LockMode,
    pub is_active: bool,
    pub last_seen_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    /// `null` when nobody has the `Kiosk` activated.
    pub active_session: Option<LiveSession>,
}

/// SQL that reads `Kiosk` rows with their live session. A session counts as
/// live when it is unrevoked, inside both deadlines, and its `Operator` is
/// active, which matches what `auth::session::validate` accepts.
/// `sessions_one_live_per_kiosk` keeps the join to at most one row.
macro_rules! kiosk_select {
    ($tail:literal) => {
        concat!(
            "SELECT k.id, k.name, k.mode, k.lock_mode, k.is_active, k.last_seen_at,
                    k.created_at, o.id AS operator_id, o.username, o.display_name,
                    s.created_at AS activated_at, s.absolute_expires_at
             FROM kiosks AS k
             LEFT JOIN (sessions AS s JOIN operators AS o ON o.id = s.operator_id AND o.is_active)
               ON s.kiosk_id = k.id
              AND s.revoked_at IS NULL
              AND s.idle_expires_at > now()
              AND s.absolute_expires_at > now() ",
            $tail
        )
    };
}

#[derive(sqlx::FromRow)]
pub(crate) struct KioskRow {
    id: Uuid,
    name: String,
    mode: String,
    lock_mode: String,
    is_active: bool,
    last_seen_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
    operator_id: Option<Uuid>,
    username: Option<String>,
    display_name: Option<String>,
    activated_at: Option<DateTime<Utc>>,
    absolute_expires_at: Option<DateTime<Utc>>,
}

impl KioskRow {
    pub(crate) fn into_kiosk(self) -> Result<Kiosk, AppError> {
        let active_session = match (
            self.operator_id,
            self.username,
            self.display_name,
            self.activated_at,
            self.absolute_expires_at,
        ) {
            (
                Some(id),
                Some(username),
                Some(display_name),
                Some(activated_at),
                Some(expires_at),
            ) => Some(LiveSession {
                operator: KioskOperator {
                    id,
                    username,
                    display_name,
                },
                activated_at,
                expires_at,
            }),
            _ => None,
        };
        Ok(Kiosk {
            id: self.id,
            mode: parse_mode(&self.mode)?,
            lock_mode: parse_lock_mode(&self.lock_mode)?,
            name: self.name,
            is_active: self.is_active,
            last_seen_at: self.last_seen_at,
            created_at: self.created_at,
            active_session,
        })
    }
}

pub(crate) fn parse_mode(value: &str) -> Result<KioskMode, AppError> {
    KioskMode::from_db(value)
        .ok_or_else(|| AppError::Internal(anyhow::anyhow!("kiosk has an unknown mode")))
}

pub(crate) fn parse_lock_mode(value: &str) -> Result<LockMode, AppError> {
    LockMode::from_db(value)
        .ok_or_else(|| AppError::Internal(anyhow::anyhow!("kiosk has an unknown lock mode")))
}

/// Every named `Kiosk`, ordered by name, with its live session.
pub async fn list(conn: &mut PgConnection) -> Result<Vec<Kiosk>, AppError> {
    let rows: Vec<KioskRow> = sqlx::query_as(kiosk_select!("ORDER BY lower(k.name), k.id"))
        .fetch_all(&mut *conn)
        .await?;
    rows.into_iter().map(KioskRow::into_kiosk).collect()
}

/// One named `Kiosk` with its live session.
pub async fn get(conn: &mut PgConnection, kiosk_id: Uuid) -> Result<Option<Kiosk>, AppError> {
    let row: Option<KioskRow> = sqlx::query_as(kiosk_select!("WHERE k.id = $1"))
        .bind(kiosk_id)
        .fetch_optional(&mut *conn)
        .await?;
    row.map(KioskRow::into_kiosk).transpose()
}

/// The mode and lock mode of a `Kiosk` row locked `FOR UPDATE`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LockedKiosk {
    pub mode: KioskMode,
    pub lock_mode: LockMode,
}

/// Locks an active `Kiosk` row `FOR UPDATE` inside the caller's
/// transaction. Every `Kiosk` state change takes this lock first.
pub(crate) async fn lock_kiosk(
    conn: &mut PgConnection,
    kiosk_id: Uuid,
) -> Result<Option<LockedKiosk>, AppError> {
    let row: Option<(String, String)> =
        sqlx::query_as("SELECT mode, lock_mode FROM kiosks WHERE id = $1 AND is_active FOR UPDATE")
            .bind(kiosk_id)
            .fetch_optional(&mut *conn)
            .await?;
    row.map(|(mode, lock_mode)| {
        Ok(LockedKiosk {
            mode: parse_mode(&mode)?,
            lock_mode: parse_lock_mode(&lock_mode)?,
        })
    })
    .transpose()
}

/// The caller's reason when given, else `default`. A given reason must not
/// be blank or longer than [`settings::MAX_REASON_CHARS`].
pub(crate) fn audit_reason(reason: Option<&str>, default: &str) -> Result<String, AppError> {
    Ok(optional_reason(reason)?.unwrap_or_else(|| default.to_owned()))
}

/// The caller's trimmed reason, checked like [`audit_reason`], or `None`.
pub(crate) fn optional_reason(reason: Option<&str>) -> Result<Option<String>, AppError> {
    reason
        .map(|reason| {
            settings::check_reason(reason)?;
            Ok(reason.trim().to_owned())
        })
        .transpose()
}

/// `Kiosk` create body.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateKioskRequest {
    pub name: String,
    #[serde(default)]
    pub reason: Option<String>,
}

/// Creates a named `Kiosk` (`auto`, `attended` by default) on behalf of
/// `actor_id` and appends a `kiosk.create` `Audit Log` entry. Names are
/// unique ignoring case.
pub async fn create(
    pool: &PgPool,
    actor_id: Uuid,
    request: &CreateKioskRequest,
) -> Result<Kiosk, AppError> {
    let name = request.name.trim();
    if name.is_empty() {
        return Err(AppError::Validation("Kiosk name must not be blank."));
    }
    if name.chars().count() > MAX_KIOSK_NAME_CHARS {
        return Err(AppError::Validation(
            "Kiosk name must be at most 64 characters.",
        ));
    }
    let reason = audit_reason(request.reason.as_deref(), "Kiosk created.")?;

    let mut tx = pool.begin().await?;
    let id: Uuid = sqlx::query_scalar("INSERT INTO kiosks (name) VALUES ($1) RETURNING id")
        .bind(name)
        .fetch_one(&mut *tx)
        .await
        .map_err(|err| match err.as_database_error() {
            Some(db) if db.is_unique_violation() => {
                AppError::Conflict("A Kiosk with that name already exists.")
            }
            _ => AppError::Database(err),
        })?;
    let kiosk = get(&mut tx, id).await?.ok_or(AppError::NotFound)?;

    audit::append(
        &mut tx,
        &AuditEntry::new(
            AuditActor::Operator(actor_id),
            "kiosk.create",
            AUDIT_ENTITY_TYPE,
            reason,
        )
        .entity_id(id.to_string())
        .after(json!({
            "name": kiosk.name,
            "mode": kiosk.mode,
            "lock_mode": kiosk.lock_mode,
        })),
    )
    .await
    .map_err(|err| AppError::Internal(err.into()))?;
    tx.commit().await?;

    tracing::info!(%actor_id, kiosk_id = %id, "kiosk created");
    Ok(kiosk)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fr_001_modes_round_trip_through_their_stored_values() {
        for mode in [KioskMode::Auto, KioskMode::CheckIn, KioskMode::CheckOut] {
            assert_eq!(KioskMode::from_db(mode.as_db_str()), Some(mode));
            assert_eq!(json!(mode), json!(mode.as_db_str()));
        }
        for lock in [LockMode::Attended, LockMode::Unattended] {
            assert_eq!(LockMode::from_db(lock.as_db_str()), Some(lock));
            assert_eq!(json!(lock), json!(lock.as_db_str()));
        }
        assert_eq!(KioskMode::from_db("Auto"), None);
        assert_eq!(LockMode::from_db("locked"), None);
    }

    #[test]
    fn nfr_005_kiosk_audit_reason_defaults_and_rejects_blank() {
        assert_eq!(
            audit_reason(None, "Kiosk created.").unwrap(),
            "Kiosk created."
        );
        assert_eq!(
            audit_reason(Some("  Shift change  "), "x").unwrap(),
            "Shift change"
        );
        assert!(matches!(
            audit_reason(Some("   "), "x"),
            Err(AppError::Validation(_))
        ));
    }
}
