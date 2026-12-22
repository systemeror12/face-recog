//! Day-boundary missed-checkout sweep and background scheduler tests against
//! a real PostgreSQL + `pgvector` server (BR-003, FR-002, FR-013, NFR-005).

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use chrono::{DateTime, NaiveDate, TimeDelta, TimeZone, Utc};
use common::TestDb;
use facerecog::attendance::{self, ScanOutcome, ScanRequest};
use facerecog::kiosks::KioskMode;
use facerecog::realtime::bus::Received;
use facerecog::realtime::{AttendanceChange, RealtimeBus, RealtimeEvent};
use facerecog::scheduler::missed_checkout::{AUDIT_ACTION, SWEEP_LOCK_KEY, sweep};
use facerecog::scheduler::runner::lock_run;
use facerecog::scheduler::{
    Job, JobContext, JobError, MissedCheckoutSweep, RunTrigger, Scheduler, for_server,
};
use futures_util::FutureExt;
use futures_util::future::BoxFuture;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const WAIT: Duration = Duration::from_secs(10);
/// Long enough for an unblocked sweep to finish on a test database.
const BLOCKED_FOR: Duration = Duration::from_millis(400);

struct Fixture {
    db: TestDb,
    bus: RealtimeBus,
    kiosk_id: Uuid,
}

impl Fixture {
    async fn new() -> Self {
        let db = TestDb::migrated().await;
        let kiosk_id =
            sqlx::query_scalar("INSERT INTO kiosks (name) VALUES ('Gate A') RETURNING id")
                .fetch_one(&db.pool)
                .await
                .unwrap();
        Self {
            db,
            bus: RealtimeBus::new(),
            kiosk_id,
        }
    }

    fn pool(&self) -> &PgPool {
        &self.db.pool
    }

    async fn person(&self, given: &str) -> Uuid {
        sqlx::query_scalar(
            "INSERT INTO people (person_type, academic_level, given_name, family_name)
             VALUES ('student', 'jhs', $1, 'Santos') RETURNING id",
        )
        .bind(given)
        .fetch_one(self.pool())
        .await
        .unwrap()
    }

    fn request(&self, person_id: Uuid, scanned_at: DateTime<Utc>) -> ScanRequest {
        ScanRequest {
            person_id,
            kiosk_id: self.kiosk_id,
            mode: KioskMode::Auto,
            scanned_at,
        }
    }

    /// Records an `Auto` scan and returns the record it opened or closed.
    async fn scan(&self, person_id: Uuid, scanned_at: DateTime<Utc>) -> Uuid {
        let request = self.request(person_id, scanned_at);
        let outcome = attendance::record_scan(self.pool(), &self.bus, request)
            .await
            .unwrap();
        outcome.session().expect("scan was recorded").record_id
    }

    /// Opens a session for a new `Person` and returns the record.
    async fn open(&self, given: &str, time_in: DateTime<Utc>) -> Uuid {
        let person_id = self.person(given).await;
        self.scan(person_id, time_in).await
    }

    async fn sweep(&self, now: DateTime<Utc>) -> Vec<Uuid> {
        sweep(self.pool(), now, RunTrigger::DayBoundary)
            .await
            .unwrap()
    }

    fn scheduler(&self) -> Scheduler {
        Scheduler::new(self.pool().clone(), self.bus.clone())
    }

    async fn set_day_boundary(&self, timezone: &str, rollover: &str) {
        sqlx::query(
            "UPDATE institution_profile
             SET school_timezone = $1, day_rollover_time = $2::time WHERE id = 1",
        )
        .bind(timezone)
        .bind(rollover)
        .execute(self.pool())
        .await
        .unwrap();
    }

    async fn row(&self, id: Uuid) -> Row {
        rows(self.pool())
            .await
            .into_iter()
            .find(|row| row.id == id)
            .expect("record still exists")
    }

