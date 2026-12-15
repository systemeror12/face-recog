//! Live `Admin` dashboard feed tests against a real PostgreSQL + `pgvector`
//! server (FR-008, NFR-002, NFR-003).

mod common;

use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{Method, StatusCode, header};
use chrono::{NaiveDate, NaiveTime, TimeZone, Utc};
use common::TestDb;
use common::operators::*;
use facerecog::realtime::events::pending_sync_exception_count;
use facerecog::realtime::{
    AttendanceChange, EVENTS_PATH, OperationalDay, RealtimeBus, SNAPSHOT_PATH, StreamSettings,
};
use facerecog::{AppState, router};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

const ADMIN_PASSWORD: &str = "tamarind-orbit-7-lantern";
const STAFF_PASSWORD: &str = "copper kettle meadow 42";

/// Restricted values seeded on every `Person`. None may appear in any
/// snapshot or event payload (NFR-003).
const LRN: &str = "136728140017";
const DATE_OF_BIRTH: &str = "2011-04-17";
const CONTACT: &str = "user@example.com";
const VISIT_PURPOSE: &str = "Parent meeting about grades";
const QUEUED_LOOKUP: &str = "queued-lookup-136728140017";

const WAIT: Duration = Duration::from_secs(5);

struct Fixture {
    db: TestDb,
    bus: RealtimeBus,
    app: Router,
    admin_id: Uuid,
    admin: String,
    guard: String,
    registrar_id: Uuid,
    registrar: String,
    kiosk_id: Uuid,
}

async fn fixture_with(bus: RealtimeBus) -> Fixture {
    let db = TestDb::migrated().await;
    let admin_id = insert_operator(&db.pool, "admin.one", "admin", ADMIN_PASSWORD).await;
    insert_operator(&db.pool, "guard.one", "guard", STAFF_PASSWORD).await;
    let registrar_id =
        insert_operator(&db.pool, "registrar.one", "registrar", STAFF_PASSWORD).await;
    let dist = std::env::temp_dir().join("facerecog-realtime-tests-no-spa");
    let app = router(
        AppState::new(db.pool.clone()).with_realtime(bus.clone()),
        &dist,
    );
    let (admin, _) = sign_in(&app, "admin.one", ADMIN_PASSWORD).await;
    let (guard, _) = sign_in(&app, "guard.one", STAFF_PASSWORD).await;
    let (registrar, _) = sign_in(&app, "registrar.one", STAFF_PASSWORD).await;
    let kiosk_id = create_kiosk(&db.pool, "Main Gate").await;
    Fixture {
        db,
        bus,
        app,
        admin_id,
        admin,
        guard,
        registrar_id,
        registrar,
        kiosk_id,
    }
}

async fn fixture() -> Fixture {
    fixture_with(RealtimeBus::new()).await
}

async fn get_json(app: &Router, uri: &str, cookie: Option<&str>) -> (StatusCode, Value) {
    let (status, _, body) = send(app, request(Method::GET, uri, cookie, None)).await;
    (status, body)
}

/// Inserts a `Person` carrying every restricted field plus an `LRN`.
async fn insert_person(pool: &PgPool, person_type: &str, given: &str, family: &str) -> Uuid {
    let level = (person_type == "student").then_some("jhs");
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO people (person_type, academic_level, given_name, middle_name, family_name,
                             sex, date_of_birth, contact_info)
         VALUES ($1, $2, $3, 'Reyes', $4, 'female', $5::date, $6) RETURNING id",
    )
    .bind(person_type)
    .bind(level)
    .bind(given)
    .bind(family)
    .bind(DATE_OF_BIRTH)
    .bind(CONTACT)
    .fetch_one(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO person_identifiers (person_id, identifier_type, identifier_value)
         VALUES ($1, 'LRN', $2)",
    )
    .bind(id)
    .bind(format!("{LRN}-{given}"))
    .execute(pool)
    .await
    .unwrap();
    id
}

async fn current_day(pool: &PgPool) -> OperationalDay {
    let mut conn = pool.acquire().await.unwrap();
    OperationalDay::current(&mut conn).await.unwrap()
}

