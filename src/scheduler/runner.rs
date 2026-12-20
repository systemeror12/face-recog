//! Runs registered jobs at server startup and at every day boundary (FR-013).
//!
//! The day boundary is the `Institution Profile` rollover time in the school
//! time zone. The runner does not sleep until a precomputed instant. It
//! re-reads the operational day at least every [`POLL_INTERVAL`] and runs each
//! job that has not finished for that day. So it also follows an `Admin`
//! changing the rollover time or time zone, a computer that slept through the
//! boundary, and clock changes. A job that fails is tried again at the next
//! poll.
//!
//! What has run is kept only in memory. The first run after a server start is
//! therefore the catch-up run, and every [`Job`] must be idempotent.

use std::panic::AssertUnwindSafe;
use std::time::Duration;

use chrono::{DateTime, NaiveDate, Utc};
use futures_util::FutureExt;
use futures_util::future::BoxFuture;
use sqlx::{PgPool, Postgres, Transaction};
use tokio::sync::watch;
use tokio::task::JoinHandle;

use crate::realtime::{OperationalDay, RealtimeBus};

/// Longest wait between two checks of the operational day.
pub const POLL_INTERVAL: Duration = Duration::from_secs(60);

/// Why a job is running.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunTrigger {
    /// Catch-up after a server start.
    Startup,
    /// A new operational day began while the server was running.
    DayBoundary,
}

impl RunTrigger {
    /// `Audit Log` reason for a run's summary entry.
    pub const fn audit_reason(self) -> &'static str {
        match self {
            Self::Startup => "Catch-up run after server startup",
            Self::DayBoundary => "Scheduled run at the day boundary",
        }
    }
}

/// What a [`Job`] gets to work with.
#[derive(Debug, Clone)]
pub struct JobContext {
    pub pool: PgPool,
    pub realtime: RealtimeBus,
    /// When this run started. Jobs derive days and cutoffs from it instead of
    /// reading the clock again.
    pub now: DateTime<Utc>,
    pub trigger: RunTrigger,
}

/// Any error a job stops on. The runner logs it and tries again.
pub type JobError = Box<dyn std::error::Error + Send + Sync>;

/// A daily background job.
///
/// Runs must be idempotent: the runner starts each job at least once per
/// operational day and after every server start, and two servers on one
/// database may overlap. Take [`lock_run`] with a key of the job's own, and
/// append one PII-free `Audit Log` summary per completed run (NFR-005).
pub trait Job: Send + Sync + 'static {
    /// Name for server logs.
    fn name(&self) -> &'static str;

    fn run<'a>(&'a self, ctx: &'a JobContext) -> BoxFuture<'a, Result<(), JobError>>;
}

/// Waits for the job-wide advisory lock `key` and holds it until `tx` ends,
/// so concurrent runs of one job go one after another.
pub async fn lock_run(tx: &mut Transaction<'_, Postgres>, key: i64) -> Result<(), sqlx::Error> {
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(key)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

struct Registered {
    job: Box<dyn Job>,
    /// Operational day of the last successful run.
    completed: Option<NaiveDate>,
}

/// Runs registered jobs in order. Build it, add jobs, then [`spawn`] it.
///
/// [`spawn`]: Scheduler::spawn
pub struct Scheduler {
    pool: PgPool,
    realtime: RealtimeBus,
    jobs: Vec<Registered>,
}

impl Scheduler {
    pub fn new(pool: PgPool, realtime: RealtimeBus) -> Self {
        Self {
            pool,
            realtime,
            jobs: Vec::new(),
        }
    }

    pub fn with_job(mut self, job: impl Job) -> Self {
        self.jobs.push(Registered {
            job: Box::new(job),
            completed: None,
        });
        self
    }

    /// Runs every job not yet finished for the operational day containing
    /// `now`, and returns that day. Job failures are logged, not returned.
    /// The only error is failing to read the operational day.
    pub async fn run_due(&mut self, now: DateTime<Utc>) -> Result<OperationalDay, sqlx::Error> {
        let day = {
            let mut conn = self.pool.acquire().await?;
            OperationalDay::at(&mut conn, now).await?
        };
        for entry in &mut self.jobs {
            if entry.completed == Some(day.date) {
                continue;
            }
            let ctx = JobContext {
                pool: self.pool.clone(),
                realtime: self.realtime.clone(),
                now,
                trigger: match entry.completed {
                    None => RunTrigger::Startup,
                    Some(_) => RunTrigger::DayBoundary,
                },
            };
            let job = entry.job.name();
            // A panicking job must not silently end every later nightly run.
            match AssertUnwindSafe(entry.job.run(&ctx)).catch_unwind().await {
                Ok(Ok(())) => entry.completed = Some(day.date),
                Ok(Err(err)) => {
                    tracing::error!(job, %err, "scheduled job failed; it will be retried");
                }
                Err(_) => tracing::error!(job, "scheduled job panicked; it will be retried"),
            }
        }
        Ok(day)
    }

    /// Starts the background task. Its first pass, the startup catch-up,
    /// begins right away.
    pub fn spawn(mut self) -> SchedulerHandle {
        let (stop, mut stopped) = watch::channel(false);
        let task = tokio::spawn(async move {
            while !*stopped.borrow() {
                let wait = match self.run_due(Utc::now()).await {
                    Ok(day) => next_check_in(Utc::now(), day.ends_at),
                    Err(err) => {
                        tracing::error!(%err, "could not read the operational day; will retry");
                        POLL_INTERVAL
                    }
                };
                tokio::select! {
                    () = tokio::time::sleep(wait) => {}
                    // An error means the handle is gone, so nothing can stop
                    // this task later. End it now.
                    _ = stopped.changed() => break,
                }
            }
        });
        SchedulerHandle { stop, task }
    }
}

/// Time until the next check: the day boundary or [`POLL_INTERVAL`],
/// whichever comes first.
fn next_check_in(now: DateTime<Utc>, day_ends_at: DateTime<Utc>) -> Duration {
    (day_ends_at - now)
        .to_std()
        .unwrap_or_default()
        // The boundary may already have passed while jobs ran. Never spin.
        .clamp(Duration::from_millis(10), POLL_INTERVAL)
}

/// A running [`Scheduler`]. Dropping it also stops the task.
#[derive(Debug)]
pub struct SchedulerHandle {
    stop: watch::Sender<bool>,
    task: JoinHandle<()>,
}

impl SchedulerHandle {
    /// Stops the scheduler and waits for the pass in progress, if any, to
    /// finish. Call it before closing the pool.
    pub async fn shutdown(self) {
        self.stop.send_replace(true);
        if let Err(err) = self.task.await {
            tracing::error!(%err, "scheduler task failed");
        }
    }
}

#[cfg(test)]
mod tests {
    use chrono::TimeDelta;

    use super::*;

    #[test]
    fn fr_013_next_check_lands_on_the_boundary_and_never_waits_past_the_poll_interval() {
        let boundary = Utc::now();
        let wait = |before: TimeDelta| next_check_in(boundary - before, boundary);

        assert_eq!(wait(TimeDelta::hours(10)), POLL_INTERVAL);
        assert_eq!(wait(TimeDelta::seconds(12)), Duration::from_secs(12));
        // At or past the boundary it checks again almost at once.
        assert_eq!(wait(TimeDelta::zero()), Duration::from_millis(10));
        assert_eq!(wait(TimeDelta::seconds(-5)), Duration::from_millis(10));
    }
}
