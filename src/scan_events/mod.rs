//! Snapshot-free `Scan Events` with 5-second deduplication (`FR-005`,
//! `NFR-004`, `FR-2 D4`, `D7`).
//!
//! A `Scan Event` is a non-attendance `Kiosk` security and diagnostic entry:
//! `spoof_detected`, `unknown_face`, or `inactive_person`. Each row holds
//! only the event type, the `Kiosk` ID, a timestamp, and model scores. No
//! camera frame, crop, embedding, or `Person` ID is ever stored (v1 has no
//! snapshot capture at all, `FR-2 D7`).
//!
//! - [`record`]: [`ScanEventLog`] writes one event in its own transaction,
//!   suppressing repeats inside [`SCAN_EVENT_DEDUP_WINDOW`].
//!
//! The verification pipeline ([`crate::recognition::verify`]) is the main
//! writer.

pub mod record;

pub use record::{
    NewScanEvent, RecordOutcome, SCAN_EVENT_DEDUP_WINDOW, ScanEvent, ScanEventError, ScanEventKind,
    ScanEventLog, ScanEventType,
};
