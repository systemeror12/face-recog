//! Server-side progressive lockout and `Admin` manual unlock (NFR-001).
//!
//! State lives on the `operators` row (`failed_login_attempts`,
//! `lockout_tier`, `locked_until`), so it survives browser and server
//! restarts. Every change is one conditional `UPDATE ... RETURNING`, which
//! PostgreSQL applies under the row lock and re-checks against the latest row
//! version, so concurrent wrong-password requests cannot lose a count or
//! slip past a lock that another request just set.
//!
//! Each run of [`FAILURES_BEFORE_LOCKOUT`] consecutive failures locks the
//! `Operator` for the next step of [`LOCKOUT_SCHEDULE_SECS`] and restarts the
//! count. The tier stays at the last step until a successful sign-in or an
//! `Admin` unlock resets it. Attempts made while locked are refused without
//! being counted.

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::json;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use crate::audit::{self, AuditActor, AuditEntry, AuditError};

/// Consecutive failures that trigger a lockout.
pub const FAILURES_BEFORE_LOCKOUT: i32 = 5;
/// Lockout length per tier: 30s, 2m, 5m, then 15m for every later lockout.
pub const LOCKOUT_SCHEDULE_SECS: [i32; 4] = [30, 120, 300, 900];

/// Result of recording a failed attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureOutcome {
    /// Counted; the `Operator` is not locked yet.
    Counted { failed_attempts: i32 },
    /// The `Operator` is locked, by this failure or a concurrent one.
    Locked { retry_after_secs: u64 },
    /// The `Operator` no longer exists.
    Missing,
}

/// Seconds until `operator_id` may try again, or `None` when not locked.
pub async fn lock_remaining(
    conn: &mut PgConnection,
    operator_id: Uuid,
) -> Result<Option<u64>, sqlx::Error> {
    let remaining: Option<Option<i64>> = sqlx::query_scalar(
        "SELECT CASE WHEN locked_until > now()
                     THEN GREATEST(1, ceil(EXTRACT(EPOCH FROM locked_until - now())))::bigint
                END
         FROM operators WHERE id = $1",
    )
    .bind(operator_id)
    .fetch_optional(&mut *conn)
    .await?;
    Ok(remaining.flatten().map(|secs| secs.unsigned_abs()))
}

/// Atomically counts one failed password (or PIN) attempt.
pub async fn record_failure(
    conn: &mut PgConnection,
    operator_id: Uuid,
) -> Result<FailureOutcome, sqlx::Error> {
    let row: Option<(i32, Option<i64>)> = sqlx::query_as(
        "UPDATE operators SET
             failed_login_attempts = CASE
                 WHEN failed_login_attempts + 1 >= $2 THEN 0
                 ELSE failed_login_attempts + 1
             END,
             lockout_tier = CASE
                 WHEN failed_login_attempts + 1 >= $2
                 THEN LEAST(lockout_tier + 1, cardinality($3::int4[]))
                 ELSE lockout_tier
             END,
             locked_until = CASE
                 WHEN failed_login_attempts + 1 >= $2
                 THEN now() + make_interval(
                     secs => ($3::int4[])[LEAST(lockout_tier + 1, cardinality($3::int4[]))])
                 ELSE locked_until
             END
         WHERE id = $1 AND (locked_until IS NULL OR locked_until <= now())
         RETURNING failed_login_attempts,
                   CASE WHEN locked_until > now()
                        THEN GREATEST(1, ceil(EXTRACT(EPOCH FROM locked_until - now())))::bigint
                   END",
    )
    .bind(operator_id)
    .bind(FAILURES_BEFORE_LOCKOUT)
    .bind(LOCKOUT_SCHEDULE_SECS.to_vec())
    .fetch_optional(&mut *conn)
    .await?;

    match row {
        Some((_, Some(secs))) => {
            tracing::warn!(%operator_id, lockout_secs = secs, "operator locked out after repeated failed sign-ins");
            Ok(FailureOutcome::Locked {
                retry_after_secs: secs.unsigned_abs(),
            })
        }
        Some((failed_attempts, None)) => Ok(FailureOutcome::Counted { failed_attempts }),
        // Already locked by a concurrent request, or gone.
        None => Ok(match lock_remaining(conn, operator_id).await? {
            Some(retry_after_secs) => FailureOutcome::Locked { retry_after_secs },
            None => FailureOutcome::Missing,
        }),
    }
}

/// Lockout state of one `Operator`, as shown to an `Admin`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, sqlx::FromRow)]
pub struct LockoutState {
    pub failed_login_attempts: i32,
    pub lockout_tier: i16,
    pub locked_until: Option<DateTime<Utc>>,
}

/// Errors from [`unlock`].
#[derive(Debug, thiserror::Error)]
pub enum UnlockError {
    #[error("unlock reason must not be blank")]
    BlankReason,
    #[error("operator not found")]
    NotFound,
    #[error("unlock audit failed: {0}")]
    Audit(#[from] AuditError),
    #[error("unlock database error: {0}")]
    Database(#[from] sqlx::Error),
}

/// Clears the lockout state of `target_id` on behalf of `admin_id`, and
/// appends an `operator.unlock` `Audit Log` entry in the same transaction.
pub async fn unlock(
    pool: &PgPool,
    admin_id: Uuid,
    target_id: Uuid,
    reason: &str,
) -> Result<LockoutState, UnlockError> {
    if reason.trim().is_empty() {
        return Err(UnlockError::BlankReason);
    }

    let mut tx = pool.begin().await?;
    let before: Option<LockoutState> = sqlx::query_as(
        "SELECT failed_login_attempts, lockout_tier, locked_until
         FROM operators WHERE id = $1 FOR UPDATE",
    )
    .bind(target_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(before) = before else {
        return Err(UnlockError::NotFound);
    };

    let after: LockoutState = sqlx::query_as(
        "UPDATE operators
         SET failed_login_attempts = 0, lockout_tier = 0, locked_until = NULL
         WHERE id = $1
         RETURNING failed_login_attempts, lockout_tier, locked_until",
    )
    .bind(target_id)
    .fetch_one(&mut *tx)
    .await?;

    audit::append(
        &mut tx,
        &AuditEntry::new(
            AuditActor::Operator(admin_id),
            "operator.unlock",
            "operator",
            reason,
        )
        .entity_id(target_id.to_string())
        .before(json!(before))
        .after(json!(after)),
    )
    .await?;
    tx.commit().await?;

    tracing::info!(%admin_id, %target_id, "operator unlocked by admin");
    Ok(after)
}