/// Inserts an open `Attendance Record` checked in now on `date`.
async fn check_in(pool: &PgPool, person_id: Uuid, kiosk_id: Uuid, date: NaiveDate) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO attendance_records
             (person_id, attendance_date, time_in, check_in_method, check_in_kiosk_id,
              visit_purpose, visit_host)
         VALUES ($1, $2, now(), 'face', $3, $4, $5) RETURNING id",
    )
    .bind(person_id)
    .bind(date)
    .bind(kiosk_id)
    .bind(VISIT_PURPOSE)
    .bind(CONTACT)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn insert_scan_event(
    pool: &PgPool,
    kiosk_id: Uuid,
    event_type: &str,
    occurred_at: chrono::DateTime<Utc>,
) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO scan_events (kiosk_id, event_type, occurred_at, anti_spoof_score,
                                  model_version)
         VALUES ($1, $2, $3, 0.125, 'facenox-test') RETURNING id",
    )
    .bind(kiosk_id)
    .bind(event_type)
    .bind(occurred_at)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn park_sync_exception(pool: &PgPool, kiosk_id: Uuid) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO offline_sync_exceptions
             (kiosk_id, client_entry_id, entry_kind, queued_at, payload, failure_code,
              failure_detail)
         VALUES ($1, $2, 'manual_check_in', now() - interval '5 minutes', $3,
                 'person_not_found', $4)
         RETURNING id",
    )
    .bind(kiosk_id)
    .bind(Uuid::new_v4())
    .bind(json!({ "lookup": QUEUED_LOOKUP, "contact": CONTACT }))
    .bind(format!("No active Person for {QUEUED_LOOKUP}"))
    .fetch_one(pool)
    .await
    .unwrap()
}

fn assert_no_restricted_values(text: &str) {
    for restricted in [LRN, DATE_OF_BIRTH, CONTACT, VISIT_PURPOSE, QUEUED_LOOKUP] {
        assert!(
            !text.contains(restricted),
            "payload leaked a restricted value: {text}"
        );
    }
    for key in [
        "\"lrn\"",
        "date_of_birth",
        "contact_info",
        "identifier_value",
        "\"sex\"",
        "visit_purpose",
        "visit_host",
        "failure_detail",
        "enrollment_photo_path",
    ] {
        assert!(
            !text.contains(key),
            "payload has restricted key {key}: {text}"
        );
    }
}

/// One parsed server-sent event.
#[derive(Debug)]
struct SseEvent {
    name: String,
    id: Option<String>,
    raw: String,
    data: Value,
}

/// Incremental reader over a `text/event-stream` response body.
struct SseReader {
    body: Body,
    buffer: String,
}

impl SseReader {
    async fn open(app: &Router, cookie: &str) -> Self {
        let response = app
            .clone()
            .oneshot(request(Method::GET, EVENTS_PATH, Some(cookie), None))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let content_type = response.headers()[header::CONTENT_TYPE].to_str().unwrap();
        assert!(
            content_type.starts_with("text/event-stream"),
            "{content_type}"
        );
        Self {
            body: response.into_body(),
            buffer: String::new(),
        }
    }

    /// The next event, skipping keep-alive comments. `None` when the stream
    /// ends. Panics if nothing arrives within [`WAIT`].
    async fn next(&mut self) -> Option<SseEvent> {
        loop {
            if let Some(end) = self.buffer.find("\n\n") {
                let block: String = self.buffer.drain(..end + 2).collect();
                let mut name = String::from("message");
                let mut id = None;
                let mut data = String::new();
                for line in block.lines() {
                    if let Some(value) = line.strip_prefix("event:") {
                        name = value.trim().to_owned();
                    } else if let Some(value) = line.strip_prefix("id:") {
                        id = Some(value.trim().to_owned());
                    } else if let Some(value) = line.strip_prefix("data:") {
                        data.push_str(value.strip_prefix(' ').unwrap_or(value));
                    }
                }
                if data.is_empty() {
                    continue; // keep-alive comment
                }
                return Some(SseEvent {
                    name,
                    id,
                    data: serde_json::from_str(&data).unwrap(),
                    raw: data,
                });
            }
            let frame = tokio::time::timeout(WAIT, self.body.frame())
                .await
                .expect("timed out waiting for a server-sent event");
            match frame {
                None => return None,
                Some(frame) => {
                    if let Ok(bytes) = frame.unwrap().into_data() {
                        self.buffer.push_str(std::str::from_utf8(&bytes).unwrap());
                    }
                }
            }
        }
    }

    async fn expect(&mut self, name: &str) -> SseEvent {
        let event = self.next().await.expect("stream ended early");
        assert_eq!(event.name, name, "{event:?}");
        event
    }
}

