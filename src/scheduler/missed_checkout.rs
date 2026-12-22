//! Day-boundary missed-checkout sweep (BR-003, FR-013, NFR-005).
//!
//! Marks every `Attendance Record` still open from an earlier operational day
//! `missed_checkout`. `time_out` stays empty, because nobody knows when the
//! `Person` left. Rows are updated in place, never copied or deleted.
//!
//! One transaction does the whole run, so the changes and their `Audit Log`
//! summary commit together:
//!
//! 1. Take the sweep's advisory lock, so concurrent runs go one at a time.
//! 2. Take the attendance lock of each `Person` with a stale session. A scan
//!    in progress finishes first, and a scan that arrives during the sweep
//!    waits and then sees the session already finalized.
//! 3. Mark the records and append the summary, which holds only a count.
//!
//! Step 2 holds one PostgreSQL lock per stale `Person`. The default
//! `max_locks_per_transaction` has room for more than twice the 5,000
//! `Person` target of NFR-008.

use chrono::{DateTime, Utc};
use futures_util::FutureExt;
use futures_util::future::BoxFuture;
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

use super::runner::{Job, JobContext, JobError, RunTrigger, lock_run};
use crate::attendance::lock_person;
use crate::attendance::operational_day::OperationalDay;
use crate::audit::{self, AuditActor, AuditEntry, AuditError};
use crate::realtime::{AttendanceChange, RealtimeBus};

/// `Audit Log` action of a sweep summary.
pub const AUDIT_ACTION: &str = "attendance.missed_checkout_sweep";

/// Advisory lock key held for a whole sweep (ASCII "FRMISSCO").
pub const SWEEP_LOCK_KEY: i64 = 0x4652_4D49_5353_434F;

/// Errors from [`sweep`]. Nothing was changed.
#[derive(Debug, thiserror::Error)]
pub enum SweepError {
    #[error("missed-checkout sweep database error: {0}")]
    Database(#[from] sqlx::Error),
    #[error(transparent)]
    Audit(#[from] AuditError),
}

/// The scheduled job. See the module docs.
#[derive(Debug, Clone, Copy)]
pub struct MissedCheckoutSweep;

impl Job for MissedCheckoutSweep {
    fn name(&self) -> &'static str {
        "missed_checkout_sweep"
    }

    fn run<'a>(&'a self, ctx: &'a JobContext) -> BoxFuture<'a, Result<(), JobError>> {
        async move {
            let marked = sweep(&ctx.pool, ctx.now, ctx.trigger).await?;
            publish(&ctx.realtime, &ctx.pool, &marked).await;
            Ok(())
        }
        .boxed()
    }
}

/// Marks every record left open before the operational day containing `now`,
/// appends the `Audit Log` summary, and returns the marked record ids.
pub async fn sweep(
    pool: &PgPool,
    now: DateTime<Utc>,
    trigger: RunTrigger,
) -> Result<Vec<Uuid>, SweepError> {
    let mut tx = pool.begin().await?;
    lock_run(&mut tx, SWEEP_LOCK_KEY).await?;
    let today = OperationalDay::at(&mut tx, now).await?.date;

    let people: Vec<Uuid> = sqlx::query_scalar(
        "SELECT person_id FROM attendance_records
         WHERE status = 'open' AND time_out IS NULL AND attendance_date < $1
         ORDER BY person_id",
    )
    .bind(today)
    .fetch_all(&mut *tx)
    .await?;
    for person_id in &people {
        lock_person(&mut tx, *person_id).await?;
    }

    // Checks the status again, because a scan may have finalized a session
    // while this waited. Touches only people locked above.
    let marked: Vec<Uuid> = sqlx::query_scalar(
        "UPDATE attendance_records SET status = 'missed_checkout'
         WHERE status = 'open' AND time_out IS NULL AND attendance_date < $1
           AND person_id = ANY($2)
         RETURNING id",
    )
    .bind(today)
    .bind(&people)
    .fetch_all(&mut *tx)
    .await?;

    audit::append(
        &mut tx,
        &AuditEntry::new(
            AuditActor::System,
            AUDIT_ACTION,
            "attendance_record",
            trigger.audit_reason(),
        )
        .after(json!({ "missed_checkout_count": marked.len() })),
    )
    .await?;
    tx.commit().await?;

    tracing::info!(
        operational_day = %today,
        ?trigger,
        missed_checkout_count = marked.len(),
        "missed-checkout sweep finished"
    );
    Ok(marked)
}

/// Tells open dashboards about each marked record. Stops at the first event
/// that is not published (nobody is subscribed, or the database is gone),
/// because dashboards reload their snapshot at the day boundary anyway.
async fn publish(bus: &RealtimeBus, pool: &PgPool, marked: &[Uuid]) {
    for record_id in marked {
        if bus
            .publish_attendance_updated(pool, *record_id, AttendanceChange::MissedCheckout)
            .await
            .is_none()
        {
            break;
        }
    }
}
