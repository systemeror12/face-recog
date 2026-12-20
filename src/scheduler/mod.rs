//! Background jobs tied to the school day boundary (FR-013, NFR-005).
//!
//! - [`runner`]: the [`Scheduler`] that runs every registered [`Job`] once at
//!   server startup and once per operational day.
//! - [`missed_checkout`]: the day-boundary sweep that marks `Attendance
//!   Records` left open on an earlier operational day `missed_checkout`.
//!
//! To add a job, implement [`Job`] in its own file here and register it in
//! [`for_server`].

pub mod missed_checkout;
pub mod runner;

pub use missed_checkout::MissedCheckoutSweep;
pub use runner::{Job, JobContext, JobError, RunTrigger, Scheduler, SchedulerHandle};

use crate::app::AppState;

/// The scheduler `facerecog serve` runs, with every production job. Jobs run
/// one after another in this order.
pub fn for_server(state: &AppState) -> Scheduler {
    Scheduler::new(state.pool.clone(), state.realtime.clone()).with_job(MissedCheckoutSweep)
}
