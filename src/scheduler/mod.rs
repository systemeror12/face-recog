//! Background jobs tied to the school day boundary (FR-013, NFR-005,
//! NFR-006).
//!
//! - [`runner`]: the [`Scheduler`] that runs every registered [`Job`] once at
//!   server startup and once per operational day.
//! - [`missed_checkout`]: the day-boundary sweep that marks `Attendance
//!   Records` left open on an earlier operational day `missed_checkout`.
//! - [`purge_visitor_biometrics`]: the retention purge of opt-in `Visitor`
//!   embeddings and enrollment photo files (NFR-006).
//! - [`purge_scan_events`]: the retention purge of `Scan Events` (NFR-006).
//!
//! No job deletes `Attendance Records` or `Audit Log` rows (NFR-006, FR-5 D1).
//!
//! To add a job, implement [`Job`] in its own file here and register it in
//! [`for_server`].

pub mod missed_checkout;
pub mod purge_scan_events;
pub mod purge_visitor_biometrics;
pub mod runner;

use std::path::PathBuf;

pub use missed_checkout::MissedCheckoutSweep;
pub use purge_scan_events::PurgeScanEvents;
pub use purge_visitor_biometrics::PurgeVisitorBiometrics;
pub use runner::{Job, JobContext, JobError, RunTrigger, Scheduler, SchedulerHandle};

use crate::app::AppState;
use crate::config::EnvSource;

/// Media volume directory when `MEDIA_DIR` is unset. Relative paths resolve
/// against the working directory.
pub const DEFAULT_MEDIA_DIR: &str = "media";

/// The scheduler `facerecog serve` runs, with every production job. Jobs run
/// one after another in this order.
pub fn for_server(state: &AppState) -> Scheduler {
    let env = EnvSource::load();
    Scheduler::new(state.pool.clone(), state.realtime.clone())
        .with_job(MissedCheckoutSweep)
        .with_job(PurgeVisitorBiometrics::new(media_dir_from_lookup(|key| {
            env.get(key)
        })))
        .with_job(PurgeScanEvents)
}

/// Reads `MEDIA_DIR`, else [`DEFAULT_MEDIA_DIR`].
fn media_dir_from_lookup(lookup: impl Fn(&str) -> Option<String>) -> PathBuf {
    lookup("MEDIA_DIR")
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| DEFAULT_MEDIA_DIR.to_owned())
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nfr_006_media_dir_reads_the_environment_and_falls_back_to_the_default() {
        let dir = |value: Option<&str>| {
            media_dir_from_lookup(|key| {
                assert_eq!(key, "MEDIA_DIR");
                value.map(str::to_owned)
            })
        };
        assert_eq!(dir(Some(" /srv/media ")), PathBuf::from("/srv/media"));
        for unset in [None, Some(""), Some("  ")] {
            assert_eq!(dir(unset), PathBuf::from(DEFAULT_MEDIA_DIR));
        }
    }
}
