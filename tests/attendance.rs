//! `Attendance Record` recording service tests against a real PostgreSQL +
//! `pgvector` server (FR-007, FR-008).

mod common;

use std::time::Duration;

use chrono::{DateTime, NaiveDate, TimeDelta, TimeZone, Utc};
use common::TestDb;
use facerecog::attendance::{
    self, AttendanceError, COOLDOWN_MESSAGE, GuardNotice, NO_ACTIVE_CHECK_IN_MESSAGE, ScanOutcome,
    ScanRequest,
};
use facerecog::kiosks::KioskMode;
use facerecog::realtime::bus::{Received, Subscription};
use facerecog::realtime::{AttendanceChange, RealtimeBus, RealtimeEvent};
use sqlx::PgPool;
use uuid::Uuid;

const WAIT: Duration = Duration::from_secs(5);

struct Fixture {
    db: TestDb,
    bus: RealtimeBus,
    gate_a: Uuid,
    gate_b: Uuid,
}

impl Fixture {
    async fn new() -> Self {
        let db = TestDb::migrated().await;
        let gate_a = insert_kiosk(&db.pool, "Gate A").await;
        let gate_b = insert_kiosk(&db.pool, "Gate B").await;
        Self {
            db,
            bus: RealtimeBus::new(),
            gate_a,
            gate_b,
        }
    }

    fn pool(&self) -> &PgPool {
        &self.db.pool
    }

    async fn scan(
        &self,
        person_id: Uuid,
        kiosk_id: Uuid,
        mode: KioskMode,
        scanned_at: DateTime<Utc>,
    ) -> ScanOutcome {
        attendance::record_scan(
            self.pool(),
            &self.bus,
            ScanRequest {
                person_id,
                kiosk_id,
                mode,
                scanned_at,
            },
        )
        .await
        .expect("scan records without a database error")
    }
}

async fn insert_kiosk(pool: &PgPool, name: &str) -> Uuid {
    sqlx::query_scalar("INSERT INTO kiosks (name) VALUES ($1) RETURNING id")
        .bind(name)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn insert_person(pool: &PgPool, given: &str) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO people (person_type, academic_level, given_name, family_name)
         VALUES ('student', 'jhs', $1, 'Santos') RETURNING id",
    )
    .bind(given)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// `Asia/Manila` (UTC+8, no daylight saving) local time on 2026-03-`day`.
fn manila(day: u32, hour: u32, minute: u32, second: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 3, day, hour, minute, second)
        .unwrap()
        .checked_sub_signed(TimeDelta::hours(8))
        .unwrap()
}

fn march(day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 3, day).unwrap()
}

#[derive(Debug, Clone, PartialEq, Eq, sqlx::FromRow)]
struct Row {
    id: Uuid,
    person_id: Uuid,
    attendance_date: NaiveDate,
    time_in: DateTime<Utc>,
    time_out: Option<DateTime<Utc>>,
    status: String,
    check_in_method: String,
    check_out_method: Option<String>,
    check_in_kiosk_id: Option<Uuid>,
    check_out_kiosk_id: Option<Uuid>,
    updated_at: DateTime<Utc>,
}

/// Every `Attendance Record`, oldest check-in first.
async fn rows(pool: &PgPool) -> Vec<Row> {
    sqlx::query_as(
        "SELECT id, person_id, attendance_date, time_in, time_out, status, check_in_method,
                check_out_method, check_in_kiosk_id, check_out_kiosk_id, updated_at
         FROM attendance_records ORDER BY time_in, id",
    )
    .fetch_all(pool)
    .await
    .unwrap()
}

async fn next_attendance_event(sub: &mut Subscription) -> (Uuid, AttendanceChange, String) {
    match tokio::time::timeout(WAIT, sub.recv()).await {
        Ok(Received::Event(published)) => match &published.envelope.event {
            RealtimeEvent::AttendanceUpdated(update) => (
                update.record.id,
                update.change,
                update.record.status.clone(),
            ),
            other => panic!("expected attendance_updated, got {other:?}"),
        },
        Ok(other) => panic!("expected an event, got {other:?}"),
        Err(_) => panic!("no realtime event within {WAIT:?}"),
    }
}

