//! `Manual Check-In` lookup and recording tests against a real PostgreSQL +
//! `pgvector` server (FR-006, FR-009, NFR-002, NFR-003, NFR-005).

mod common;

use std::time::Duration;

use axum::Router;
use axum::http::{Method, StatusCode};
use chrono::{DateTime, TimeDelta, Utc};
use common::TestDb;
use common::operators::{
    create_kiosk, insert_operator, kiosk_session_cookie, lockout_state, request, send, sign_in,
    store_pin,
};
use facerecog::attendance::manual_checkin::{
    self, MANUAL_CHECK_IN_PATH, ManualEntry, ManualEntryError, ManualOutcome, ManualReason,
    ManualReasonCode, OTHER_NEEDS_NOTE_MESSAGE, RAIL_REAUTH_REQUIRED_MESSAGE,
};
use facerecog::attendance::manual_lookup::{LOOKUP_PATH, MAX_MATCHES};
use facerecog::attendance::undo_http::UNDO_PATH;
use facerecog::attendance::{self, AttendanceError, ScanOutcome, ScanRequest};
use facerecog::kiosks::KioskMode;
use facerecog::realtime::bus::{Received, Subscription};
use facerecog::realtime::{AttendanceChange, RealtimeEvent};
use facerecog::{AppState, router};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const GUARD_PASSWORD: &str = "copper kettle meadow 42";
const OTHER_PASSWORD: &str = "lantern orchard river 7";
const PIN: &str = "480317";
const WAIT: Duration = Duration::from_secs(5);

/// Made-up identifiers. No real learner has this `LRN`.
const LRN: &str = "000000000142";
const STUDENT_NO: &str = "2026-00142";
const BIRTH_DATE: &str = "2010-05-17";
const CONTACT: &str = "guardian@example.com";

struct Fixture {
    db: TestDb,
    state: AppState,
    app: Router,
    guard_id: Uuid,
    other_guard_id: Uuid,
    kiosk: Uuid,
    cookie: String,
    /// Active `Student` Ana Santos with an `LRN` and a `STUDENT_NO`.
    ana: Uuid,
}

impl Fixture {
    async fn new() -> Self {
        let db = TestDb::migrated().await;
        let pool = db.pool.clone();
        let guard_id = insert_operator(&pool, "guard.one", "guard", GUARD_PASSWORD).await;
        let other_guard_id = insert_operator(&pool, "guard.two", "guard", OTHER_PASSWORD).await;
        store_pin(&pool, guard_id, PIN).await;
        let kiosk = create_kiosk(&pool, "Gate A").await;
        let cookie = kiosk_session_cookie(&pool, guard_id, kiosk).await;
        let ana = insert_person(&pool, "student", "Ana", "Santos", "active").await;
        add_identifier(&pool, ana, "LRN", LRN).await;
        add_identifier(&pool, ana, "STUDENT_NO", STUDENT_NO).await;
        let state = AppState::new(pool);
        let dist = std::env::temp_dir().join("facerecog-manual-tests-no-spa");
        let app = router(state.clone(), &dist);
        Self {
            db,
            state,
            app,
            guard_id,
            other_guard_id,
            kiosk,
            cookie,
            ana,
        }
    }

    fn pool(&self) -> &PgPool {
        &self.db.pool
    }

    async fn post(&self, path: &str, cookie: &str, body: Value) -> (StatusCode, Value) {
        let (status, _, body) = send(
            &self.app,
            request(Method::POST, path, Some(cookie), Some(body)),
        )
        .await;
        (status, body)
    }

    async fn lookup(&self, query: &str) -> Value {
        let (status, body) = self
            .post(LOOKUP_PATH, &self.cookie, json!({ "query": query }))
            .await;
        assert_eq!(status, StatusCode::OK, "{query}: {body}");
        body
    }

    async fn check_in(&self, body: Value) -> (StatusCode, Value) {
        self.post(MANUAL_CHECK_IN_PATH, &self.cookie, body).await
    }

    async fn set_kiosk(&self, column: &str, value: &str) {
        let sql = match column {
            "mode" => "UPDATE kiosks SET mode = $2 WHERE id = $1",
            "lock_mode" => "UPDATE kiosks SET lock_mode = $2 WHERE id = $1",
            other => panic!("unexpected column {other}"),
        };
        sqlx::query(sql)
            .bind(self.kiosk)
            .bind(value)
            .execute(self.pool())
            .await
            .unwrap();
    }

