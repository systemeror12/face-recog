//! PII-safe payloads for the live `Admin` dashboard (FR-008, NFR-003).
//!
//! Every payload is built from an explicit column list, never `SELECT *`, so
//! a new `people` column cannot leak by accident. Payloads carry a `Person`'s
//! full name, type, and level, but never a `Person Identifier` (so no
//! `LRN`), `date_of_birth`, `sex`, contact info, enrollment photo path,
//! `Visitor` purpose or host text, or offline queue payloads and failure
//! details, which can hold lookups typed at a `Kiosk`.

use chrono::{DateTime, NaiveDate, NaiveTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::PgConnection;
use uuid::Uuid;

/// Why an `attendance_updated` event fired. A hint for the dashboard; the
/// record's `status` and times are authoritative.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttendanceChange {
    /// A new `Attendance Record` opened (face scan, `Manual Check-In`, walk-in
    /// `Visitor`, or offline replay).
    CheckedIn,
    /// An open record received its `time_out`.
    CheckedOut,
    /// Guard Undo voided a check-in or reverted a check-out.
    Undone,
    /// An `Operator` corrected the record.
    Corrected,
    /// The day-boundary sweep marked the record `missed_checkout`.
    MissedCheckout,
}

/// Dashboard view of one `Attendance Record`.
#[derive(Debug, Clone, PartialEq, Serialize, sqlx::FromRow)]
pub struct AttendanceRecordView {
    pub id: Uuid,
    pub person_id: Uuid,
    /// `student`, `personnel`, or `visitor`.
    pub person_type: String,
    /// `elementary`, `jhs`, `shs`, or `college` for a `Student`.
    pub academic_level: Option<String>,
    /// `faculty` or `non_teaching` for `Personnel`.
    pub personnel_subtype: Option<String>,
    /// Given, middle, family name, and suffix joined by spaces.
    pub full_name: String,
    /// Operational day the record belongs to.
    pub attendance_date: NaiveDate,
    pub time_in: DateTime<Utc>,
    pub time_out: Option<DateTime<Utc>>,
    /// `open`, `closed`, `missed_checkout`, or `voided`.
    pub status: String,
    /// `face` or `manual`.
    pub check_in_method: String,
    pub check_out_method: Option<String>,
    pub check_in_kiosk_id: Option<Uuid>,
    pub check_in_kiosk_name: Option<String>,
    pub check_out_kiosk_id: Option<Uuid>,
    pub check_out_kiosk_name: Option<String>,
    /// Replayed from a `Kiosk` offline queue.
    pub offline_queued: bool,
    pub updated_at: DateTime<Utc>,
}

/// `SELECT` list and joins for [`AttendanceRecordView`], aliased `a`.
macro_rules! attendance_view_from {
    () => {
        "SELECT a.id, a.person_id, p.person_type, p.academic_level, p.personnel_subtype,
                concat_ws(' ', p.given_name, p.middle_name, p.family_name, p.name_suffix)
                    AS full_name,
                a.attendance_date, a.time_in, a.time_out, a.status,
                a.check_in_method, a.check_out_method,
                a.check_in_kiosk_id, ki.name AS check_in_kiosk_name,
                a.check_out_kiosk_id, ko.name AS check_out_kiosk_name,
                a.offline_queued, a.updated_at
         FROM attendance_records AS a
         JOIN people AS p ON p.id = a.person_id
         LEFT JOIN kiosks AS ki ON ki.id = a.check_in_kiosk_id
         LEFT JOIN kiosks AS ko ON ko.id = a.check_out_kiosk_id "
    };
}
pub(crate) use attendance_view_from;

impl AttendanceRecordView {
    /// Loads one record, or `None` if it does not exist.
    pub async fn load(conn: &mut PgConnection, id: Uuid) -> Result<Option<Self>, sqlx::Error> {
        sqlx::query_as(concat!(attendance_view_from!(), "WHERE a.id = $1"))
            .bind(id)
            .fetch_optional(&mut *conn)
            .await
    }
}

/// `Person`s currently on campus: `open` `Attendance Records` on the
/// current operational day, in total and by `Person` type.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, sqlx::FromRow)]
pub struct Headcount {
    pub present: i64,
    pub students: i64,
    pub personnel: i64,
    pub visitors: i64,
}

