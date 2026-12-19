//! Transactional `Attendance Record` writes for face scans and manual entries
//! (FR-007, FR-008, FR-009).

use chrono::{DateTime, NaiveDate, Utc};
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use super::modes::{self, ModeAction, OpenSession};
use super::operational_day::OperationalDay;
use super::{
    AttendanceEntry, AttendanceError, GuardNotice, ScanOutcome, ScanRequest, SessionSummary,
};
use crate::realtime::RealtimeBus;

/// First key of the two-key advisory lock taken per `Person` ("ATTD"). The
/// second key is a hash of the `Person` id. Two-key locks never collide with
/// the single-key locks used elsewhere (for example `Admin` bootstrap).
const PERSON_LOCK_NAMESPACE: i32 = 0x4154_5444;

/// Takes the per-`Person` attendance lock until `tx` commits or rolls back.
///
/// Every writer of a `Person`'s `Attendance Records` takes this lock before
/// reading their open session or cooldown, so concurrent scans at different
/// `Kiosks` run one after another and each sees the last one's commit. Hash
/// collisions between two `Person` ids only make them wait on each other.
pub async fn lock_person(
    tx: &mut Transaction<'_, Postgres>,
    person_id: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT pg_advisory_xact_lock($1, hashtext($2::text))")
        .bind(PERSON_LOCK_NAMESPACE)
        .bind(person_id)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// Records a verified scan in its own transaction, then publishes the
/// changes to the live `Admin` dashboard after the commit.
pub async fn record_scan(
    pool: &PgPool,
    bus: &RealtimeBus,
    request: ScanRequest,
) -> Result<ScanOutcome, AttendanceError> {
    let mut tx = pool.begin().await?;
    let outcome = record_scan_in(&mut tx, &request).await?;
    if outcome.is_recorded() {
        tx.commit().await?;
        publish_outcome(bus, pool, &outcome).await;
    } else {
        // Nothing was written. Rolling back just releases the lock.
        tx.rollback().await?;
    }
    Ok(outcome)
}

/// Records a verified scan inside the caller's transaction. The caller must
/// commit and then call [`publish_outcome`]. Rejections write nothing.
pub async fn record_scan_in(
    tx: &mut Transaction<'_, Postgres>,
    request: &ScanRequest,
) -> Result<ScanOutcome, AttendanceError> {
    record_entry_in(tx, &AttendanceEntry::from(request)).await
}

/// Records any [`AttendanceEntry`] inside the caller's transaction, applying
/// the per-person cooldown and the `Kiosk` mode rules. The caller must commit
/// and then call [`publish_outcome`]. Rejections write nothing.
///
/// This is the one place that opens and closes sessions. Live face scans,
/// `Manual Check-In`, walk-in `Visitor` check-ins, and offline replays all go
/// through it.
pub async fn record_entry_in(
    tx: &mut Transaction<'_, Postgres>,
    entry: &AttendanceEntry<'_>,
) -> Result<ScanOutcome, AttendanceError> {
    lock_person(tx, entry.person_id).await?;
    // Read only after the lock, in a new statement, so this sees every entry
    // that committed while this one waited.
    let state = PersonState::load(tx, entry.person_id).await?;
    match state.person_status.as_deref() {
        None => return Err(AttendanceError::PersonNotFound),
        Some("active") => {}
        Some(_) => return Err(AttendanceError::PersonNotActive),
    }

    if let Some(last_recorded_at) = state.last_recorded_at
        && modes::within_cooldown(
            Some(last_recorded_at),
            entry.recorded_at,
            state.scan_cooldown_seconds,
        )
    {
        if !entry.allow_duplicate {
            return Ok(ScanOutcome::Cooldown {
                last_recorded_at,
                cooldown_seconds: state.scan_cooldown_seconds,
            });
        }
        if entry.recorded_at < last_recorded_at {
            return Err(AttendanceError::OutOfOrder { last_recorded_at });
        }
    }

    let today = OperationalDay::at(tx, entry.recorded_at).await?.date;
    match modes::decide(entry.mode, state.open_session(), today) {
        ModeAction::CheckIn { mark_missed } => {
            let guard_notice = match mark_missed {
                Some(stale) => {
                    mark_missed_checkout(tx, stale.id).await?;
                    Some(GuardNotice::MissedCheckoutMarked {
                        record_id: stale.id,
                        attendance_date: stale.attendance_date,
                        time_in: stale.time_in,
                    })
                }
                None => None,
            };
            let session = open_session(tx, entry, today).await?;
            Ok(ScanOutcome::CheckedIn {
                session,
                guard_notice,
            })
        }
        ModeAction::CheckOut(open) => {
            let session = close_session(tx, open, entry).await?;
            Ok(ScanOutcome::CheckedOut { session })
        }
        ModeAction::RejectNoActiveCheckIn => Ok(ScanOutcome::NoActiveCheckIn),
    }
}

/// Pushes one `attendance_updated` event per changed record. Call only after
/// the transaction that recorded `outcome` committed. Never fails: publish
/// errors are logged by the bus.
pub async fn publish_outcome(bus: &RealtimeBus, pool: &PgPool, outcome: &ScanOutcome) {
    for (record_id, change) in outcome.changes() {
        bus.publish_attendance_updated(pool, record_id, change)
            .await;
    }
}

/// What the rules need to know about a `Person`, read under the lock.
#[derive(Debug, sqlx::FromRow)]
struct PersonState {
    /// `None` when the `Person` does not exist.
    person_status: Option<String>,
    scan_cooldown_seconds: i32,
    /// Latest `time_in` or `time_out` across non-voided records. A record
    /// voided by Guard Undo does not start a cooldown.
    last_recorded_at: Option<DateTime<Utc>>,
    open_id: Option<Uuid>,
    open_attendance_date: Option<NaiveDate>,
    open_time_in: Option<DateTime<Utc>>,
}

impl PersonState {
    async fn load(
        tx: &mut Transaction<'_, Postgres>,
        person_id: Uuid,
    ) -> Result<Self, sqlx::Error> {
        sqlx::query_as(
            "SELECT p.status AS person_status,
                    ip.scan_cooldown_seconds,
                    (SELECT max(greatest(a.time_in, a.time_out))
                     FROM attendance_records AS a
                     WHERE a.person_id = $1 AND a.status <> 'voided') AS last_recorded_at,
                    o.id AS open_id,
                    o.attendance_date AS open_attendance_date,
                    o.time_in AS open_time_in
             FROM institution_profile AS ip
             LEFT JOIN people AS p ON p.id = $1
             LEFT JOIN attendance_records AS o ON o.person_id = $1 AND o.status = 'open'
             WHERE ip.id = 1",
        )
        .bind(person_id)
        .fetch_one(&mut **tx)
        .await
    }

    fn open_session(&self) -> Option<OpenSession> {
        Some(OpenSession {
            id: self.open_id?,
            attendance_date: self.open_attendance_date?,
            time_in: self.open_time_in?,
        })
    }
}

async fn mark_missed_checkout(
    tx: &mut Transaction<'_, Postgres>,
    record_id: Uuid,
) -> Result<(), sqlx::Error> {
    let updated = sqlx::query(
        "UPDATE attendance_records SET status = 'missed_checkout'
         WHERE id = $1 AND status = 'open'",
    )
    .bind(record_id)
    .execute(&mut **tx)
    .await?;
    expect_one_row(updated.rows_affected())
}

async fn open_session(
    tx: &mut Transaction<'_, Postgres>,
    entry: &AttendanceEntry<'_>,
    attendance_date: NaiveDate,
) -> Result<SessionSummary, sqlx::Error> {
    let record_id = sqlx::query_scalar(
        "INSERT INTO attendance_records
             (person_id, attendance_date, time_in, status, check_in_method, check_in_kiosk_id,
              check_in_operator_id, offline_queued, visit_purpose, visit_host, pass_no)
         VALUES ($1, $2, $3, 'open', $4, $5, $6, $7, $8, $9, $10)
         RETURNING id",
    )
    .bind(entry.person_id)
    .bind(attendance_date)
    .bind(entry.recorded_at)
    .bind(entry.method.as_db_str())
    .bind(entry.kiosk_id)
    .bind(entry.method.operator_id())
    .bind(entry.offline_queued)
    .bind(entry.visit.map(|visit| visit.purpose))
    .bind(entry.visit.map(|visit| visit.host))
    .bind(entry.visit.map(|visit| visit.pass_no))
    .fetch_one(&mut **tx)
    .await?;
    Ok(SessionSummary {
        record_id,
        person_id: entry.person_id,
        attendance_date,
        time_in: entry.recorded_at,
        time_out: None,
    })
}

async fn close_session(
    tx: &mut Transaction<'_, Postgres>,
    open: OpenSession,
    entry: &AttendanceEntry<'_>,
) -> Result<SessionSummary, sqlx::Error> {
    let updated = sqlx::query(
        "UPDATE attendance_records
         SET status = 'closed', time_out = $2, check_out_method = $3, check_out_kiosk_id = $4,
             check_out_operator_id = $5, offline_queued = offline_queued OR $6
         WHERE id = $1 AND status = 'open'",
    )
    .bind(open.id)
    .bind(entry.recorded_at)
    .bind(entry.method.as_db_str())
    .bind(entry.kiosk_id)
    .bind(entry.method.operator_id())
    .bind(entry.offline_queued)
    .execute(&mut **tx)
    .await?;
    expect_one_row(updated.rows_affected())?;
    Ok(SessionSummary {
        record_id: open.id,
        person_id: entry.person_id,
        attendance_date: open.attendance_date,
        time_in: open.time_in,
        time_out: Some(entry.recorded_at),
    })
}

/// The lock guarantees the open session read above is still open. A miss
/// means a writer skipped [`lock_person`], so fail the transaction rather
/// than report a change that did not happen.
fn expect_one_row(rows: u64) -> Result<(), sqlx::Error> {
    if rows == 1 {
        Ok(())
    } else {
        Err(sqlx::Error::RowNotFound)
    }
}