    async fn statuses(&self, ids: &[Uuid]) -> Vec<String> {
        let mut statuses = Vec::new();
        for id in ids {
            statuses.push(self.row(*id).await.status);
        }
        statuses
    }
}

/// `Asia/Manila` (UTC+8, no daylight saving) local time on 2026-03-`day`.
fn manila(day: u32, hour: u32, minute: u32, second: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 3, day, hour, minute, second)
        .unwrap()
        - TimeDelta::hours(8)
}

fn march(day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 3, day).unwrap()
}

#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
struct Row {
    id: Uuid,
    person_id: Uuid,
    attendance_date: NaiveDate,
    time_in: DateTime<Utc>,
    time_out: Option<DateTime<Utc>>,
    status: String,
    check_out_method: Option<String>,
    check_out_kiosk_id: Option<Uuid>,
    updated_at: DateTime<Utc>,
}

async fn rows(pool: &PgPool) -> Vec<Row> {
    sqlx::query_as(
        "SELECT id, person_id, attendance_date, time_in, time_out, status, check_out_method,
                check_out_kiosk_id, updated_at
         FROM attendance_records ORDER BY time_in, id",
    )
    .fetch_all(pool)
    .await
    .unwrap()
}

#[derive(Debug, PartialEq, sqlx::FromRow)]
struct Summary {
    actor_type: String,
    actor_operator_id: Option<Uuid>,
    entity_type: String,
    entity_id: Option<String>,
    reason: String,
    before_state: Option<Value>,
    after_state: Option<Value>,
}

/// The complete expected sweep summary, so any added field fails the test.
fn summary(trigger: RunTrigger, count: usize) -> Summary {
    Summary {
        actor_type: "system".to_owned(),
        actor_operator_id: None,
        entity_type: "attendance_record".to_owned(),
        entity_id: None,
        reason: trigger.audit_reason().to_owned(),
        before_state: None,
        after_state: Some(json!({ "missed_checkout_count": count })),
    }
}