    /// Records a face scan of Ana `seconds_ago`.
    async fn scan(&self, seconds_ago: i64) -> ScanOutcome {
        let outcome = attendance::record_scan(
            self.pool(),
            &self.state.realtime,
            ScanRequest {
                person_id: self.ana,
                kiosk_id: self.kiosk,
                mode: KioskMode::Auto,
                scanned_at: Utc::now() - TimeDelta::seconds(seconds_ago),
            },
        )
        .await
        .unwrap();
        assert!(outcome.is_recorded(), "{outcome:?}");
        outcome
    }
}

async fn insert_person(
    pool: &PgPool,
    person_type: &str,
    given: &str,
    family: &str,
    status: &str,
) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO people (person_type, given_name, family_name, sex, date_of_birth,
                             contact_info, status, archived_at)
         VALUES ($1, $2, $3, 'female', $4::date, $5, $6,
                 CASE WHEN $6 = 'archived' THEN now() END)
         RETURNING id",
    )
    .bind(person_type)
    .bind(given)
    .bind(family)
    .bind(BIRTH_DATE)
    .bind(CONTACT)
    .bind(status)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn add_identifier(pool: &PgPool, person: Uuid, kind: &str, value: &str) {
    sqlx::query(
        "INSERT INTO person_identifiers (person_id, identifier_type, identifier_value)
         VALUES ($1, $2, $3)",
    )
    .bind(person)
    .bind(kind)
    .bind(value)
    .execute(pool)
    .await
    .unwrap();
}

async fn add_consent(pool: &PgPool, person: Uuid, withdrawn: bool) {
    sqlx::query(
        "INSERT INTO consent_records (person_id, is_minor, withdrawn_at)
         VALUES ($1, FALSE, CASE WHEN $2 THEN now() END)",
    )
    .bind(person)
    .bind(withdrawn)
    .execute(pool)
    .await
    .unwrap();
}

fn submission(person: Uuid) -> Value {
    json!({ "person_id": person, "reason": "biometric_opt_out" })
}

fn with(mut base: Value, extra: Value) -> Value {
    if let (Some(base), Value::Object(extra)) = (base.as_object_mut(), extra) {
        base.extend(extra);
    }
    base
}

fn person_ids(found: &Value) -> Vec<Uuid> {
    assert_eq!(found["status"], "found", "{found}");
    found["matches"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| serde_json::from_value(m["person_id"].clone()).unwrap())
        .collect()
}

fn assert_no_private_data(body: &Value) {
    let text = body.to_string();
    for private in [LRN, BIRTH_DATE, CONTACT, "date_of_birth", "contact", "sex"] {
        assert!(!text.contains(private), "{private} leaked in {text}");
    }
}

#[derive(Debug, sqlx::FromRow)]
struct Row {
    status: String,
    time_in: DateTime<Utc>,
    time_out: Option<DateTime<Utc>>,
    check_in_method: String,
    check_out_method: Option<String>,
    check_in_kiosk_id: Option<Uuid>,
    check_out_kiosk_id: Option<Uuid>,
    check_in_operator_id: Option<Uuid>,
    check_out_operator_id: Option<Uuid>,
    offline_queued: bool,
}

/// Every `Attendance Record`, oldest check-in first.
async fn rows(pool: &PgPool) -> Vec<Row> {
    sqlx::query_as(
        "SELECT status, time_in, time_out, check_in_method, check_out_method,
                check_in_kiosk_id, check_out_kiosk_id, check_in_operator_id,
                check_out_operator_id, offline_queued
         FROM attendance_records ORDER BY time_in, created_at",
    )
    .fetch_all(pool)
    .await
    .unwrap()
}

type Audit = (String, Option<Uuid>, Option<String>, String, Value, Value);

/// Every `Audit Log` row, oldest first.
async fn audits(pool: &PgPool) -> Vec<Audit> {
    common::operators::audit_rows(pool).await
}

