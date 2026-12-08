//! Operational day for `Attendance Records` (FR-007, FR-013).
//!
//! An `Attendance Record` belongs to the operational day of its check-in
//! scan, not the calendar date. The day runs from the `Institution Profile`
//! rollover time (default `04:00`) in the school time zone (default
//! `Asia/Manila`) to the same time the next day. With the defaults, a scan
//! at `00:30` local time belongs to the operational day that started the
//! previous morning, and a scan at `04:00` starts the new one.
//!
//! The calculation lives in one place, [`OperationalDay::at`] from the live
//! dashboard module, so the recording service, the dashboard snapshot, and
//! the headcount always agree on which day a scan belongs to. This module
//! re-exports it rather than keeping a second copy.

pub use crate::realtime::OperationalDay;