/// Every sweep summary in the `Audit Log`, oldest first.
async fn summaries(pool: &PgPool) -> Vec<Summary> {
    sqlx::query_as(
        "SELECT actor_type, actor_operator_id, entity_type, entity_id, reason,
                before_state, after_state
         FROM audit_log WHERE action = $1 ORDER BY id",
    )
    .bind(AUDIT_ACTION)
    .fetch_all(pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn br_003_fr_013_sweep_marks_every_prior_day_open_record_and_nothing_else() {
    let f = Fixture::new().await;
    let stale = [
        f.open("Ana", manila(8, 7, 0, 0)).await,
        f.open("Ben", manila(10, 7, 5, 0)).await,
        f.open("Cara", manila(10, 13, 0, 0)).await,
    ];
    let leaver = f.person("Dino").await;
    let closed = f.scan(leaver, manila(10, 7, 0, 0)).await;
    assert_eq!(f.scan(leaver, manila(10, 16, 0, 0)).await, closed);
    let voided = f.open("Elsa", manila(10, 8, 0, 0)).await;
    sqlx::query("UPDATE attendance_records SET status = 'voided' WHERE id = $1")
        .bind(voided)
        .execute(f.pool())
        .await
        .unwrap();
    let today = f.open("Fe", manila(11, 4, 10, 0)).await;
    let before = rows(f.pool()).await;

    let mut marked = f.sweep(manila(11, 4, 30, 0)).await;

    marked.sort();
    let mut expected = stale.to_vec();
    expected.sort();
    assert_eq!(marked, expected);
    let after = rows(f.pool()).await;
    assert_eq!(after.len(), before.len(), "no row is added or removed");
    for (old, new) in before.iter().zip(&after) {
        if stale.contains(&old.id) {
            // Only the status (and its updated_at) changes. No check-out
            // time, method, or Kiosk is made up.
            assert_eq!(
                *new,
                Row {
                    status: "missed_checkout".to_owned(),
                    updated_at: new.updated_at,
                    ..old.clone()
                }
            );
            assert_eq!(new.time_out, None);
        } else {
            assert_eq!(new, old);
        }
    }
    assert_eq!(
        f.statuses(&[closed, voided, today]).await,
        ["closed", "voided", "open"]
    );

    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_013_fr_002_scans_at_00_30_finalize_at_the_04_00_boundary() {
    let f = Fixture::new().await;
    let evening = f.open("Ana", manila(10, 22, 0, 0)).await;
    let after_midnight = f.open("Ben", manila(11, 0, 30, 0)).await;
    let last_minute = f.open("Cara", manila(11, 3, 59, 59)).await;
    let late = [evening, after_midnight, last_minute];
    for id in late {
        assert_eq!(f.row(id).await.attendance_date, march(10));
    }

    // The operational day that started before midnight is still running.
    for now in [manila(11, 0, 30, 0), manila(11, 3, 59, 59)] {
        assert!(f.sweep(now).await.is_empty(), "nothing is due at {now}");
    }
    assert_eq!(f.statuses(&late).await, ["open"; 3]);

    // It ends at 04:00 sharp. A 04:00 check-in belongs to the new day.
    let new_day = f.open("Dino", manila(11, 4, 0, 0)).await;
    assert_eq!(f.sweep(manila(11, 4, 0, 0)).await.len(), 3);
    assert_eq!(f.statuses(&late).await, ["missed_checkout"; 3]);
    assert_eq!(f.statuses(&[new_day]).await, ["open"]);

    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_002_fr_013_sweep_follows_institution_profile_timezone_and_rollover() {
    let f = Fixture::new().await;
    f.set_day_boundary("America/New_York", "02:30").await;
    // 22:00 on 2026-03-10 in New York (UTC-4 since 2026-03-08).
    let record = f
        .open("Ana", Utc.with_ymd_and_hms(2026, 3, 11, 2, 0, 0).unwrap())
        .await;

    let before = Utc.with_ymd_and_hms(2026, 3, 11, 6, 29, 59).unwrap();
    assert!(f.sweep(before).await.is_empty());
    let boundary = Utc.with_ymd_and_hms(2026, 3, 11, 6, 30, 0).unwrap();
    assert_eq!(f.sweep(boundary).await, [record]);

    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_013_nfr_005_repeat_sweep_changes_zero_rows_and_summaries_hold_only_counts() {
    let f = Fixture::new().await;
    f.open("Ana", manila(10, 7, 0, 0)).await;
    f.open("Ben", manila(10, 7, 5, 0)).await;

    assert_eq!(f.sweep(manila(11, 4, 0, 0)).await.len(), 2);
    let swept = rows(f.pool()).await;
    assert!(f.sweep(manila(11, 4, 0, 0)).await.is_empty());
    assert!(f.sweep(manila(11, 9, 0, 0)).await.is_empty());

    // Equal updated_at values prove the rows were not written again.
    assert_eq!(rows(f.pool()).await, swept);
    // One summary per completed run, with no id, name, or other value.
    assert_eq!(
        summaries(f.pool()).await,
        [2, 0, 0].map(|count| summary(RunTrigger::DayBoundary, count))
    );

    f.db.cleanup().await;
}

#[tokio::test]
async fn nfr_005_fr_013_failed_summary_rolls_the_whole_sweep_back() {
    let f = Fixture::new().await;
    let record = f.open("Ana", manila(10, 7, 0, 0)).await;
    sqlx::raw_sql("ALTER TABLE audit_log ADD CONSTRAINT refuse_all CHECK (false) NOT VALID")
        .execute(f.pool())
        .await
        .unwrap();

    let now = manila(11, 4, 0, 0);
    assert!(sweep(f.pool(), now, RunTrigger::Startup).await.is_err());
    assert_eq!(f.statuses(&[record]).await, ["open"]);

    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_013_concurrent_sweeps_serialize_on_the_advisory_lock() {
    let f = Fixture::new().await;
    for given in ["Ana", "Ben", "Cara"] {
        f.open(given, manila(10, 7, 0, 0)).await;
    }
    let now = manila(11, 4, 0, 0);

    // Another run holds the sweep lock, so this one waits and changes nothing.
    let mut other_run = f.pool().begin().await.unwrap();
    lock_run(&mut other_run, SWEEP_LOCK_KEY).await.unwrap();
    let pool = f.pool().clone();
    let mut waiting =
        tokio::spawn(async move { sweep(&pool, now, RunTrigger::DayBoundary).await.unwrap() });
    assert!(
        tokio::time::timeout(BLOCKED_FOR, &mut waiting)
            .await
            .is_err()
    );
    assert!(summaries(f.pool()).await.is_empty());
    other_run.rollback().await.unwrap();
    let marked = tokio::time::timeout(WAIT, waiting).await.unwrap().unwrap();
    assert_eq!(marked.len(), 3);

    // Overlapping runs split nothing and double-count nothing.
    for given in ["Dino", "Elsa"] {
        f.open(given, manila(11, 7, 0, 0)).await;
    }
    let next = manila(12, 4, 0, 0);
    let (a, b, c) = tokio::join!(f.sweep(next), f.sweep(next), f.sweep(next));
    let mut counts = [a.len(), b.len(), c.len()];
    counts.sort();
    assert_eq!(counts, [0, 0, 2]);

    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_013_sweep_waits_for_a_scan_in_progress_and_keeps_its_result() {
    let f = Fixture::new().await;
    let person_id = f.person("Ana").await;
    let stale = f.scan(person_id, manila(10, 7, 0, 0)).await;
    let untouched = f.open("Ben", manila(10, 7, 0, 0)).await;

    // A 04:00 arrival has finalized the stale session itself, uncommitted.
    let now = manila(11, 4, 0, 0);
    let mut scan = f.pool().begin().await.unwrap();
    let outcome = attendance::record_scan_in(&mut scan, &f.request(person_id, now))
        .await
        .unwrap();
    let ScanOutcome::CheckedIn { session, .. } = outcome else {
        panic!("expected a check-in, got {outcome:?}");
    };

    let pool = f.pool().clone();
    let mut sweeping =
        tokio::spawn(async move { sweep(&pool, now, RunTrigger::DayBoundary).await.unwrap() });
    assert!(
        tokio::time::timeout(BLOCKED_FOR, &mut sweeping)
            .await
            .is_err()
    );
    scan.commit().await.unwrap();

    let marked = tokio::time::timeout(WAIT, sweeping).await.unwrap().unwrap();
    assert_eq!(marked, [untouched]);
    assert_eq!(
        f.statuses(&[stale, session.record_id]).await,
        ["missed_checkout", "open"]
    );

    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_013_scan_arriving_during_the_sweep_waits_and_opens_a_new_session() {
    let f = Fixture::new().await;
    let person_id = f.person("Ana").await;
    let stale = f.scan(person_id, manila(10, 7, 0, 0)).await;
    let now = manila(11, 4, 0, 0);

    // Stall the sweep on its summary, after it marked the record.
    let mut stall = f.pool().begin().await.unwrap();
    sqlx::raw_sql("LOCK TABLE audit_log IN SHARE MODE")
        .execute(&mut *stall)
        .await
        .unwrap();
    let pool = f.pool().clone();
    let mut sweeping =
        tokio::spawn(async move { sweep(&pool, now, RunTrigger::DayBoundary).await.unwrap() });
    assert!(
        tokio::time::timeout(BLOCKED_FOR, &mut sweeping)
            .await
            .is_err()
    );
    let (pool, bus, request) = (f.pool().clone(), f.bus.clone(), f.request(person_id, now));
    let mut scanning =
        tokio::spawn(async move { attendance::record_scan(&pool, &bus, request).await });
    assert!(
        tokio::time::timeout(BLOCKED_FOR, &mut scanning)
            .await
            .is_err()
    );
    stall.rollback().await.unwrap();

    let marked = tokio::time::timeout(WAIT, sweeping).await.unwrap().unwrap();
    assert_eq!(marked, [stale]);
    // The scan sees the sweep's result, so it has nothing left to finalize.
    let outcome = tokio::time::timeout(WAIT, scanning).await.unwrap().unwrap();
    let Ok(ScanOutcome::CheckedIn {
        session,
        guard_notice: None,
    }) = outcome
    else {
        panic!("expected a plain check-in, got {outcome:?}");
    };
    assert_eq!(
        f.statuses(&[stale, session.record_id]).await,
        ["missed_checkout", "open"]
    );

    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_013_startup_catch_up_after_downtime_then_one_run_per_operational_day() {
    let f = Fixture::new().await;
    let friday = f.open("Ana", manila(6, 7, 0, 0)).await;
    let monday = f.open("Ben", manila(9, 22, 0, 0)).await;
    let mut scheduler = f.scheduler().with_job(MissedCheckoutSweep);

    // The server was off at 04:00 and starts at 06:15.
    let day = scheduler.run_due(manila(10, 6, 15, 0)).await.unwrap();
    assert_eq!(day.date, march(10));
    assert_eq!(f.statuses(&[friday, monday]).await, ["missed_checkout"; 2]);
    let mut expected = vec![summary(RunTrigger::Startup, 2)];
    assert_eq!(summaries(f.pool()).await, expected);

    // Later checks on the same operational day run nothing.
    let today = f.open("Cara", manila(10, 7, 0, 0)).await;
    scheduler.run_due(manila(10, 6, 16, 0)).await.unwrap();
    scheduler.run_due(manila(11, 3, 59, 59)).await.unwrap();
    assert_eq!(summaries(f.pool()).await, expected);

    // The next boundary does.
    scheduler.run_due(manila(11, 4, 0, 0)).await.unwrap();
    assert_eq!(f.statuses(&[today]).await, ["missed_checkout"]);
    expected.push(summary(RunTrigger::DayBoundary, 1));
    assert_eq!(summaries(f.pool()).await, expected);

    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_002_fr_013_running_scheduler_follows_a_later_rollover_time() {
    let f = Fixture::new().await;
    let mut scheduler = f.scheduler().with_job(MissedCheckoutSweep);
    scheduler.run_due(manila(11, 5, 0, 0)).await.unwrap();

    // The Admin moves the rollover to 06:00, so 05:30 is the day before again.
    f.set_day_boundary("Asia/Manila", "06:00").await;
    let record = f.open("Ana", manila(11, 5, 30, 0)).await;
    assert_eq!(f.row(record).await.attendance_date, march(10));
    scheduler.run_due(manila(11, 5, 31, 0)).await.unwrap();
    assert_eq!(f.statuses(&[record]).await, ["open"]);

    scheduler.run_due(manila(11, 6, 0, 0)).await.unwrap();
    assert_eq!(f.statuses(&[record]).await, ["missed_checkout"]);

    f.db.cleanup().await;
}

/// Fails on its first run, panics on its second, then succeeds.
struct Flaky(Arc<AtomicUsize>);

impl Job for Flaky {
    fn name(&self) -> &'static str {
        "flaky"
    }

    fn run<'a>(&'a self, _: &'a JobContext) -> BoxFuture<'a, Result<(), JobError>> {
        async move {
            match self.0.fetch_add(1, Ordering::SeqCst) {
                0 => Err("first run fails".into()),
                1 => panic!("second run panics"),
                _ => Ok(()),
            }
        }
        .boxed()
    }
}

#[tokio::test]
async fn fr_013_failed_job_is_retried_without_stopping_or_repeating_other_jobs() {
    let f = Fixture::new().await;
    let record = f.open("Ana", manila(10, 7, 0, 0)).await;
    let runs = Arc::new(AtomicUsize::new(0));
    let mut scheduler = f
        .scheduler()
        .with_job(Flaky(runs.clone()))
        .with_job(MissedCheckoutSweep);

    for minute in 0..5 {
        scheduler.run_due(manila(11, 6, minute, 0)).await.unwrap();
        assert_eq!(f.statuses(&[record]).await, ["missed_checkout"]);
    }

    assert_eq!(runs.load(Ordering::SeqCst), 3);
    assert_eq!(summaries(f.pool()).await, [summary(RunTrigger::Startup, 1)]);

    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_013_server_scheduler_catches_up_in_the_background_and_shuts_down() {
    let f = Fixture::new().await;
    let record = f.open("Ana", Utc::now() - TimeDelta::days(3)).await;
    let state = facerecog::AppState::new(f.pool().clone());

    // Another run holds the sweep lock, so the catch-up is still in progress
    // when shutdown starts.
    let mut other_run = f.pool().begin().await.unwrap();
    lock_run(&mut other_run, SWEEP_LOCK_KEY).await.unwrap();
    let handle = for_server(&state).spawn();
    tokio::time::timeout(WAIT, async {
        let waiting = "SELECT EXISTS (SELECT 1 FROM pg_locks
                        WHERE locktype = 'advisory' AND NOT granted
                          AND database = (SELECT oid FROM pg_database
                                          WHERE datname = current_database()))";
        while !sqlx::query_scalar::<_, bool>(waiting)
            .fetch_one(f.pool())
            .await
            .unwrap()
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the catch-up run starts by itself");
    let mut stopping = tokio::spawn(handle.shutdown());
    assert!(
        tokio::time::timeout(BLOCKED_FOR, &mut stopping)
            .await
            .is_err(),
        "shutdown waits for the run in progress"
    );
    other_run.rollback().await.unwrap();

    tokio::time::timeout(WAIT, stopping).await.unwrap().unwrap();
    assert_eq!(f.statuses(&[record]).await, ["missed_checkout"]);
    assert_eq!(summaries(f.pool()).await, [summary(RunTrigger::Startup, 1)]);

    // An idle scheduler stops at once instead of finishing its sleep.
    let idle = for_server(&state).spawn();
    tokio::time::timeout(WAIT, async {
        while summaries(f.pool()).await.len() < 2 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        idle.shutdown().await;
    })
    .await
    .expect("shutdown interrupts the wait");

    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_013_fr_008_sweep_sends_missed_checkout_events_to_open_dashboards() {
    let f = Fixture::new().await;
    let mut stale = vec![
        f.open("Ana", manila(10, 7, 0, 0)).await,
        f.open("Ben", manila(10, 7, 5, 0)).await,
    ];
    let mut dashboard = f.bus.subscribe();

    let mut scheduler = f.scheduler().with_job(MissedCheckoutSweep);
    scheduler.run_due(manila(11, 4, 0, 0)).await.unwrap();

    let mut seen = Vec::new();
    for _ in &stale {
        let received = tokio::time::timeout(WAIT, dashboard.recv()).await.unwrap();
        let Received::Event(published) = received else {
            panic!("expected an event, got {received:?}");
        };
        let RealtimeEvent::AttendanceUpdated(update) = &published.envelope.event else {
            panic!("expected attendance_updated, got {published:?}");
        };
        assert_eq!(update.change, AttendanceChange::MissedCheckout);
        assert_eq!(update.record.status, "missed_checkout");
        assert_eq!(update.record.time_out, None);
        seen.push(update.record.id);
    }
    seen.sort();
    stale.sort();
    assert_eq!(seen, stale);

    f.db.cleanup().await;
}
