//! Pure cooldown and `Kiosk` mode rules for a verified face scan (FR-007).
//!
//! These functions decide what a scan does from state the caller already
//! read under the per-`Person` lock. They never touch the database, so the
//! rules are unit-tested here and applied by [`super::record`].

use chrono::{DateTime, NaiveDate, TimeDelta, Utc};
use uuid::Uuid;

use crate::kiosks::KioskMode;

/// The `Person`'s one `open` `Attendance Record`, if any.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenSession {
    pub id: Uuid,
    /// Operational day the session was opened on.
    pub attendance_date: NaiveDate,
    pub time_in: DateTime<Utc>,
}

impl OpenSession {
    /// Whether the session was opened on an operational day before `today`,
    /// so the day-boundary sweep should already have closed it.
    pub fn is_stale(&self, today: NaiveDate) -> bool {
        self.attendance_date < today
    }
}

/// What a scan past the cooldown does in the current `Kiosk` mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModeAction {
    /// Open a new session. When `mark_missed` is set, that session is marked
    /// `missed_checkout` first, keeping `time_out` empty, and the `Kiosk`
    /// shows a Guard notice.
    CheckIn { mark_missed: Option<OpenSession> },
    /// Close this open session with the scan time as `time_out`.
    CheckOut(OpenSession),
    /// Dedicated `Check-Out` with no open session for today: write nothing.
    RejectNoActiveCheckIn,
}

/// Whether a scan at `scanned_at` falls inside the cooldown window after
/// the `Person`'s latest recorded check-in or check-out.
///
/// A scan earlier than `last_recorded_at` (clock skew or an out-of-order
/// request) also counts as inside the window, so a check-out can never land
/// before its check-in.
pub fn within_cooldown(
    last_recorded_at: Option<DateTime<Utc>>,
    scanned_at: DateTime<Utc>,
    cooldown_seconds: i32,
) -> bool {
    match last_recorded_at {
        Some(last) => scanned_at - last < TimeDelta::seconds(i64::from(cooldown_seconds)),
        None => false,
    }
}

/// Applies the `Kiosk` mode rules to a scan past the cooldown.
///
/// - `Auto` closes today's open session, or opens a new one. Completed
///   sessions are never touched, so a `Person` can have several sessions on
///   one day.
/// - `Check-In` opens a new session. An open session (from today or an
///   earlier day) is marked `missed_checkout` first, with a Guard notice.
/// - `Check-Out` closes today's open session, or rejects.
///
/// An open session from an earlier operational day is stale: the
/// day-boundary sweep has not reached it yet. `Auto` treats the scan as an
/// arrival and marks the stale session `missed_checkout` instead of closing
/// it with a `time_out` from another day. `Check-Out` rejects without writing
/// and leaves the stale session to the sweep.
pub fn decide(mode: KioskMode, open: Option<OpenSession>, today: NaiveDate) -> ModeAction {
    match (mode, open) {
        (KioskMode::Auto, Some(session)) if !session.is_stale(today) => {
            ModeAction::CheckOut(session)
        }
        (KioskMode::Auto | KioskMode::CheckIn, session) => ModeAction::CheckIn {
            mark_missed: session,
        },
        (KioskMode::CheckOut, Some(session)) if !session.is_stale(today) => {
            ModeAction::CheckOut(session)
        }
        (KioskMode::CheckOut, _) => ModeAction::RejectNoActiveCheckIn,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn at(h: u32, m: u32, s: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 3, 10, h, m, s).unwrap()
    }

    fn day(d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 3, d).unwrap()
    }

    fn session(date: NaiveDate) -> OpenSession {
        OpenSession {
            id: Uuid::from_u128(7),
            attendance_date: date,
            time_in: at(0, 0, 0),
        }
    }

    #[test]
    fn fr_007_cooldown_window_is_exclusive_of_its_end() {
        let last = Some(at(8, 0, 0));
        assert!(!within_cooldown(None, at(8, 0, 0), 60));
        assert!(within_cooldown(last, at(8, 0, 0), 60));
        assert!(within_cooldown(last, at(8, 0, 20), 60));
        assert!(within_cooldown(last, at(8, 0, 59), 60));
        assert!(!within_cooldown(last, at(8, 1, 0), 60));
        assert!(!within_cooldown(last, at(8, 0, 15), 10));
    }

    #[test]
    fn fr_007_scan_before_last_recorded_instant_counts_as_cooldown() {
        assert!(within_cooldown(Some(at(8, 0, 0)), at(7, 0, 0), 60));
    }

    #[test]
    fn fr_007_auto_closes_todays_session_or_opens_one() {
        let open = session(day(10));
        assert_eq!(
            decide(KioskMode::Auto, Some(open), day(10)),
            ModeAction::CheckOut(open)
        );
        assert_eq!(
            decide(KioskMode::Auto, None, day(10)),
            ModeAction::CheckIn { mark_missed: None }
        );
    }

    #[test]
    fn fr_007_auto_marks_stale_session_missed_instead_of_closing_it() {
        let stale = session(day(9));
        assert_eq!(
            decide(KioskMode::Auto, Some(stale), day(10)),
            ModeAction::CheckIn {
                mark_missed: Some(stale)
            }
        );
    }

    #[test]
    fn fr_007_check_in_marks_any_open_session_missed() {
        for date in [day(9), day(10)] {
            let open = session(date);
            assert_eq!(
                decide(KioskMode::CheckIn, Some(open), day(10)),
                ModeAction::CheckIn {
                    mark_missed: Some(open)
                }
            );
        }
        assert_eq!(
            decide(KioskMode::CheckIn, None, day(10)),
            ModeAction::CheckIn { mark_missed: None }
        );
    }

    #[test]
    fn fr_007_check_out_needs_an_open_session_from_today() {
        let open = session(day(10));
        assert_eq!(
            decide(KioskMode::CheckOut, Some(open), day(10)),
            ModeAction::CheckOut(open)
        );
        assert_eq!(
            decide(KioskMode::CheckOut, None, day(10)),
            ModeAction::RejectNoActiveCheckIn
        );
        assert_eq!(
            decide(KioskMode::CheckOut, Some(session(day(9))), day(10)),
            ModeAction::RejectNoActiveCheckIn
        );
    }
}
