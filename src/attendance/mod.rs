//! `Attendance Record` recording service for verified face scans (FR-007,
//! FR-008).
//!
//! A `Person` has one unified, multi-session `Attendance Record` history.
//! Each verified scan runs [`record_scan`], which:
//!
//! 1. takes a per-`Person` PostgreSQL transaction lock ([`lock_person`]), so
//!    concurrent scans of one `Person` at different `Kiosks` run one after
//!    another;
//! 2. ignores a scan inside the per-person cooldown (default 60s) with
//!    [`COOLDOWN_MESSAGE`] and writes nothing;
//! 3. applies the `Kiosk` mode rules in [`modes`] (`Auto`, `Check-In`,
//!    `Check-Out`) against the `Person`'s open session and the operational
//!    day ([`operational_day`]);
//! 4. commits, then pushes `attendance_updated` events to the live `Admin`
//!    dashboard through [`crate::realtime::RealtimeBus`].
//!
//! Callers that need the write inside their own transaction (for example a
//! `Kiosk` handler that also writes other rows) use [`record_scan_in`] and
//! then [`publish_outcome`] after their commit.
//!
//! Guard Undo (FR-006, default 30s window) lives in [`undo`], with its HTTP
//! endpoint in [`undo_http`]. A `Kiosk` handler opens an Undo window for
//! each recorded scan with [`undo::issue_for_outcome`] after the commit.
//! `Manual Check-In` and the day-boundary sweep build on these types but
//! live elsewhere. Every writer takes [`lock_person`] before touching a
//! `Person`'s records, so it serializes with scans.

pub mod modes;
pub mod operational_day;
pub mod record;
pub mod undo;
pub mod undo_http;

use chrono::{DateTime, NaiveDate, Utc};
use serde::Serialize;
use uuid::Uuid;

use crate::error::AppError;
use crate::kiosks::KioskMode;
use crate::realtime::AttendanceChange;

pub use modes::{ModeAction, OpenSession};
pub use operational_day::OperationalDay;
pub use record::{lock_person, publish_outcome, record_scan, record_scan_in};
pub use undo::{
    UndoAction, UndoError, UndoGrant, UndoReason, UndoReasonCode, UndoToken, UndoTokenStore, Undone,
};

/// `Kiosk` prompt for a scan inside the per-person cooldown.
pub const COOLDOWN_MESSAGE: &str = "Already recorded just now";
/// `Kiosk` prompt for a dedicated `Check-Out` scan with no open session. The
/// text matches the FR-007 acceptance criteria exactly.
pub const NO_ACTIVE_CHECK_IN_MESSAGE: &str = "No active check-in found \u{2014} see Guard";
/// Guard notice when a check-in marked an earlier open session
/// `missed_checkout`.
pub const MISSED_CHECKOUT_NOTICE: &str =
    "Previous check-in had no check-out. It was marked as a missed checkout.";

/// A verified face scan to record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScanRequest {
    /// The matched, active `Person`.
    pub person_id: Uuid,
    /// The `Kiosk` that captured the scan.
    pub kiosk_id: Uuid,
    /// The `Kiosk`'s current mode.
    pub mode: KioskMode,
    /// When the scan was verified. Live scans pass `Utc::now()`. It becomes
    /// the `time_in` or `time_out` and picks the operational day.
    pub scanned_at: DateTime<Utc>,
}

/// One `Attendance Record` session as the scan left it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct SessionSummary {
    pub record_id: Uuid,
    pub person_id: Uuid,
    /// Operational day the session belongs to.
    pub attendance_date: NaiveDate,
    pub time_in: DateTime<Utc>,
    /// Set when the scan closed the session.
    pub time_out: Option<DateTime<Utc>>,
}

/// Something the `Kiosk` shows the `Guard` next to a successful scan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "notice", rename_all = "snake_case")]
pub enum GuardNotice {
    /// An earlier open session was marked `missed_checkout` (`time_out`
    /// stays empty) before the new session opened.
    MissedCheckoutMarked {
        record_id: Uuid,
        attendance_date: NaiveDate,
        time_in: DateTime<Utc>,
    },
}

impl GuardNotice {
    /// Text for the `Kiosk`.
    pub fn message(&self) -> &'static str {
        match self {
            Self::MissedCheckoutMarked { .. } => MISSED_CHECKOUT_NOTICE,
        }
    }
}

/// Result of [`record_scan`]. Rejections are normal `Kiosk` prompts, not
/// errors, and wrote nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum ScanOutcome {
    /// A new `open` session was created.
    CheckedIn {
        session: SessionSummary,
        guard_notice: Option<GuardNotice>,
    },
    /// The `Person`'s open session was closed.
    CheckedOut { session: SessionSummary },
    /// The scan fell inside the per-person cooldown. Nothing was written.
    Cooldown {
        /// The latest recorded check-in or check-out the window runs from.
        last_recorded_at: DateTime<Utc>,
        cooldown_seconds: i32,
    },
    /// Dedicated `Check-Out` with no open session for today. Nothing was
    /// written.
    NoActiveCheckIn,
}

