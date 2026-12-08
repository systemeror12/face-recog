//! Initial state for the live `Admin` dashboard (FR-008, NFR-003).
//!
//! The dashboard loads [`RealtimeSnapshot`] on first open and after every
//! reconnect or `resync`, then applies live events whose `sequence` is
//! greater than the snapshot's. The bus sequence is read before the
//! database snapshot starts, so every event at or below it describes a change
//! the snapshot already includes. Events above it may also be included and
//! must be applied idempotently (replace the record by `id`).

use chrono::{DateTime, NaiveDate, Utc};
use serde::Serialize;
use sqlx::PgPool;

use super::bus::RealtimeBus;
use super::events::{
    AttendanceRecordView, Headcount, OperationalDay, SpoofAlert, attendance_view_from,
    pending_sync_exception_count, spoof_alert_from,
};

/// Most `Attendance Records` a snapshot returns. Newest check-ins win.
pub const SNAPSHOT_RECORD_LIMIT: i64 = 10_000;
/// Most spoof alerts a snapshot returns. Newest first.
pub const SNAPSHOT_SPOOF_ALERT_LIMIT: i64 = 50;

/// Operational day facts for the dashboard header.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OperationalDayView {
    pub date: NaiveDate,
    pub starts_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    pub school_timezone: String,
    /// `HH:MM`, 24-hour clock.
    pub day_rollover_time: String,
}

impl From<OperationalDay> for OperationalDayView {
    fn from(day: OperationalDay) -> Self {
        Self {
            date: day.date,
            starts_at: day.starts_at,
            ends_at: day.ends_at,
            school_timezone: day.school_timezone,
            day_rollover_time: day.day_rollover_time.format("%H:%M").to_string(),
        }
    }
}

/// Body of `GET /api/realtime/snapshot`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RealtimeSnapshot {
    /// Bus sequence read before the database snapshot began.
    pub sequence: u64,
    pub generated_at: DateTime<Utc>,
    pub operational_day: OperationalDayView,
    pub headcount: Headcount,
    /// Today's `Attendance Records` in every status, newest `time_in` first.
    pub attendance_records: Vec<AttendanceRecordView>,
    /// More than [`SNAPSHOT_RECORD_LIMIT`] records exist for today.
    pub attendance_records_truncated: bool,
    /// Today's `spoof_detected` `Scan Events`, newest first, at most
    /// [`SNAPSHOT_SPOOF_ALERT_LIMIT`].
    pub spoof_alerts: Vec<SpoofAlert>,
    /// Pending offline sync exceptions across all `Kiosks`.
    pub pending_sync_exceptions: i64,
}

/// Reads a consistent snapshot in one read-only `REPEATABLE READ`
/// transaction.
pub async fn load(pool: &PgPool, bus: &RealtimeBus) -> Result<RealtimeSnapshot, sqlx::Error> {
    let sequence = bus.sequence();
    let mut tx = pool.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
        .execute(&mut *tx)
        .await?;

    let generated_at: DateTime<Utc> = sqlx::query_scalar("SELECT now()")
        .fetch_one(&mut *tx)
        .await?;
    let day = OperationalDay::at(&mut tx, generated_at).await?;
    let headcount = Headcount::load(&mut tx, day.date).await?;

    let mut attendance_records: Vec<AttendanceRecordView> = sqlx::query_as(concat!(
        attendance_view_from!(),
        "WHERE a.attendance_date = $1 ORDER BY a.time_in DESC, a.id LIMIT $2"
    ))
    .bind(day.date)
    .bind(SNAPSHOT_RECORD_LIMIT + 1)
    .fetch_all(&mut *tx)
    .await?;
    let attendance_records_truncated = attendance_records.len() as i64 > SNAPSHOT_RECORD_LIMIT;
    attendance_records.truncate(SNAPSHOT_RECORD_LIMIT as usize);

    let spoof_alerts: Vec<SpoofAlert> = sqlx::query_as(concat!(
        spoof_alert_from!(),
        "AND s.occurred_at >= $1 AND s.occurred_at < $2
         ORDER BY s.occurred_at DESC, s.id LIMIT $3"
    ))
    .bind(day.starts_at)
    .bind(day.ends_at)
    .bind(SNAPSHOT_SPOOF_ALERT_LIMIT)
    .fetch_all(&mut *tx)
    .await?;

    let pending_sync_exceptions = pending_sync_exception_count(&mut tx).await?;
    tx.commit().await?;

    Ok(RealtimeSnapshot {
        sequence,
        generated_at,
        operational_day: day.into(),
        headcount,
        attendance_records,
        attendance_records_truncated,
        spoof_alerts,
        pending_sync_exceptions,
    })
}