impl Headcount {
    /// Present headcount for operational day `date`.
    pub async fn load(conn: &mut PgConnection, date: NaiveDate) -> Result<Self, sqlx::Error> {
        sqlx::query_as(
            "SELECT count(*) AS present,
                    count(*) FILTER (WHERE p.person_type = 'student') AS students,
                    count(*) FILTER (WHERE p.person_type = 'personnel') AS personnel,
                    count(*) FILTER (WHERE p.person_type = 'visitor') AS visitors
             FROM attendance_records AS a
             JOIN people AS p ON p.id = a.person_id
             WHERE a.status = 'open' AND a.attendance_date = $1",
        )
        .bind(date)
        .fetch_one(&mut *conn)
        .await
    }

    /// Present headcount for the current operational day.
    pub async fn load_current(conn: &mut PgConnection) -> Result<Self, sqlx::Error> {
        let day = OperationalDay::current(conn).await?;
        Self::load(conn, day.date).await
    }
}

/// The school day an instant belongs to: the calendar date in the
/// `Institution Profile` time zone after subtracting the day-boundary
/// rollover time. With a 04:00 rollover, 03:59 local time still belongs to
/// the previous day.
#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
pub struct OperationalDay {
    pub date: NaiveDate,
    /// First instant of the day (`date` at the rollover time, local).
    pub starts_at: DateTime<Utc>,
    /// First instant of the next day.
    pub ends_at: DateTime<Utc>,
    pub school_timezone: String,
    pub day_rollover_time: NaiveTime,
}

impl OperationalDay {
    /// The operational day containing `instant`.
    pub async fn at(conn: &mut PgConnection, instant: DateTime<Utc>) -> Result<Self, sqlx::Error> {
        sqlx::query_as(
            "WITH profile AS (
                 SELECT school_timezone AS tz, day_rollover_time AS rollover
                 FROM institution_profile WHERE id = 1
             ), day AS (
                 SELECT tz, rollover,
                        (($1::timestamptz AT TIME ZONE tz) - rollover::interval)::date AS date
                 FROM profile
             )
             SELECT date,
                    (date + rollover) AT TIME ZONE tz AS starts_at,
                    ((date + 1) + rollover) AT TIME ZONE tz AS ends_at,
                    tz AS school_timezone,
                    rollover AS day_rollover_time
             FROM day",
        )
        .bind(instant)
        .fetch_one(&mut *conn)
        .await
    }

    /// The operational day containing the current instant.
    pub async fn current(conn: &mut PgConnection) -> Result<Self, sqlx::Error> {
        Self::at(conn, Utc::now()).await
    }
}

/// Payload of an `attendance_updated` event.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AttendanceUpdated {
    pub change: AttendanceChange,
    pub record: AttendanceRecordView,
    /// Present headcount for the current operational day, read after the
    /// change committed.
    pub headcount: Headcount,
}

impl AttendanceUpdated {
    /// Loads the record and the current headcount. `None` if the record does
    /// not exist.
    pub async fn load(
        conn: &mut PgConnection,
        record_id: Uuid,
        change: AttendanceChange,
    ) -> Result<Option<Self>, sqlx::Error> {
        let Some(record) = AttendanceRecordView::load(conn, record_id).await? else {
            return Ok(None);
        };
        let headcount = Headcount::load_current(conn).await?;
        Ok(Some(Self {
            change,
            record,
            headcount,
        }))
    }
}

/// Payload of a `spoof_alert` event: a `spoof_detected` `Scan Event`. No
/// frame, snapshot, or `Person` reference exists to include (NFR-004).
#[derive(Debug, Clone, PartialEq, Serialize, sqlx::FromRow)]
pub struct SpoofAlert {
    pub scan_event_id: Uuid,
    pub kiosk_id: Uuid,
    pub kiosk_name: String,
    pub occurred_at: DateTime<Utc>,
    pub anti_spoof_score: Option<f32>,
    pub model_version: Option<String>,
}