impl ScanOutcome {
    /// Whether the scan wrote an `Attendance Record`.
    pub fn is_recorded(&self) -> bool {
        matches!(self, Self::CheckedIn { .. } | Self::CheckedOut { .. })
    }

    /// The session the scan created or closed.
    pub fn session(&self) -> Option<&SessionSummary> {
        match self {
            Self::CheckedIn { session, .. } | Self::CheckedOut { session } => Some(session),
            Self::Cooldown { .. } | Self::NoActiveCheckIn => None,
        }
    }

    /// The `Kiosk` prompt for a rejected scan.
    pub fn rejection_message(&self) -> Option<&'static str> {
        match self {
            Self::Cooldown { .. } => Some(COOLDOWN_MESSAGE),
            Self::NoActiveCheckIn => Some(NO_ACTIVE_CHECK_IN_MESSAGE),
            Self::CheckedIn { .. } | Self::CheckedOut { .. } => None,
        }
    }

    /// Records the scan changed and how, in the order they changed. Empty
    /// for rejections.
    pub fn changes(&self) -> Vec<(Uuid, AttendanceChange)> {
        match self {
            Self::CheckedIn {
                session,
                guard_notice,
            } => {
                let mut changes = Vec::with_capacity(2);
                if let Some(GuardNotice::MissedCheckoutMarked { record_id, .. }) = guard_notice {
                    changes.push((*record_id, AttendanceChange::MissedCheckout));
                }
                changes.push((session.record_id, AttendanceChange::CheckedIn));
                changes
            }
            Self::CheckedOut { session } => {
                vec![(session.record_id, AttendanceChange::CheckedOut)]
            }
            Self::Cooldown { .. } | Self::NoActiveCheckIn => Vec::new(),
        }
    }
}

/// Why a scan could not be recorded at all.
#[derive(Debug, thiserror::Error)]
pub enum AttendanceError {
    #[error("person not found")]
    PersonNotFound,
    /// The `Person` was archived or deactivated after recognition matched.
    #[error("person is not active")]
    PersonNotActive,
    #[error("database error: {0}")]
    Database(#[from] sqlx::Error),
}

impl From<AttendanceError> for AppError {
    fn from(err: AttendanceError) -> Self {
        match err {
            AttendanceError::PersonNotFound => AppError::NotFound,
            AttendanceError::PersonNotActive => AppError::Conflict("Not currently enrolled"),
            AttendanceError::Database(err) => AppError::Database(err),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn summary(n: u128) -> SessionSummary {
        SessionSummary {
            record_id: Uuid::from_u128(n),
            person_id: Uuid::from_u128(99),
            attendance_date: NaiveDate::from_ymd_opt(2026, 3, 10).unwrap(),
            time_in: Utc.with_ymd_and_hms(2026, 3, 10, 0, 0, 0).unwrap(),
            time_out: None,
        }
    }

    #[test]
    fn fr_007_rejection_messages_match_the_kiosk_prompts() {
        let cooldown = ScanOutcome::Cooldown {
            last_recorded_at: Utc.with_ymd_and_hms(2026, 3, 10, 0, 0, 0).unwrap(),
            cooldown_seconds: 60,
        };
        assert_eq!(
            cooldown.rejection_message(),
            Some("Already recorded just now")
        );
        assert_eq!(
            ScanOutcome::NoActiveCheckIn.rejection_message(),
            Some("No active check-in found \u{2014} see Guard")
        );
        assert!(cooldown.changes().is_empty());
        assert!(!cooldown.is_recorded());
    }

    #[test]
    fn fr_008_check_in_over_open_session_reports_missed_checkout_first() {
        let stale = summary(1);
        let outcome = ScanOutcome::CheckedIn {
            session: summary(2),
            guard_notice: Some(GuardNotice::MissedCheckoutMarked {
                record_id: stale.record_id,
                attendance_date: stale.attendance_date,
                time_in: stale.time_in,
            }),
        };
        assert_eq!(
            outcome.changes(),
            vec![
                (Uuid::from_u128(1), AttendanceChange::MissedCheckout),
                (Uuid::from_u128(2), AttendanceChange::CheckedIn),
            ]
        );
        assert!(outcome.is_recorded());
        assert_eq!(outcome.rejection_message(), None);
    }

    #[test]
    fn fr_007_outcome_serializes_with_snake_case_tags() {
        let json = serde_json::to_value(ScanOutcome::NoActiveCheckIn).unwrap();
        assert_eq!(json, serde_json::json!({ "outcome": "no_active_check_in" }));
    }
}