async fn next_event(sub: &mut Subscription) -> (Uuid, AttendanceChange, String) {
    match tokio::time::timeout(WAIT, sub.recv()).await {
        Ok(Received::Event(published)) => match &published.envelope.event {
            RealtimeEvent::AttendanceUpdated(update) => (
                update.record.id,
                update.change,
                update.record.check_in_method.clone(),
            ),
            other => panic!("expected attendance_updated, got {other:?}"),
        },
        other => panic!("expected an event, got {other:?}"),
    }
}

async fn assert_no_event(sub: &mut Subscription) {
    if let Ok(received) = tokio::time::timeout(Duration::from_millis(200), sub.recv()).await {
        panic!("expected no realtime event, got {received:?}");
    }
}

// ---------------------------------------------------------------------------
// Lookup
// ---------------------------------------------------------------------------

#[tokio::test]
async fn fr_009_lookup_finds_by_every_identifier_type_typed_qr_and_name() {
    let f = Fixture::new().await;
    let ben = insert_person(f.pool(), "personnel", "Ben", "Cruz", "active").await;
    add_identifier(f.pool(), ben, "EMPLOYEE_NO", "E-0007").await;
    let cara = insert_person(f.pool(), "visitor", "Cara", "Santos", "active").await;
    add_identifier(f.pool(), cara, "PASS_NO", "V-014").await;

    for (query, expected, searched_type) in [
        (LRN, vec![f.ana], Value::Null),
        (STUDENT_NO, vec![f.ana], Value::Null),
        ("E-0007", vec![ben], Value::Null),
        ("v-014", vec![cara], Value::Null),
        ("LRN:000000000142", vec![f.ana], json!("LRN")),
        ("STUDENT_NO:2026-00142", vec![f.ana], json!("STUDENT_NO")),
        ("EMPLOYEE_NO:E-0007", vec![ben], json!("EMPLOYEE_NO")),
        ("PASS_NO:V-014\r\n", vec![cara], json!("PASS_NO")),
        ("Ana Santos", vec![f.ana], Value::Null),
        ("santos, ana", vec![f.ana], Value::Null),
        ("santos", vec![f.ana, cara], Value::Null),
    ] {
        let found = f.lookup(query).await;
        assert_eq!(person_ids(&found), expected, "{query}");
        assert_eq!(found["searched_type"], searched_type, "{query}");
        assert_eq!(found["truncated"], false);
        assert_eq!(found["inactive_matches"], 0);
    }

    // A typed query only looks at its own type.
    assert_eq!(f.lookup("PASS_NO:2026-00142").await["status"], "not_found");
    // Wildcards are plain text.
    assert_eq!(f.lookup("%%").await["status"], "not_found");
    for query in ["", "   ", "STUDENT_NO:"] {
        let (status, body) = f
            .post(LOOKUP_PATH, &f.cookie, json!({ "query": query }))
            .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    }
    f.db.cleanup().await;
}