async fn assert_no_event(sub: &mut Subscription) {
    if let Ok(received) = tokio::time::timeout(Duration::from_millis(200), sub.recv()).await {
        panic!("expected no realtime event, got {received:?}");
    }
}

fn checked_in(outcome: &ScanOutcome) -> (Uuid, Option<GuardNotice>) {
    match outcome {
        ScanOutcome::CheckedIn {
            session,
            guard_notice,
        } => (session.record_id, *guard_notice),
        other => panic!("expected CheckedIn, got {other:?}"),
    }
}

fn checked_out(outcome: &ScanOutcome) -> Uuid {
    match outcome {
        ScanOutcome::CheckedOut { session } => session.record_id,
        other => panic!("expected CheckedOut, got {other:?}"),
    }
}

#[tokio::test]
async fn fr_007_concurrent_scans_across_kiosks_record_once_and_hit_cooldown() {
    let f = Fixture::new().await;
    let person = insert_person(f.pool(), "Ana").await;

    // Eight scans of one Person land at two Kiosks within one second.
    let race = |base: DateTime<Utc>| {
        let tasks: Vec<_> = (0..8)
            .map(|i| {
                let pool = f.pool().clone();
                let bus = f.bus.clone();
                let request = ScanRequest {
                    person_id: person,
                    kiosk_id: if i % 2 == 0 { f.gate_a } else { f.gate_b },
                    mode: KioskMode::Auto,
                    scanned_at: base + TimeDelta::milliseconds(i * 100),
                };
                tokio::spawn(async move { attendance::record_scan(&pool, &bus, request).await })
            })
            .collect();
        async move {
            let mut outcomes = Vec::new();
            for task in tasks {
                outcomes.push(task.await.unwrap().expect("no database error"));
            }
            outcomes
        }
    };

    let outcomes = race(manila(10, 7, 0, 0)).await;
    let recorded: Vec<_> = outcomes.iter().filter(|o| o.is_recorded()).collect();
    assert_eq!(recorded.len(), 1, "{outcomes:?}");
    checked_in(recorded[0]);
    for outcome in outcomes.iter().filter(|o| !o.is_recorded()) {
        assert!(
            matches!(outcome, ScanOutcome::Cooldown { .. }),
            "{outcome:?}"
        );
        assert_eq!(outcome.rejection_message(), Some(COOLDOWN_MESSAGE));
    }
    assert_eq!(rows(f.pool()).await.len(), 1);

    // The same race past the cooldown closes the session exactly once.
    let outcomes = race(manila(10, 12, 0, 0)).await;
    let recorded: Vec<_> = outcomes.iter().filter(|o| o.is_recorded()).collect();
    assert_eq!(recorded.len(), 1, "{outcomes:?}");
    checked_out(recorded[0]);
    let all = rows(f.pool()).await;
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].status, "closed");
    assert!(all[0].time_out.unwrap() >= manila(10, 12, 0, 0));
    assert!(all[0].time_out.unwrap() < manila(10, 12, 0, 1));

    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_007_scan_inside_cooldown_returns_already_recorded_with_zero_mutations() {
    let f = Fixture::new().await;
    let person = insert_person(f.pool(), "Ana").await;
    let check_in = manila(10, 7, 0, 0);

    checked_in(&f.scan(person, f.gate_a, KioskMode::Auto, check_in).await);
    let before = rows(f.pool()).await;

    // 20s later at another Kiosk, in every mode: ignored, nothing written.
    for (kiosk, mode) in [
        (f.gate_b, KioskMode::Auto),
        (f.gate_b, KioskMode::CheckIn),
        (f.gate_a, KioskMode::CheckOut),
    ] {
        let outcome = f
            .scan(person, kiosk, mode, check_in + TimeDelta::seconds(20))
            .await;
        assert_eq!(
            outcome,
            ScanOutcome::Cooldown {
                last_recorded_at: check_in,
                cooldown_seconds: 60,
            }
        );
        assert_eq!(
            outcome.rejection_message(),
            Some("Already recorded just now")
        );
    }
    let outcome = f
        .scan(
            person,
            f.gate_b,
            KioskMode::Auto,
            check_in + TimeDelta::seconds(59),
        )
        .await;
    assert!(matches!(outcome, ScanOutcome::Cooldown { .. }));
    assert_eq!(rows(f.pool()).await, before);

    // At exactly 60s the window has passed.
    let check_out = check_in + TimeDelta::seconds(60);
    checked_out(&f.scan(person, f.gate_b, KioskMode::Auto, check_out).await);

    // The window also runs from a check-out.
    let outcome = f
        .scan(
            person,
            f.gate_a,
            KioskMode::Auto,
            check_out + TimeDelta::seconds(5),
        )
        .await;
    assert_eq!(
        outcome,
        ScanOutcome::Cooldown {
            last_recorded_at: check_out,
            cooldown_seconds: 60,
        }
    );

    // The window follows the Institution Profile setting.
    sqlx::query("UPDATE institution_profile SET scan_cooldown_seconds = 10 WHERE id = 1")
        .execute(f.pool())
        .await
        .unwrap();
    checked_in(
        &f.scan(
            person,
            f.gate_a,
            KioskMode::Auto,
            check_out + TimeDelta::seconds(15),
        )
        .await,
    );

    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_007_auto_mode_records_multiple_sessions_on_one_day() {
    let f = Fixture::new().await;
    let person = insert_person(f.pool(), "Ana").await;

    let first = checked_in(
        &f.scan(person, f.gate_a, KioskMode::Auto, manila(10, 7, 0, 0))
            .await,
    )
    .0;
    assert_eq!(
        checked_out(
            &f.scan(person, f.gate_b, KioskMode::Auto, manila(10, 12, 0, 0))
                .await
        ),
        first
    );
    let first_closed = rows(f.pool()).await;

    let second = checked_in(
        &f.scan(person, f.gate_a, KioskMode::Auto, manila(10, 13, 0, 0))
            .await,
    )
    .0;
    assert_ne!(second, first);
    assert_eq!(
        checked_out(
            &f.scan(person, f.gate_a, KioskMode::Auto, manila(10, 17, 0, 0))
                .await
        ),
        second
    );

    let all = rows(f.pool()).await;
    assert_eq!(all.len(), 2);
    // The first session is untouched by the second.
    assert_eq!(all[0], first_closed[0]);
    for (row, (time_in, time_out)) in all.iter().zip([
        (manila(10, 7, 0, 0), manila(10, 12, 0, 0)),
        (manila(10, 13, 0, 0), manila(10, 17, 0, 0)),
    ]) {
        assert_eq!(row.person_id, person);
        assert_eq!(row.attendance_date, march(10));
        assert_eq!(row.status, "closed");
        assert_eq!(row.time_in, time_in);
        assert_eq!(row.time_out, Some(time_out));
        assert_eq!(row.check_in_method, "face");
        assert_eq!(row.check_out_method.as_deref(), Some("face"));
    }
    assert_eq!(all[0].check_in_kiosk_id, Some(f.gate_a));
    assert_eq!(all[0].check_out_kiosk_id, Some(f.gate_b));

    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_007_fr_008_dedicated_check_in_marks_open_session_missed_checkout() {
    let f = Fixture::new().await;
    let person = insert_person(f.pool(), "Ana").await;
    let mut sub = f.bus.subscribe();

    let stale = checked_in(
        &f.scan(person, f.gate_a, KioskMode::CheckIn, manila(10, 7, 0, 0))
            .await,
    )
    .0;
    assert_eq!(
        next_attendance_event(&mut sub).await,
        (stale, AttendanceChange::CheckedIn, "open".to_owned())
    );

    let outcome = f
        .scan(person, f.gate_b, KioskMode::CheckIn, manila(10, 9, 0, 0))
        .await;
    let (fresh, notice) = checked_in(&outcome);
    assert_eq!(
        notice,
        Some(GuardNotice::MissedCheckoutMarked {
            record_id: stale,
            attendance_date: march(10),
            time_in: manila(10, 7, 0, 0),
        })
    );
    assert!(!notice.unwrap().message().is_empty());

    let all = rows(f.pool()).await;
    assert_eq!(all.len(), 2);
    assert_eq!(all[0].id, stale);
    assert_eq!(all[0].status, "missed_checkout");
    assert_eq!(all[0].time_out, None);
    assert_eq!(all[0].check_out_method, None);
    assert_eq!(all[0].check_out_kiosk_id, None);
    assert_eq!(all[1].id, fresh);
    assert_eq!(all[1].status, "open");
    assert_eq!(all[1].time_in, manila(10, 9, 0, 0));
    assert_eq!(all[1].check_in_kiosk_id, Some(f.gate_b));

    // Both changes reach the dashboard after the commit, stale one first.
    assert_eq!(
        next_attendance_event(&mut sub).await,
        (
            stale,
            AttendanceChange::MissedCheckout,
            "missed_checkout".to_owned()
        )
    );
    assert_eq!(
        next_attendance_event(&mut sub).await,
        (fresh, AttendanceChange::CheckedIn, "open".to_owned())
    );

    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_007_dedicated_check_out_without_open_session_rejects_with_zero_mutations() {
    let f = Fixture::new().await;
    let person = insert_person(f.pool(), "Ana").await;
    let mut sub = f.bus.subscribe();

    // Never checked in.
    let outcome = f
        .scan(person, f.gate_a, KioskMode::CheckOut, manila(10, 7, 0, 0))
        .await;
    assert_eq!(outcome, ScanOutcome::NoActiveCheckIn);
    assert_eq!(
        outcome.rejection_message(),
        Some("No active check-in found \u{2014} see Guard")
    );
    assert_eq!(
        outcome.rejection_message(),
        Some(NO_ACTIVE_CHECK_IN_MESSAGE)
    );
    assert!(rows(f.pool()).await.is_empty());
    assert_no_event(&mut sub).await;

    // Dedicated Check-In then Check-Out work as a pair.
    let record = checked_in(
        &f.scan(person, f.gate_a, KioskMode::CheckIn, manila(10, 8, 0, 0))
            .await,
    )
    .0;
    assert_eq!(
        checked_out(
            &f.scan(person, f.gate_b, KioskMode::CheckOut, manila(10, 12, 0, 0))
                .await
        ),
        record
    );
    next_attendance_event(&mut sub).await;
    next_attendance_event(&mut sub).await;

    // A second Check-Out after the session closed rejects again.
    let before = rows(f.pool()).await;
    let outcome = f
        .scan(person, f.gate_b, KioskMode::CheckOut, manila(10, 15, 0, 0))
        .await;
    assert_eq!(outcome, ScanOutcome::NoActiveCheckIn);
    assert_eq!(rows(f.pool()).await, before);
    assert_no_event(&mut sub).await;

    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_007_operational_day_rollover_boundaries_at_00_30_and_04_00() {
    let f = Fixture::new().await;
    let evening = insert_person(f.pool(), "Ana").await;
    let night = insert_person(f.pool(), "Ben").await;
    let leaver = insert_person(f.pool(), "Cara").await;

    // 22:00 check-in and a 00:30 check-out the next calendar date belong to
    // one operational day, so Auto closes the session.
    let record = checked_in(
        &f.scan(evening, f.gate_a, KioskMode::Auto, manila(10, 22, 0, 0))
            .await,
    )
    .0;
    let outcome = f
        .scan(evening, f.gate_a, KioskMode::Auto, manila(11, 0, 30, 0))
        .await;
    assert_eq!(checked_out(&outcome), record);
    assert_eq!(outcome.session().unwrap().attendance_date, march(10));

    // A 00:30 check-in belongs to the operational day that started before
    // midnight.
    let outcome = f
        .scan(night, f.gate_a, KioskMode::Auto, manila(11, 0, 30, 0))
        .await;
    let (stale, _) = checked_in(&outcome);
    assert_eq!(outcome.session().unwrap().attendance_date, march(10));

    // At 04:00 the new operational day starts. Auto treats the scan as an
    // arrival: the stale session is marked missed_checkout, not closed.
    let outcome = f
        .scan(night, f.gate_b, KioskMode::Auto, manila(11, 4, 0, 0))
        .await;
    let (fresh, notice) = checked_in(&outcome);
    assert_eq!(outcome.session().unwrap().attendance_date, march(11));
    assert!(matches!(
        notice,
        Some(GuardNotice::MissedCheckoutMarked { record_id, .. }) if record_id == stale
    ));

    // A dedicated Check-Out at 04:00 with only a stale open session from
    // 03:59 rejects and leaves it for the day-boundary sweep.
    checked_in(
        &f.scan(leaver, f.gate_a, KioskMode::Auto, manila(11, 3, 59, 0))
            .await,
    );
    let before = rows(f.pool()).await;
    let outcome = f
        .scan(leaver, f.gate_b, KioskMode::CheckOut, manila(11, 4, 0, 0))
        .await;
    assert_eq!(outcome, ScanOutcome::NoActiveCheckIn);
    assert_eq!(rows(f.pool()).await, before);

    let all = rows(f.pool()).await;
    let by_id = |id: Uuid| all.iter().find(|row| row.id == id).unwrap();
    assert_eq!(by_id(record).status, "closed");
    assert_eq!(by_id(stale).status, "missed_checkout");
    assert_eq!(by_id(stale).time_out, None);
    assert_eq!(by_id(stale).attendance_date, march(10));
    assert_eq!(by_id(fresh).status, "open");
    assert_eq!(by_id(fresh).attendance_date, march(11));

    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_007_operational_day_follows_institution_profile_timezone_and_rollover() {
    let f = Fixture::new().await;
    let person = insert_person(f.pool(), "Ana").await;
    sqlx::query(
        "UPDATE institution_profile
         SET school_timezone = 'UTC', day_rollover_time = '02:00'
         WHERE id = 1",
    )
    .execute(f.pool())
    .await
    .unwrap();

    // 01:59 UTC is still the previous operational day; 02:00 UTC is not.
    let before = Utc.with_ymd_and_hms(2026, 3, 11, 1, 59, 0).unwrap();
    let outcome = f.scan(person, f.gate_a, KioskMode::CheckIn, before).await;
    assert_eq!(outcome.session().unwrap().attendance_date, march(10));
    let after = Utc.with_ymd_and_hms(2026, 3, 11, 2, 0, 0).unwrap();
    let outcome = f.scan(person, f.gate_a, KioskMode::CheckIn, after).await;
    assert_eq!(outcome.session().unwrap().attendance_date, march(11));

    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_008_writes_emit_attendance_updated_and_rejections_emit_nothing() {
    let f = Fixture::new().await;
    let person = insert_person(f.pool(), "Ana").await;
    let mut sub = f.bus.subscribe();

    let record = checked_in(
        &f.scan(person, f.gate_a, KioskMode::Auto, manila(10, 7, 0, 0))
            .await,
    )
    .0;
    assert_eq!(
        next_attendance_event(&mut sub).await,
        (record, AttendanceChange::CheckedIn, "open".to_owned())
    );

    f.scan(person, f.gate_a, KioskMode::Auto, manila(10, 7, 0, 10))
        .await;
    assert_no_event(&mut sub).await;

    checked_out(
        &f.scan(person, f.gate_a, KioskMode::Auto, manila(10, 12, 0, 0))
            .await,
    );
    assert_eq!(
        next_attendance_event(&mut sub).await,
        (record, AttendanceChange::CheckedOut, "closed".to_owned())
    );

    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_007_unknown_or_inactive_person_is_an_error_with_zero_mutations() {
    let f = Fixture::new().await;
    let person = insert_person(f.pool(), "Ana").await;
    sqlx::query("UPDATE people SET status = 'inactive' WHERE id = $1")
        .bind(person)
        .execute(f.pool())
        .await
        .unwrap();

    for (person_id, expected) in [(person, "inactive"), (Uuid::new_v4(), "unknown")] {
        let result = attendance::record_scan(
            f.pool(),
            &f.bus,
            ScanRequest {
                person_id,
                kiosk_id: f.gate_a,
                mode: KioskMode::Auto,
                scanned_at: manila(10, 7, 0, 0),
            },
        )
        .await;
        match (expected, result) {
            ("inactive", Err(AttendanceError::PersonNotActive))
            | ("unknown", Err(AttendanceError::PersonNotFound)) => {}
            (_, other) => panic!("{expected} person: unexpected {other:?}"),
        }
    }
    assert!(rows(f.pool()).await.is_empty());

    f.db.cleanup().await;
}