/// `SELECT` list and joins for [`SpoofAlert`], aliased `s`.
macro_rules! spoof_alert_from {
    () => {
        "SELECT s.id AS scan_event_id, s.kiosk_id, k.name AS kiosk_name, s.occurred_at,
                s.anti_spoof_score, s.model_version
         FROM scan_events AS s
         JOIN kiosks AS k ON k.id = s.kiosk_id
         WHERE s.event_type = 'spoof_detected' "
    };
}
pub(crate) use spoof_alert_from;

impl SpoofAlert {
    /// Loads a `spoof_detected` `Scan Event`. `None` if it does not exist or
    /// has another event type.
    pub async fn load(
        conn: &mut PgConnection,
        scan_event_id: Uuid,
    ) -> Result<Option<Self>, sqlx::Error> {
        sqlx::query_as(concat!(spoof_alert_from!(), "AND s.id = $1"))
            .bind(scan_event_id)
            .fetch_optional(&mut *conn)
            .await
    }
}

/// Payload of a `sync_exception_parked` event. The queued payload and the
/// free-text failure detail stay server-side.
#[derive(Debug, Clone, PartialEq, Serialize, sqlx::FromRow)]
pub struct SyncExceptionParked {
    pub exception_id: Uuid,
    pub kiosk_id: Uuid,
    pub kiosk_name: String,
    /// `manual_check_in`, `manual_check_out`, or `walk_in_visitor`.
    pub entry_kind: String,
    /// Stable machine-readable failure code.
    pub failure_code: String,
    pub queued_at: DateTime<Utc>,
    pub received_at: DateTime<Utc>,
    /// Pending offline sync exceptions across all `Kiosks`, including this
    /// one.
    pub pending_count: i64,
}

impl SyncExceptionParked {
    /// Loads a parked exception and the pending count. `None` if it does not
    /// exist.
    pub async fn load(
        conn: &mut PgConnection,
        exception_id: Uuid,
    ) -> Result<Option<Self>, sqlx::Error> {
        sqlx::query_as(
            "SELECT e.id AS exception_id, e.kiosk_id, k.name AS kiosk_name, e.entry_kind,
                    e.failure_code, e.queued_at, e.received_at,
                    (SELECT count(*) FROM offline_sync_exceptions WHERE status = 'pending')
                        AS pending_count
             FROM offline_sync_exceptions AS e
             JOIN kiosks AS k ON k.id = e.kiosk_id
             WHERE e.id = $1",
        )
        .bind(exception_id)
        .fetch_optional(&mut *conn)
        .await
    }
}

/// Payload of a `sync_exception_resolved` event. Who resolved it and their
/// note stay server-side.
#[derive(Debug, Clone, PartialEq, Serialize, sqlx::FromRow)]
pub struct SyncExceptionResolved {
    pub exception_id: Uuid,
    pub kiosk_id: Uuid,
    pub kiosk_name: String,
    /// `resolved` or `dismissed`.
    pub status: String,
    pub resolved_at: DateTime<Utc>,
    /// Pending offline sync exceptions left across all `Kiosks`.
    pub pending_count: i64,
}

impl SyncExceptionResolved {
    /// Loads a settled exception and the pending count. `None` if it does not
    /// exist or is still pending.
    pub async fn load(
        conn: &mut PgConnection,
        exception_id: Uuid,
    ) -> Result<Option<Self>, sqlx::Error> {
        sqlx::query_as(
            "SELECT e.id AS exception_id, e.kiosk_id, k.name AS kiosk_name, e.status,
                    e.resolved_at,
                    (SELECT count(*) FROM offline_sync_exceptions WHERE status = 'pending')
                        AS pending_count
             FROM offline_sync_exceptions AS e
             JOIN kiosks AS k ON k.id = e.kiosk_id
             WHERE e.id = $1 AND e.status <> 'pending'",
        )
        .bind(exception_id)
        .fetch_optional(&mut *conn)
        .await
    }
}

/// Pending offline sync exceptions across all `Kiosks`.
pub async fn pending_sync_exception_count(conn: &mut PgConnection) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar("SELECT count(*) FROM offline_sync_exceptions WHERE status = 'pending'")
        .fetch_one(&mut *conn)
        .await
}