#[tokio::test]
async fn nfr_003_fr_009_lookup_never_returns_lrn_birth_date_or_contact_info() {
    let f = Fixture::new().await;
    // Some schools reuse the LRN as the student number.
    add_identifier(f.pool(), f.ana, "PASS_NO", LRN).await;

    for query in [LRN, "LRN:000000000142", STUDENT_NO, "Ana Santos"] {
        let found = f.lookup(query).await;
        assert_eq!(person_ids(&found), [f.ana]);
        assert_no_private_data(&found);
        let found = &found["matches"][0];
        assert_eq!(found["full_name"], "Ana Santos");
        assert_eq!(found["person_type"], "student");
        assert_eq!(
            found["identifiers"],
            json!([{ "type": "STUDENT_NO", "value": STUDENT_NO }])
        );
    }
    // The recorded entry and its Audit Log row hold none of it either.
    let (status, recorded) = f.check_in(submission(f.ana)).await;
    assert_eq!(status, StatusCode::OK, "{recorded}");
    assert_no_private_data(&recorded);
    let (_, _, _, _, before, after) = &audits(f.pool()).await[0];
    assert_no_private_data(before);
    assert_no_private_data(after);
    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_009_nfr_003_lookup_reports_active_consent_for_the_opt_out_preset() {
    let f = Fixture::new().await;
    let consent = |found: Value| found["matches"][0]["has_active_consent"].clone();
    assert_eq!(consent(f.lookup(STUDENT_NO).await), false);
    add_consent(f.pool(), f.ana, true).await;
    assert_eq!(consent(f.lookup(STUDENT_NO).await), false);
    add_consent(f.pool(), f.ana, false).await;
    assert_eq!(consent(f.lookup(STUDENT_NO).await), true);
    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_009_archived_and_inactive_people_are_blocked_as_not_currently_enrolled() {
    let f = Fixture::new().await;
    let dina = insert_person(f.pool(), "student", "Dina", "Reyes", "archived").await;
    add_identifier(f.pool(), dina, "STUDENT_NO", "2020-00001").await;
    let eli = insert_person(f.pool(), "student", "Eli", "Santos", "inactive").await;
    add_identifier(f.pool(), eli, "LRN", "000000000999").await;

    for query in ["STUDENT_NO:2020-00001", "Dina Reyes", "LRN:000000000999"] {
        let blocked = f.lookup(query).await;
        assert_eq!(blocked["status"], "inactive");
        assert_eq!(blocked["message"], "Not currently enrolled");
        assert!(blocked.get("matches").is_none(), "{blocked}");
    }
    // Active people are still offered, with the rest only counted.
    let found = f.lookup("Santos").await;
    assert_eq!(person_ids(&found), [f.ana]);
    assert_eq!(found["inactive_matches"], 1);

    for person in [dina, eli] {
        let (status, refused) = f.check_in(submission(person)).await;
        assert_eq!(status, StatusCode::CONFLICT, "{refused}");
        assert_eq!(refused["message"], "Not currently enrolled");
    }
    assert!(rows(f.pool()).await.is_empty());
    assert!(audits(f.pool()).await.is_empty());
    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_009_unknown_lookup_returns_a_typed_not_found_for_the_visitor_handoff() {
    let f = Fixture::new().await;
    for (query, searched_type) in [
        ("PASS_NO:V-999", json!("PASS_NO")),
        ("Nobody Here", Value::Null),
        ("a", Value::Null),
    ] {
        assert_eq!(
            f.lookup(query).await,
            json!({
                "status": "not_found",
                "searched_type": searched_type,
                "message": "No matching Person found. Try again or register a walk-in Visitor.",
            })
        );
    }
    let (status, _) = f.check_in(submission(Uuid::new_v4())).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_009_lookup_caps_matches_and_never_hides_active_people() {
    let f = Fixture::new().await;
    for i in 0..MAX_MATCHES {
        // Sorts before the active people by name.
        insert_person(f.pool(), "student", &format!("A{i}"), "Aquino", "archived").await;
        insert_person(f.pool(), "student", &format!("B{i}"), "Aquino", "active").await;
    }
    let found = f.lookup("aquino").await;
    assert_eq!(person_ids(&found).len(), MAX_MATCHES);
    assert_eq!(found["truncated"], false);
    assert_eq!(found["inactive_matches"], MAX_MATCHES);
    insert_person(f.pool(), "student", "Zed", "Aquino", "active").await;
    let found = f.lookup("aquino").await;
    assert_eq!(person_ids(&found).len(), MAX_MATCHES);
    assert_eq!(found["truncated"], true);
    f.db.cleanup().await;
}

// ---------------------------------------------------------------------------
// Recording
// ---------------------------------------------------------------------------

#[tokio::test]
async fn fr_009_fr_006_nfr_005_manual_check_in_is_audited_published_and_undoable() {
    let f = Fixture::new().await;
    let mut sub = f.state.realtime.subscribe();

    let (status, recorded) = f.check_in(submission(f.ana)).await;
    assert_eq!(status, StatusCode::OK, "{recorded}");
    assert_eq!(recorded["outcome"], "checked_in");
    assert_eq!(recorded["prompt"], "Checked in");
    assert_eq!(recorded["full_name"], "Ana Santos");
    assert_eq!(recorded["reason"], "biometric_opt_out");
    assert_eq!(recorded["audit_reason"], "Biometric opt-out");
    assert_eq!(recorded["duplicate_confirmed"], false);
    assert_eq!(
        recorded["recorded_by"],
        json!({ "operator_id": f.guard_id, "username": "guard.one", "reauth_method": null })
    );

    let stored = rows(f.pool()).await;
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].status, "open");
    assert_eq!(stored[0].check_in_method, "manual");
    assert_eq!(stored[0].check_in_kiosk_id, Some(f.kiosk));
    assert_eq!(stored[0].check_in_operator_id, Some(f.guard_id));
    assert_eq!(stored[0].check_out_operator_id, None);
    assert!(!stored[0].offline_queued);

    let logged = audits(f.pool()).await;
    assert_eq!(logged.len(), 1);
    let (action, actor, entity, reason, before, after) = &logged[0];
    assert_eq!(action, "attendance.manual_check_in");
    assert_eq!(*actor, Some(f.guard_id));
    assert_eq!(json!(entity), recorded["record_id"]);
    assert_eq!(reason, "Biometric opt-out");
    assert_eq!(before["status"], Value::Null);
    assert_eq!(after["status"], "open");
    assert_eq!(after["check_in_method"], "manual");
    assert_eq!(after["check_in_operator_id"], json!(f.guard_id));
    assert_eq!(after["person_id"], json!(f.ana));
    assert_eq!(after["session_operator_id"], json!(f.guard_id));
    assert_eq!(after["duplicate_of"], Value::Null);

    let record_id: Uuid = serde_json::from_value(recorded["record_id"].clone()).unwrap();
    assert_eq!(
        next_event(&mut sub).await,
        (record_id, AttendanceChange::CheckedIn, "manual".to_owned())
    );

    // The returned token opens the standard 30 second Guard Undo window.
    let undo = &recorded["undo"];
    assert_eq!(undo["action"], "check_in");
    let expires_at: DateTime<Utc> = serde_json::from_value(undo["expires_at"].clone()).unwrap();
    let left = expires_at - Utc::now();
    assert!(left > TimeDelta::seconds(20) && left <= TimeDelta::seconds(30));
    let (status, undone) = f
        .post(
            UNDO_PATH,
            &f.cookie,
            json!({ "undo_token": undo["undo_token"], "reason": "wrong_person_matched" }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{undone}");
    assert_eq!(undone["record"]["record_id"], recorded["record_id"]);
    assert_eq!(rows(f.pool()).await[0].status, "voided");
    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_009_fr_006_manual_check_out_closes_a_face_session_and_undo_reopens_it() {
    let f = Fixture::new().await;
    // Seconds apart, so the test does not straddle the 04:00 rollover.
    sqlx::query("UPDATE institution_profile SET scan_cooldown_seconds = 1 WHERE id = 1")
        .execute(f.pool())
        .await
        .unwrap();
    f.scan(3).await;
    let (status, recorded) = f
        .check_in(json!({
            "person_id": f.ana, "reason": "other", "note": "  Camera glare  ",
        }))
        .await;
    assert_eq!(status, StatusCode::OK, "{recorded}");
    assert_eq!(recorded["outcome"], "checked_out");
    assert_eq!(recorded["audit_reason"], "Other: Camera glare");
    assert_eq!(recorded["undo"]["action"], "check_out");

    let stored = &rows(f.pool()).await[0];
    assert_eq!(stored.status, "closed");
    assert!(stored.time_out.unwrap() > stored.time_in);
    assert_eq!(stored.check_in_method, "face");
    assert_eq!(stored.check_in_operator_id, None);
    assert_eq!(stored.check_out_method.as_deref(), Some("manual"));
    assert_eq!(stored.check_out_kiosk_id, Some(f.kiosk));
    assert_eq!(stored.check_out_operator_id, Some(f.guard_id));

    let logged = audits(f.pool()).await;
    let (action, _, _, reason, before, after) = &logged[0];
    assert_eq!(action, "attendance.manual_check_out");
    assert_eq!(reason, "Other: Camera glare");
    assert_eq!(before["status"], "open");
    assert_eq!(after["status"], "closed");
    assert_eq!(after["check_out_operator_id"], json!(f.guard_id));

    let (status, undone) = f
        .post(
            UNDO_PATH,
            &f.cookie,
            json!({
                "undo_token": recorded["undo"]["undo_token"], "reason": "accidental_scan",
            }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{undone}");
    let stored = &rows(f.pool()).await[0];
    assert_eq!(stored.status, "open");
    assert_eq!(stored.check_out_operator_id, None);
    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_009_duplicate_inside_the_cooldown_warns_until_confirmed() {
    let f = Fixture::new().await;
    f.set_kiosk("mode", "check_in").await;
    assert_eq!(
        f.lookup(STUDENT_NO).await["matches"][0]["recent_duplicate"],
        Value::Null
    );
    let scan = f.scan(10).await;
    let mut sub = f.state.realtime.subscribe();

    // The lookup already shows it.
    let duplicate = f.lookup(STUDENT_NO).await["matches"][0]["recent_duplicate"].clone();
    assert_eq!(duplicate["last_action"], "check_in");
    assert_eq!(duplicate["cooldown_seconds"], 60);

    for body in [
        submission(f.ana),
        with(submission(f.ana), json!({ "confirm_duplicate": false })),
    ] {
        let (status, warning) = f.check_in(body).await;
        assert_eq!(status, StatusCode::CONFLICT, "{warning}");
        assert_eq!(
            warning,
            json!({
                "error": "duplicate_check_in",
                "message": "Already recorded just now",
                "recent_duplicate": duplicate,
            })
        );
    }
    assert_eq!(rows(f.pool()).await.len(), 1);
    assert!(audits(f.pool()).await.is_empty());
    assert!(f.state.undo_tokens.is_empty());
    assert_no_event(&mut sub).await;

    let (status, recorded) = f
        .check_in(with(
            submission(f.ana),
            json!({ "confirm_duplicate": true }),
        ))
        .await;
    assert_eq!(status, StatusCode::OK, "{recorded}");
    assert_eq!(recorded["outcome"], "checked_in");
    assert_eq!(recorded["duplicate_confirmed"], true);
    assert_eq!(recorded["guard_notice"]["notice"], "missed_checkout_marked");
    let stored = rows(f.pool()).await;
    assert_eq!(stored[0].status, "missed_checkout");
    assert_eq!(stored[1].status, "open");
    let logged = audits(f.pool()).await;
    let (_, _, _, _, before, after) = &logged[0];
    assert_eq!(after["duplicate_of"], duplicate);
    let replaced = scan.session().unwrap().record_id;
    assert_eq!(
        before["previous_session"],
        json!({ "record_id": replaced, "status": "open" })
    );
    assert_eq!(
        after["previous_session"],
        json!({ "record_id": replaced, "status": "missed_checkout" })
    );
    assert_eq!(
        next_event(&mut sub).await.1,
        AttendanceChange::MissedCheckout
    );
    assert_eq!(next_event(&mut sub).await.1, AttendanceChange::CheckedIn);
    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_009_cooldown_setting_drives_the_duplicate_warning_and_old_scans_pass() {
    let f = Fixture::new().await;
    f.scan(90).await;
    assert_eq!(
        f.lookup(STUDENT_NO).await["matches"][0]["recent_duplicate"],
        Value::Null
    );
    sqlx::query("UPDATE institution_profile SET scan_cooldown_seconds = 300 WHERE id = 1")
        .execute(f.pool())
        .await
        .unwrap();
    let found = f.lookup(STUDENT_NO).await;
    assert_eq!(
        found["matches"][0]["recent_duplicate"]["cooldown_seconds"],
        300
    );
    let (status, warning) = f.check_in(submission(f.ana)).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(warning["error"], "duplicate_check_in");
    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_009_concurrent_submissions_record_one_entry() {
    let f = Fixture::new().await;
    let taps: Vec<_> = (0..4)
        .map(|_| {
            let (app, cookie, body) = (f.app.clone(), f.cookie.clone(), submission(f.ana));
            tokio::spawn(async move {
                send(
                    &app,
                    request(
                        Method::POST,
                        MANUAL_CHECK_IN_PATH,
                        Some(&cookie),
                        Some(body),
                    ),
                )
                .await
                .0
            })
        })
        .collect();
    let mut statuses = Vec::new();
    for tap in taps {
        statuses.push(tap.await.unwrap());
    }
    statuses.sort();
    assert_eq!(statuses[0], StatusCode::OK);
    assert!(statuses[1..].iter().all(|s| *s == StatusCode::CONFLICT));
    assert_eq!(rows(f.pool()).await.len(), 1);
    assert_eq!(audits(f.pool()).await.len(), 1);
    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_009_check_out_mode_without_an_open_session_writes_nothing() {
    let f = Fixture::new().await;
    f.set_kiosk("mode", "check_out").await;
    let (status, refused) = f.check_in(submission(f.ana)).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(refused["error"], "conflict");
    assert_eq!(
        refused["message"],
        attendance::NO_ACTIVE_CHECK_IN_MESSAGE,
        "{refused}"
    );
    assert!(rows(f.pool()).await.is_empty());
    assert!(audits(f.pool()).await.is_empty());
    f.db.cleanup().await;
}

#[tokio::test]
async fn nfr_005_reason_is_mandatory_and_other_needs_a_note() {
    let f = Fixture::new().await;
    for note in [Value::Null, json!("   ")] {
        let (status, refused) = f
            .check_in(json!({ "person_id": f.ana, "reason": "other", "note": note }))
            .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(refused["message"], OTHER_NEEDS_NOTE_MESSAGE);
    }
    for body in [
        json!({ "person_id": f.ana }),
        json!({ "person_id": f.ana, "reason": "late" }),
    ] {
        let (status, _) = f.check_in(body).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    }
    assert!(rows(f.pool()).await.is_empty());
    f.db.cleanup().await;
}

#[tokio::test]
async fn nfr_005_failed_audit_write_rolls_the_manual_check_in_back() {
    let f = Fixture::new().await;
    let mut sub = f.state.realtime.subscribe();
    sqlx::raw_sql(
        "CREATE FUNCTION fail_audit() RETURNS trigger LANGUAGE plpgsql AS $$
         BEGIN RAISE EXCEPTION 'audit down'; END; $$;
         CREATE TRIGGER fail_manual_audit BEFORE INSERT ON audit_log
         FOR EACH ROW EXECUTE FUNCTION fail_audit();",
    )
    .execute(f.pool())
    .await
    .unwrap();
    let (status, _) = f.check_in(submission(f.ana)).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert!(rows(f.pool()).await.is_empty());
    assert!(f.state.undo_tokens.is_empty());
    assert_no_event(&mut sub).await;
    f.db.cleanup().await;
}

// ---------------------------------------------------------------------------
// Authorization
// ---------------------------------------------------------------------------

#[tokio::test]
async fn nfr_002_unattended_kiosk_needs_reauthentication_for_lookup_and_check_in() {
    let f = Fixture::new().await;
    f.set_kiosk("lock_mode", "unattended").await;
    let lookup = json!({ "query": STUDENT_NO });

    for (path, body) in [
        (LOOKUP_PATH, lookup.clone()),
        (MANUAL_CHECK_IN_PATH, submission(f.ana)),
    ] {
        let (status, refused) = f.post(path, &f.cookie, body.clone()).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
        assert_eq!(refused["message"], RAIL_REAUTH_REQUIRED_MESSAGE);
        let (status, refused) = f
            .post(path, &f.cookie, with(body, json!({ "pin": "112233" })))
            .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        assert_eq!(refused["error"], "reauth_failed");
    }
    // A bad request is refused before it spends a lockout attempt.
    let attempts = lockout_state(f.pool(), f.guard_id).await.0;
    let (status, _) = f
        .check_in(json!({ "person_id": f.ana, "reason": "other", "pin": "112233" }))
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(lockout_state(f.pool(), f.guard_id).await.0, attempts);
    assert!(rows(f.pool()).await.is_empty());

    let (status, found) = f
        .post(LOOKUP_PATH, &f.cookie, with(lookup, json!({ "pin": PIN })))
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(person_ids(&found), [f.ana]);

    // A different Guard steps up, and the record and Audit Log name them.
    let (status, recorded) = f
        .check_in(with(
            submission(f.ana),
            json!({ "username": "guard.two", "password": OTHER_PASSWORD }),
        ))
        .await;
    assert_eq!(status, StatusCode::OK, "{recorded}");
    assert_eq!(recorded["recorded_by"]["username"], "guard.two");
    assert_eq!(recorded["recorded_by"]["reauth_method"], "password");
    assert_eq!(
        rows(f.pool()).await[0].check_in_operator_id,
        Some(f.other_guard_id)
    );
    let logged = audits(f.pool()).await;
    assert_eq!(logged[0].1, Some(f.other_guard_id));
    assert_eq!(logged[0].5["reauth_method"], "password");
    assert_eq!(logged[0].5["session_operator_id"], json!(f.guard_id));
    f.db.cleanup().await;
}

#[tokio::test]
async fn nfr_002_lookup_and_check_in_need_a_kiosk_session_and_the_permission() {
    let f = Fixture::new().await;
    let limited = insert_operator(f.pool(), "guard.three", "guard", GUARD_PASSWORD).await;
    sqlx::query(
        r#"UPDATE operators SET permissions = '{"kiosk.manual_check_in": false}' WHERE id = $1"#,
    )
    .bind(limited)
    .execute(f.pool())
    .await
    .unwrap();
    let gate_b = create_kiosk(f.pool(), "Gate B").await;
    let limited_cookie = kiosk_session_cookie(f.pool(), limited, gate_b).await;
    let (dashboard, _) = sign_in(&f.app, "guard.one", GUARD_PASSWORD).await;

    for (path, body) in [
        (LOOKUP_PATH, json!({ "query": STUDENT_NO })),
        (MANUAL_CHECK_IN_PATH, submission(f.ana)),
    ] {
        let anonymous = request(Method::POST, path, None, Some(body.clone()));
        assert_eq!(send(&f.app, anonymous).await.0, StatusCode::UNAUTHORIZED);
        for cookie in [&dashboard, &limited_cookie] {
            let (status, _) = f.post(path, cookie, body.clone()).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
        }
        // Re-authenticating as an Operator without the permission fails too.
        let reauth = json!({ "username": "guard.three", "password": GUARD_PASSWORD });
        let (status, _) = f.post(path, &f.cookie, with(body, reauth)).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
    }
    assert!(rows(f.pool()).await.is_empty());
    f.db.cleanup().await;
}

// ---------------------------------------------------------------------------
// Reusable transaction step
// ---------------------------------------------------------------------------

#[tokio::test]
async fn fr_009_nfr_005_record_manual_in_keeps_captured_time_and_mode_for_replay() {
    let f = Fixture::new().await;
    let reason = ManualReason::new(ManualReasonCode::OfflineCapture, None).unwrap();
    let captured = Utc::now() - TimeDelta::minutes(5);
    let entry = ManualEntry {
        person_id: f.ana,
        kiosk_id: f.kiosk,
        mode: KioskMode::CheckIn,
        recorded_at: captured,
        operator_id: f.guard_id,
        reason: &reason,
        allow_duplicate: false,
        offline_queued: true,
        audit_context: json!({ "client_entry_id": Uuid::nil() }),
    };

    // Nothing survives the caller's rollback.
    let mut tx = f.pool().begin().await.unwrap();
    let outcome = manual_checkin::record_manual_in(&mut tx, &entry)
        .await
        .unwrap();
    assert!(matches!(outcome, ManualOutcome::Recorded(_)));
    tx.rollback().await.unwrap();
    assert!(rows(f.pool()).await.is_empty());
    assert!(audits(f.pool()).await.is_empty());

    let mut tx = f.pool().begin().await.unwrap();
    manual_checkin::record_manual_in(&mut tx, &entry)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let stored = &rows(f.pool()).await[0];
    assert!(stored.offline_queued);
    assert_eq!(
        stored.time_in.timestamp_micros(),
        captured.timestamp_micros()
    );
    let logged = audits(f.pool()).await;
    assert_eq!(logged[0].3, "Offline capture");
    assert_eq!(logged[0].5["offline_queued"], true);
    assert_eq!(logged[0].5["client_entry_id"], json!(Uuid::nil()));

    // An entry older than the latest one is a conflict, even when duplicates
    // are allowed, and writes nothing.
    for allow_duplicate in [false, true] {
        let late = ManualEntry {
            recorded_at: captured - TimeDelta::minutes(2),
            mode: KioskMode::CheckOut,
            allow_duplicate,
            ..entry.clone()
        };
        let mut tx = f.pool().begin().await.unwrap();
        let err = manual_checkin::record_manual_in(&mut tx, &late)
            .await
            .unwrap_err();
        assert!(matches!(
            err,
            ManualEntryError::Attendance(AttendanceError::OutOfOrder { .. })
        ));
        tx.commit().await.unwrap();
    }
    assert_eq!(rows(f.pool()).await.len(), 1);
    assert_eq!(audits(f.pool()).await.len(), 1);
    f.db.cleanup().await;
}
