//! Daily `Scan Event` retention purge (NFR-005, NFR-006).
//!
//! Deletes every `Scan Event` older than the `Admin`'s
//! `scan_event_retention_days` (default 90). One transaction holds the
//! purge's advisory lock, deletes the rows, and appends the `Audit Log`
//! summary, which holds only a count.

use chrono::{DateTime, TimeDelta, Utc};
use futures_util::FutureExt;
use futures_util::future::BoxFuture;
use serde_json::json;
use sqlx::PgPool;

use super::runner::{Job, JobContext, JobError, RunTrigger, lock_run};
use crate::audit::{self, AuditActor, AuditEntry};
use crate::settings::kiosk_settings;

/// `Audit Log` action of a purge summary.
pub const AUDIT_ACTION: &str = "scan_event.retention_purge";

/// Advisory lock key held for a whole purge (ASCII "FRSCNPUR").
pub const PURGE_LOCK_KEY: i64 = 0x4652_5343_4E50_5552;

/// The scheduled job. See the module docs.
#[derive(Debug, Clone, Copy)]
pub struct PurgeScanEvents;

impl Job for PurgeScanEvents {
    fn name(&self) -> &'static str {
        "purge_scan_events"
    }

    fn run<'a>(&'a self, ctx: &'a JobContext) -> BoxFuture<'a, Result<(), JobError>> {
        async move {
            purge(&ctx.pool, ctx.now, ctx.trigger).await?;
            Ok(())
        }
        .boxed()
    }
}

/// Deletes every `Scan Event` whose retention window has passed at `now`,
/// appends the `Audit Log` summary, and returns how many were deleted. On an
/// error nothing was changed.
pub async fn purge(
    pool: &PgPool,
    now: DateTime<Utc>,
    trigger: RunTrigger,
) -> Result<u64, JobError> {
    let mut tx = pool.begin().await?;
    lock_run(&mut tx, PURGE_LOCK_KEY).await?;
    let retention_days = kiosk_settings::load(&mut tx)
        .await?
        .settings
        .scan_event_retention_days;

    let deleted = sqlx::query("DELETE FROM scan_events WHERE occurred_at <= $1")
        .bind(now - TimeDelta::days(retention_days.into()))
        .execute(&mut *tx)
        .await?
        .rows_affected();

    audit::append(
        &mut tx,
        &AuditEntry::new(
            AuditActor::System,
            AUDIT_ACTION,
            "scan_event",
            trigger.audit_reason(),
        )
        .after(json!({ "scan_events_deleted": deleted })),
    )
    .await?;
    tx.commit().await?;

    tracing::info!(
        ?trigger,
        retention_days,
        scan_events_deleted = deleted,
        "Scan Event retention purge finished"
    );
    Ok(deleted)
}