async fn wait_for_subscribers(bus: &RealtimeBus, count: usize) {
    tokio::time::timeout(WAIT, async {
        while bus.subscriber_count() != count {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| {
        panic!(
            "expected {count} subscribers, have {}",
            bus.subscriber_count()
        )
    });
}

#[tokio::test]
async fn nfr_002_realtime_routes_reject_unauthenticated_with_401() {
    let f = fixture().await;
    for path in [EVENTS_PATH, SNAPSHOT_PATH] {
        let (status, body) = get_json(&f.app, path, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{path}");
        assert_eq!(body["error"], "unauthorized");
        let (status, _) = get_json(&f.app, path, Some("facerecog_session=deadbeef")).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{path}");
    }
    assert_eq!(f.bus.subscriber_count(), 0);
    f.db.cleanup().await;
}

#[tokio::test]
async fn nfr_002_realtime_routes_reject_non_admin_and_kiosk_sessions_with_403() {
    let f = fixture().await;
    // A stored toggle cannot grant an Admin-only permission to a Registrar.
    sqlx::query("UPDATE operators SET permissions = '{\"realtime.view\": true}' WHERE id = $1")
        .bind(f.registrar_id)
        .execute(&f.db.pool)
        .await
        .unwrap();
    // An Admin's Kiosk session only carries Kiosk-scoped permissions.
    let admin_kiosk = kiosk_session_cookie(&f.db.pool, f.admin_id, f.kiosk_id).await;

    for cookie in [&f.guard, &f.registrar, &admin_kiosk] {
        for path in [EVENTS_PATH, SNAPSHOT_PATH] {
            let (status, body) = get_json(&f.app, path, Some(cookie)).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
            assert_eq!(body["error"], "forbidden");
        }
    }
    assert_eq!(f.bus.subscriber_count(), 0);

    let (status, _) = get_json(&f.app, SNAPSHOT_PATH, Some(&f.admin)).await;
    assert_eq!(status, StatusCode::OK);
    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_008_nfr_003_snapshot_lists_today_with_headcount_and_no_restricted_pii() {
    let f = fixture().await;
    let pool = &f.db.pool;
    let day = current_day(pool).await;
    let yesterday = day.date.pred_opt().unwrap();

    let student = insert_person(pool, "student", "Ana", "Santos").await;
    let teacher = insert_person(pool, "personnel", "Ben", "Cruz").await;
    let visitor = insert_person(pool, "visitor", "Cara", "Lim").await;
    let stale = insert_person(pool, "student", "Dino", "Tan").await;

    let student_record = check_in(pool, student, f.kiosk_id, day.date).await;
    check_in(pool, teacher, f.kiosk_id, day.date).await;
    let visitor_record = check_in(pool, visitor, f.kiosk_id, day.date).await;
    sqlx::query(
        "UPDATE attendance_records
         SET time_out = now(), status = 'closed', check_out_method = 'face'
         WHERE id = $1",
    )
    .bind(visitor_record)
    .execute(pool)
    .await
    .unwrap();
    // Yesterday's record is not part of today's table or headcount.
    check_in(pool, stale, f.kiosk_id, yesterday).await;

    let spoof_today = insert_scan_event(pool, f.kiosk_id, "spoof_detected", Utc::now()).await;
    insert_scan_event(pool, f.kiosk_id, "unknown_face", Utc::now()).await;
    insert_scan_event(
        pool,
        f.kiosk_id,
        "spoof_detected",
        day.starts_at - chrono::Duration::hours(1),
    )
    .await;
    park_sync_exception(pool, f.kiosk_id).await;

    f.bus.publish(facerecog::realtime::SpoofAlert {
        scan_event_id: spoof_today,
        kiosk_id: f.kiosk_id,
        kiosk_name: "Main Gate".to_owned(),
        occurred_at: Utc::now(),
        anti_spoof_score: None,
        model_version: None,
    });

    let (status, body) = get_json(&f.app, SNAPSHOT_PATH, Some(&f.admin)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_no_restricted_values(&body.to_string());

    assert_eq!(body["sequence"], 1);
    assert_eq!(body["operational_day"]["date"], day.date.to_string());
    assert_eq!(body["operational_day"]["school_timezone"], "Asia/Manila");
    assert_eq!(body["operational_day"]["day_rollover_time"], "04:00");
    assert_eq!(
        body["headcount"],
        json!({ "present": 2, "students": 1, "personnel": 1, "visitors": 0 })
    );

    let records = body["attendance_records"].as_array().unwrap();
    assert_eq!(records.len(), 3);
    assert_eq!(body["attendance_records_truncated"], false);
    let ana = records
        .iter()
        .find(|r| r["id"] == student_record.to_string())
        .unwrap();
    assert_eq!(ana["full_name"], "Ana Reyes Santos");
    assert_eq!(ana["person_type"], "student");
    assert_eq!(ana["academic_level"], "jhs");
    assert_eq!(ana["status"], "open");
    assert_eq!(ana["check_in_method"], "face");
    assert_eq!(ana["check_in_kiosk_name"], "Main Gate");
    assert!(records.iter().all(|r| r["full_name"] != "Dino Reyes Tan"));

    let alerts = body["spoof_alerts"].as_array().unwrap();
    assert_eq!(alerts.len(), 1);
    assert_eq!(alerts[0]["scan_event_id"], spoof_today.to_string());
    assert_eq!(alerts[0]["kiosk_name"], "Main Gate");
    assert_eq!(alerts[0]["anti_spoof_score"], 0.125);
    assert_eq!(body["pending_sync_exceptions"], 1);
    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_008_operational_day_respects_school_timezone_and_rollover() {
    let db = TestDb::migrated().await;
    let mut conn = db.pool.acquire().await.unwrap();

    // Default: Asia/Manila (UTC+8) with a 04:00 rollover.
    let before = Utc.with_ymd_and_hms(2026, 3, 10, 19, 59, 0).unwrap(); // 03:59 local, Mar 11
    let after = Utc.with_ymd_and_hms(2026, 3, 10, 20, 0, 0).unwrap(); // 04:00 local, Mar 11
    let day = OperationalDay::at(&mut conn, before).await.unwrap();
    assert_eq!(day.date, NaiveDate::from_ymd_opt(2026, 3, 10).unwrap());
    assert_eq!(day.ends_at, after);
    let day = OperationalDay::at(&mut conn, after).await.unwrap();
    assert_eq!(day.date, NaiveDate::from_ymd_opt(2026, 3, 11).unwrap());
    assert_eq!(day.starts_at, after);
    assert_eq!(
        day.ends_at,
        Utc.with_ymd_and_hms(2026, 3, 11, 20, 0, 0).unwrap()
    );

    sqlx::query(
        "UPDATE institution_profile
         SET school_timezone = 'America/New_York', day_rollover_time = '02:30'
         WHERE id = 1",
    )
    .execute(&mut *conn)
    .await
    .unwrap();
    // 2026-11-01 is the US fall-back day: 02:30 EDT then 01:30 EST.
    let instant = Utc.with_ymd_and_hms(2026, 11, 1, 12, 0, 0).unwrap();
    let day = OperationalDay::at(&mut conn, instant).await.unwrap();
    assert_eq!(day.date, NaiveDate::from_ymd_opt(2026, 11, 1).unwrap());
    assert_eq!(day.school_timezone, "America/New_York");
    assert_eq!(
        day.day_rollover_time,
        NaiveTime::from_hms_opt(2, 30, 0).unwrap()
    );
    assert_eq!(
        day.starts_at,
        Utc.with_ymd_and_hms(2026, 11, 1, 7, 30, 0).unwrap()
    );
    assert_eq!(
        day.ends_at,
        Utc.with_ymd_and_hms(2026, 11, 2, 7, 30, 0).unwrap()
    );
    drop(conn);
    db.cleanup().await;
}

#[tokio::test]
async fn fr_008_nfr_003_admin_stream_delivers_every_event_type_without_pii() {
    let f = fixture().await;
    let pool = &f.db.pool;
    let day = current_day(pool).await;
    let student = insert_person(pool, "student", "Ana", "Santos").await;

    // Nobody subscribed yet: the helpers skip the query and publish nothing.
    let record = check_in(pool, student, f.kiosk_id, day.date).await;
    assert_eq!(
        f.bus
            .publish_attendance_updated(pool, record, AttendanceChange::CheckedIn)
            .await,
        None
    );

    let mut stream = SseReader::open(&f.app, &f.admin).await;
    let ready = stream.expect("ready").await;
    assert_eq!(ready.data, json!({ "sequence": 0 }));
    assert_eq!(f.bus.subscriber_count(), 1);

    let seq = f
        .bus
        .publish_attendance_updated(pool, record, AttendanceChange::CheckedIn)
        .await;
    assert_eq!(seq, Some(1));
    let event = stream.expect("attendance_updated").await;
    assert_eq!(event.id.as_deref(), Some("1"));
    assert_no_restricted_values(&event.raw);
    assert_eq!(event.data["type"], "attendance_updated");
    assert_eq!(event.data["sequence"], 1);
    let payload = &event.data["payload"];
    assert_eq!(payload["change"], "checked_in");
    assert_eq!(payload["record"]["id"], record.to_string());
    assert_eq!(payload["record"]["full_name"], "Ana Reyes Santos");
    assert_eq!(payload["record"]["status"], "open");
    assert_eq!(payload["record"]["attendance_date"], day.date.to_string());
    assert_eq!(
        payload["headcount"],
        json!({ "present": 1, "students": 1, "personnel": 0, "visitors": 0 })
    );

    // Guard Undo of the check-in voids the record and drops the headcount.
    sqlx::query("UPDATE attendance_records SET status = 'voided' WHERE id = $1")
        .bind(record)
        .execute(pool)
        .await
        .unwrap();
    f.bus
        .publish_attendance_updated(pool, record, AttendanceChange::Undone)
        .await
        .unwrap();
    let event = stream.expect("attendance_updated").await;
    assert_eq!(event.data["payload"]["change"], "undone");
    assert_eq!(event.data["payload"]["record"]["status"], "voided");
    assert_eq!(event.data["payload"]["headcount"]["present"], 0);

    let scan_event = insert_scan_event(pool, f.kiosk_id, "spoof_detected", Utc::now()).await;
    assert_eq!(f.bus.publish_spoof_alert(pool, scan_event).await, Some(3));
    let event = stream.expect("spoof_alert").await;
    assert_no_restricted_values(&event.raw);
    assert_eq!(event.data["type"], "spoof_alert");
    let payload = &event.data["payload"];
    assert_eq!(payload["scan_event_id"], scan_event.to_string());
    assert_eq!(payload["kiosk_id"], f.kiosk_id.to_string());
    assert_eq!(payload["kiosk_name"], "Main Gate");
    assert_eq!(payload["anti_spoof_score"], 0.125);
    assert_eq!(payload["model_version"], "facenox-test");

    // An `unknown_face` Scan Event is not a spoof alert.
    let unknown = insert_scan_event(pool, f.kiosk_id, "unknown_face", Utc::now()).await;
    assert_eq!(f.bus.publish_spoof_alert(pool, unknown).await, None);

    let exception = park_sync_exception(pool, f.kiosk_id).await;
    assert_eq!(
        f.bus.publish_sync_exception_parked(pool, exception).await,
        Some(4)
    );
    let event = stream.expect("sync_exception_parked").await;
    assert_no_restricted_values(&event.raw);
    let payload = &event.data["payload"];
    assert_eq!(payload["exception_id"], exception.to_string());
    assert_eq!(payload["kiosk_name"], "Main Gate");
    assert_eq!(payload["entry_kind"], "manual_check_in");
    assert_eq!(payload["failure_code"], "person_not_found");
    assert_eq!(payload["pending_count"], 1);
    assert!(payload.get("payload").is_none());

    let mut conn = pool.acquire().await.unwrap();
    assert_eq!(pending_sync_exception_count(&mut conn).await.unwrap(), 1);
    drop(conn);

    // A pending exception is not a resolved one.
    assert_eq!(
        f.bus.publish_sync_exception_resolved(pool, exception).await,
        None
    );
    sqlx::query(
        "UPDATE offline_sync_exceptions
         SET status = 'dismissed', resolved_at = now(), resolved_by_operator_id = $2,
             resolution_note = $3
         WHERE id = $1",
    )
    .bind(exception)
    .bind(f.admin_id)
    .bind(QUEUED_LOOKUP)
    .execute(pool)
    .await
    .unwrap();
    assert_eq!(
        f.bus.publish_sync_exception_resolved(pool, exception).await,
        Some(5)
    );
    let event = stream.expect("sync_exception_resolved").await;
    assert_no_restricted_values(&event.raw);
    let payload = &event.data["payload"];
    assert_eq!(payload["exception_id"], exception.to_string());
    assert_eq!(payload["kiosk_name"], "Main Gate");
    assert_eq!(payload["status"], "dismissed");
    assert_eq!(payload["pending_count"], 0);

    // Closing the connection releases the subscription.
    drop(stream);
    wait_for_subscribers(&f.bus, 0).await;
    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_008_lagging_client_gets_resync_and_is_dropped_without_blocking_writers() {
    let bus = RealtimeBus::with_settings(4, StreamSettings::default());
    let f = fixture_with(bus).await;
    let mut slow = SseReader::open(&f.app, &f.admin).await;
    let mut healthy = SseReader::open(&f.app, &f.admin).await;
    healthy.expect("ready").await;
    assert_eq!(f.bus.subscriber_count(), 2);

    let alert = facerecog::realtime::SpoofAlert {
        scan_event_id: Uuid::new_v4(),
        kiosk_id: f.kiosk_id,
        kiosk_name: "Main Gate".to_owned(),
        occurred_at: Utc::now(),
        anti_spoof_score: Some(0.1),
        model_version: None,
    };
    // Writers never wait on readers, even when nobody reads.
    tokio::time::timeout(Duration::from_secs(1), async {
        for _ in 0..3 {
            f.bus.publish(alert.clone());
        }
    })
    .await
    .unwrap();
    for expected in 1..=3 {
        let event = healthy.expect("spoof_alert").await;
        assert_eq!(event.data["sequence"], expected);
    }
    for _ in 0..20 {
        f.bus.publish(alert.clone());
    }
    assert_eq!(f.bus.sequence(), 23);

    slow.expect("ready").await;
    let resync = slow.expect("resync").await;
    assert_eq!(resync.data, json!({ "skipped": 19 }));
    assert!(slow.next().await.is_none(), "stream ends after resync");
    wait_for_subscribers(&f.bus, 1).await;

    let resync = healthy.expect("resync").await;
    assert_eq!(resync.data, json!({ "skipped": 16 }));
    assert!(healthy.next().await.is_none());
    wait_for_subscribers(&f.bus, 0).await;

    // A fresh connection starts from the latest sequence.
    let mut again = SseReader::open(&f.app, &f.admin).await;
    assert_eq!(again.expect("ready").await.data["sequence"], 23);
    f.db.cleanup().await;
}

#[tokio::test]
async fn nfr_002_stream_ends_when_session_is_revoked_or_admin_is_deactivated() {
    let settings = StreamSettings {
        keep_alive: Duration::from_secs(15),
        revalidate_every: Duration::from_millis(50),
    };
    let f = fixture_with(RealtimeBus::with_settings(16, settings)).await;
    let (second_admin, _) = sign_in(&f.app, "admin.one", ADMIN_PASSWORD).await;

    let mut revoked = SseReader::open(&f.app, &f.admin).await;
    revoked.expect("ready").await;
    let mut deactivated = SseReader::open(&f.app, &second_admin).await;
    deactivated.expect("ready").await;
    let idle_before: chrono::DateTime<Utc> =
        sqlx::query_scalar("SELECT max(idle_expires_at) FROM sessions WHERE operator_id = $1")
            .bind(f.admin_id)
            .fetch_one(&f.db.pool)
            .await
            .unwrap();

    // Several re-checks pass while the session stays valid, and they never
    // extend the dashboard idle deadline.
    tokio::time::sleep(Duration::from_millis(200)).await;
    let idle_after: chrono::DateTime<Utc> =
        sqlx::query_scalar("SELECT max(idle_expires_at) FROM sessions WHERE operator_id = $1")
            .bind(f.admin_id)
            .fetch_one(&f.db.pool)
            .await
            .unwrap();
    assert_eq!(idle_before, idle_after);

    let (status, _, _) = send(
        &f.app,
        request(Method::POST, "/api/auth/logout", Some(&f.admin), None),
    )
    .await;
    assert!(status.is_success(), "{status}");
    let ended = revoked.expect("session_ended").await;
    assert_eq!(ended.data, json!({}));
    assert!(revoked.next().await.is_none());

    sqlx::query("UPDATE operators SET is_active = FALSE WHERE id = $1")
        .bind(f.admin_id)
        .execute(&f.db.pool)
        .await
        .unwrap();
    deactivated.expect("session_ended").await;
    assert!(deactivated.next().await.is_none());
    wait_for_subscribers(&f.bus, 0).await;
    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_008_bus_shutdown_closes_open_streams() {
    let f = fixture().await;
    let mut stream = SseReader::open(&f.app, &f.admin).await;
    stream.expect("ready").await;
    f.bus.shutdown();
    assert!(stream.next().await.is_none());
    wait_for_subscribers(&f.bus, 0).await;
    f.db.cleanup().await;
}
