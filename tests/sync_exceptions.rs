//! Offline Sync Exceptions list and resolution tests against a real PostgreSQL
//! and `pgvector` server (FR-010, NFR-002, NFR-003, NFR-004, NFR-005). Every
//! name and number is made up.

mod common;

use std::time::Duration;

use axum::Router;
use axum::http::{Method, StatusCode};
use chrono::{DateTime, TimeDelta, Utc};
use common::TestDb;
use common::operators::{
    audit_rows, create_kiosk, insert_operator, kiosk_session_cookie, lockout_state, request, send,
    sign_in, store_pin,
};
use facerecog::realtime::bus::{Received, Subscription};
use facerecog::sync_exceptions::list::LIST_PATH;
use facerecog::sync_exceptions::replay::REPLAY_PATH;
use facerecog::sync_exceptions::resolve_match::LOOKUP_PATH;
use facerecog::{AppState, router};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const PASSWORD: &str = "copper kettle meadow 42";
const GUARD_PIN: &str = "480317";
/// No real learner has this `LRN`.
const LRN: &str = "000000000142";
const STUDENT_NO: &str = "2026-00142";
/// `STUDENT_NO` with a typed letter O.
const MISTYPED: &str = "2026-0O142";
const PHONE: &str = "09171234567";
const DATE_OF_BIRTH: &str = "2011-05-17";

struct Fixture {
    db: TestDb,
    state: AppState,
    app: Router,
    guard_id: Uuid,
    admin_id: Uuid,
    kiosk: Uuid,
    other_kiosk: Uuid,
    /// `Guard` sessions on the two `Kiosks`.
    guard: String,
    other_guard: String,
    /// `Admin` dashboard session.
    admin: String,
    /// Active `Student` Ana Santos with an `LRN` and a `STUDENT_NO`.
    ana: Uuid,
    now: DateTime<Utc>,
}

impl Fixture {
    async fn new() -> Self {
        let db = TestDb::migrated().await;
        let pool = db.pool.clone();
        // The operational day began 23 hours ago, whenever the test runs.
        sqlx::raw_sql(
            "UPDATE institution_profile SET school_timezone = 'UTC',
             day_rollover_time = (now() AT TIME ZONE 'UTC' + interval '1 hour')::time",
        )
        .execute(&pool)
        .await
        .unwrap();
        let guard_id = insert_operator(&pool, "guard.one", "guard", PASSWORD).await;
        let other_id = insert_operator(&pool, "guard.two", "guard", PASSWORD).await;
        let admin_id = insert_operator(&pool, "admin.one", "admin", PASSWORD).await;
        let kiosk = create_kiosk(&pool, "Gate A").await;
        let other_kiosk = create_kiosk(&pool, "Gate B").await;
        let guard = kiosk_session_cookie(&pool, guard_id, kiosk).await;
        let other_guard = kiosk_session_cookie(&pool, other_id, other_kiosk).await;
        let ana = insert_person(&pool, "student", "Ana", "active").await;
        add_identifier(&pool, ana, "LRN", LRN).await;
        add_identifier(&pool, ana, "STUDENT_NO", STUDENT_NO).await;
        let state = AppState::new(pool);
        let dist = std::env::temp_dir().join("facerecog-sync-exception-tests-no-spa");
        let app = router(state.clone(), &dist);
        let (admin, _) = sign_in(&app, "admin.one", PASSWORD).await;
        Self {
            db,
            state,
            app,
            guard_id,
            admin_id,
            kiosk,
            other_kiosk,
            guard,
            other_guard,
            admin,
            ana,
            now: Utc::now(),
        }
    }

    fn pool(&self) -> &PgPool {
        &self.db.pool
    }

    async fn post(&self, cookie: &str, path: &str, body: Value) -> (StatusCode, Value) {
        let request = request(Method::POST, path, Some(cookie), Some(body));
        let (status, _, body) = send(&self.app, request).await;
        (status, body)
    }

    async fn list(&self, cookie: &str, query: &str) -> (StatusCode, Value) {
        let path = format!("{LIST_PATH}{query}");
        let request = request(Method::GET, &path, Some(cookie), None);
        let (status, _, body) = send(&self.app, request).await;
        (status, body)
    }

    async fn resolve(
        &self,
        cookie: &str,
        id: Uuid,
        action: &str,
        body: Value,
    ) -> (StatusCode, Value) {
        self.post(cookie, &format!("{LIST_PATH}/{id}/{action}"), body)
            .await
    }

    /// Replays `entry` from the `Kiosk` of `cookie`, expects it to park, and
    /// returns the exception id.
    async fn park(&self, cookie: &str, entry: Value) -> Uuid {
        let body = json!({ "client_sent_at": Utc::now(), "entries": [entry] });
        let (status, body) = self.post(cookie, REPLAY_PATH, body).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["results"][0]["status"], "parked", "{body}");
        parse(&body["results"][0]["exception_id"])
    }

    /// A queued `Manual Check-In` with a mistyped `STUDENT_NO`.
    fn manual(&self, minutes_ago: i64) -> Value {
        json!({
            "client_entry_id": Uuid::new_v4(),
            "kind": "manual_check_in",
            "queued_at": self.now - TimeDelta::minutes(minutes_ago),
            "mode": "check_in",
            "identifier_type": "STUDENT_NO",
            "identifier_value": MISTYPED,
            "reason": "offline_capture",
        })
    }

    /// A queued walk-in with a contact number that is too short.
    fn visitor(&self, minutes_ago: i64) -> Value {
        json!({
            "client_entry_id": Uuid::new_v4(),
            "kind": "walk_in_visitor",
            "queued_at": self.now - TimeDelta::minutes(minutes_ago),
            "mode": "auto",
            "given_name": "Cara", "family_name": "Reyes", "contact_number": "12",
            "is_minor": false, "sex": "female", "visit_purpose": "Enrollment inquiry",
            "visit_host": "Registrar office", "pass_no": "V-014",
        })
    }

    async fn exception(&self, id: Uuid) -> Value {
        sqlx::query_scalar("SELECT to_jsonb(e) FROM offline_sync_exceptions AS e WHERE id = $1")
            .bind(id)
            .fetch_one(self.pool())
            .await
            .unwrap()
    }

    async fn records(&self) -> Vec<Value> {
        sqlx::query_scalar("SELECT to_jsonb(a) FROM attendance_records AS a ORDER BY time_in")
            .fetch_all(self.pool())
            .await
            .unwrap()
    }

    async fn count(&self, sql: &'static str) -> i64 {
        sqlx::query_scalar(sql)
            .fetch_one(self.pool())
            .await
            .unwrap()
    }

    /// Every row a resolution can write, as text.
    async fn written(&self) -> String {
        let rows: Vec<String> = sqlx::query_scalar(
            "SELECT to_jsonb(a)::text FROM attendance_records AS a
             UNION ALL SELECT to_jsonb(r)::text FROM offline_replay_receipts AS r
             UNION ALL SELECT to_jsonb(e)::text FROM offline_sync_exceptions AS e
             UNION ALL SELECT to_jsonb(p)::text FROM people AS p
             UNION ALL SELECT to_jsonb(i)::text FROM person_identifiers AS i
             UNION ALL SELECT to_jsonb(l)::text FROM audit_log AS l
             ORDER BY 1",
        )
        .fetch_all(self.pool())
        .await
        .unwrap();
        rows.join("\n")
    }

    async fn set_unattended(&self) {
        sqlx::query("UPDATE kiosks SET lock_mode = 'unattended'")
            .execute(self.pool())
            .await
            .unwrap();
    }

    async fn toggle(&self, operator: Uuid, key: &str, granted: bool) {
        sqlx::query(
            "UPDATE operators SET permissions = jsonb_build_object($2::text, $3) WHERE id = $1",
        )
        .bind(operator)
        .bind(key)
        .bind(granted)
        .execute(self.pool())
        .await
        .unwrap();
    }
}

fn with(mut base: Value, extra: Value) -> Value {
    if let (Some(base), Value::Object(extra)) = (base.as_object_mut(), extra) {
        base.extend(extra);
    }
    base
}

fn fix_id() -> Value {
    json!({ "edit": { "identifier_value": STUDENT_NO } })
}

async fn insert_person(pool: &PgPool, kind: &str, given: &str, status: &str) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO people (person_type, given_name, family_name, status, archived_at,
                             date_of_birth, contact_info)
         VALUES ($1, $2, 'Santos', $3, CASE WHEN $3 = 'archived' THEN now() END, $4::date, $5)
         RETURNING id",
    )
    .bind(kind)
    .bind(given)
    .bind(status)
    .bind(DATE_OF_BIRTH)
    .bind(PHONE)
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

fn parse<T: serde::de::DeserializeOwned>(value: &Value) -> T {
    serde_json::from_value(value.clone()).unwrap()
}

fn ids(body: &Value) -> Vec<Uuid> {
    body["exceptions"]
        .as_array()
        .unwrap_or_else(|| panic!("no exceptions in {body}"))
        .iter()
        .map(|exception| parse(&exception["id"]))
        .collect()
}

fn assert_private(body: &Value) {
    let text = body.to_string();
    for private in [LRN, PHONE, DATE_OF_BIRTH, "date_of_birth", "\"LRN\""] {
        assert!(!text.contains(private), "{private} in {text}");
    }
}

async fn next_event(sub: &mut Subscription) -> (String, Value) {
    match tokio::time::timeout(Duration::from_secs(5), sub.recv()).await {
        Ok(Received::Event(published)) => {
            let event: Value = serde_json::from_str(&published.json).unwrap();
            (parse(&event["type"]), event["payload"].clone())
        }
        other => panic!("expected an event, got {other:?}"),
    }
}

async fn assert_no_event(sub: &mut Subscription) {
    if let Ok(received) = tokio::time::timeout(Duration::from_millis(200), sub.recv()).await {
        panic!("expected no realtime event, got {received:?}");
    }
}

// ---------------------------------------------------------------------------
// List
// ---------------------------------------------------------------------------

#[tokio::test]
async fn fr_010_nfr_002_guard_lists_their_kiosk_and_admin_lists_the_campus() {
    let f = Fixture::new().await;
    let late = f.park(&f.guard, f.manual(30)).await;
    let early = f.park(&f.guard, f.visitor(60)).await;
    let elsewhere = f.park(&f.other_guard, f.manual(45)).await;

    // In the order they were captured, not the order they arrived.
    let (status, body) = f.list(&f.guard, "").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(ids(&body), [early, late]);
    assert_eq!(body["pending_count"], 2);
    assert_eq!(body["truncated"], false);
    let own = format!("?kiosk_id={}", f.kiosk);
    assert_eq!(ids(&f.list(&f.guard, &own).await.1), [early, late]);
    let other = format!("?kiosk_id={}", f.other_kiosk);
    assert_eq!(f.list(&f.guard, &other).await.0, StatusCode::FORBIDDEN);

    let (_, body) = f.list(&f.admin, "").await;
    assert_eq!(ids(&body), [early, elsewhere, late]);
    assert_eq!(body["pending_count"], 3);
    let shown = &body["exceptions"][2];
    assert_eq!(shown["kiosk_name"], "Gate A");
    assert_eq!(shown["entry_kind"], "manual_check_in");
    assert_eq!(shown["status"], "pending");
    assert_eq!(shown["failure_code"], "person_not_found");
    assert_eq!(shown["failure_message"], "No Person has this identifier.");
    assert_eq!(shown["entry"]["identifier_value"], MISTYPED);
    assert_eq!(shown["resolution"], Value::Null);
    let (_, body) = f.list(&f.admin, &other).await;
    assert_eq!(ids(&body), [elsewhere]);
    assert_eq!(body["pending_count"], 1);

    // Settled ones leave the default list and stay reachable.
    let (status, body) = f
        .resolve(&f.guard, late, "dismiss", json!({ "reason": "Test entry" }))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(ids(&f.list(&f.guard, "").await.1), [early]);
    let (_, body) = f.list(&f.guard, "?status=dismissed").await;
    assert_eq!(ids(&body), [late]);
    assert_eq!(body["pending_count"], 1);
    assert_eq!(body["exceptions"][0]["resolution"]["note"], "Test entry");
    assert!(ids(&f.list(&f.guard, "?status=resolved").await.1).is_empty());
    let (_, body) = f.list(&f.admin, "?status=all").await;
    assert_eq!(ids(&body), [early, elsewhere, late]);
    let (status, _) = f.list(&f.admin, "?status=open").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    f.db.cleanup().await;
}

#[tokio::test]
async fn nfr_002_only_an_admin_dashboard_or_a_permitted_kiosk_session_gets_in() {
    let f = Fixture::new().await;
    let registrar = insert_operator(f.pool(), "registrar.one", "registrar", PASSWORD).await;
    let id = f.park(&f.guard, f.manual(30)).await;
    let before = f.written().await;

    let calls = [
        ("retry", fix_id()),
        ("match", json!({ "person_id": f.ana })),
        ("dismiss", json!({ "reason": "Test entry" })),
    ];
    let (registrar_cookie, _) = sign_in(&f.app, "registrar.one", PASSWORD).await;
    let (guard_dashboard, _) = sign_in(&f.app, "guard.one", PASSWORD).await;
    // Signing in writes no Audit Log entry, so `before` still holds.
    f.toggle(registrar, "kiosk.manual_check_in", true).await;
    for cookie in [&registrar_cookie, &guard_dashboard] {
        assert_eq!(f.list(cookie, "").await.0, StatusCode::FORBIDDEN);
        let lookup = json!({ "query": STUDENT_NO });
        let (status, _) = f.post(cookie, LOOKUP_PATH, lookup).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        for (action, body) in &calls {
            let (status, _) = f.resolve(cookie, id, action, body.clone()).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{action}");
        }
    }

    // A Guard on another Kiosk, whatever the request says.
    for (action, body) in &calls {
        let (status, refused) = f.resolve(&f.other_guard, id, action, body.clone()).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{action}");
        assert_eq!(refused["error"], "forbidden");
        let (status, _) = f
            .resolve(&f.guard, Uuid::new_v4(), action, body.clone())
            .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{action}");
        let path = format!("{LIST_PATH}/{id}/{action}");
        let anonymous = request(Method::POST, &path, None, Some(body.clone()));
        assert_eq!(send(&f.app, anonymous).await.0, StatusCode::UNAUTHORIZED);
    }

    // An Admin who activated a Kiosk acts for that Kiosk only.
    let admin_kiosk = kiosk_session_cookie(f.pool(), f.admin_id, f.other_kiosk).await;
    assert!(ids(&f.list(&admin_kiosk, "").await.1).is_empty());
    let (status, _) = f.resolve(&admin_kiosk, id, "retry", fix_id()).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    f.toggle(f.guard_id, "kiosk.manual_check_in", false).await;
    assert_eq!(f.list(&f.guard, "").await.0, StatusCode::FORBIDDEN);
    for (action, body) in &calls {
        let (status, _) = f.resolve(&f.guard, id, action, body.clone()).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{action}");
    }
    assert_eq!(f.written().await, before);
    f.db.cleanup().await;
}

#[tokio::test]
async fn nfr_003_list_hides_lrn_contact_number_and_sex() {
    let f = Fixture::new().await;
    // Nobody known has this number, so replay could not tell it is an LRN.
    let unknown = "000000000999";
    for value in [unknown, "0000-0000-0999"] {
        let entry = with(
            f.manual(60),
            json!({ "identifier_value": value, "note": format!("or {unknown}") }),
        );
        f.park(&f.guard, entry).await;
    }
    let entry = with(
        f.visitor(50),
        json!({ "contact_number": PHONE, "given_name": " " }),
    );
    f.park(&f.guard, entry).await;

    for cookie in [&f.guard, &f.admin] {
        let (_, body) = f.list(cookie, "").await;
        assert_private(&body);
        let text = body.to_string();
        assert!(
            !text.contains(unknown) && !text.contains("0000-0000"),
            "{text}"
        );
        assert!(!text.contains("female"), "{text}");
        assert_eq!(ids(&body).len(), 3);
        for manual in &body["exceptions"].as_array().unwrap()[..2] {
            assert_eq!(manual["entry"]["identifier_value"], "********0999");
            assert_eq!(manual["entry"]["note"], "or ********0999");
        }
        let visitor = &body["exceptions"][2]["entry"];
        assert_eq!(visitor["contact_last_four"], "4567");
        assert_eq!(visitor["family_name"], "Reyes");
        assert_eq!(visitor["pass_no"], "V-014");
    }
    f.db.cleanup().await;
}

// ---------------------------------------------------------------------------
// Edit and retry
// ---------------------------------------------------------------------------

#[tokio::test]
async fn fr_010_nfr_005_edited_entry_is_recorded_audited_and_announced() {
    let f = Fixture::new().await;
    let entry = f.manual(90);
    let id = f.park(&f.guard, entry.clone()).await;
    let mut sub = f.state.realtime.subscribe();

    let body = with(fix_id(), json!({ "note": " Letter O for zero " }));
    let (status, body) = f.resolve(&f.guard, id, "retry", body).await;

    assert_eq!(status, StatusCode::OK, "{body}");
    assert_private(&body);
    let records = f.records().await;
    assert_eq!(records.len(), 1);
    assert_eq!(records[0]["person_id"], json!(f.ana));
    assert_eq!(records[0]["offline_queued"], true);
    assert_eq!(records[0]["check_in_kiosk_id"], json!(f.kiosk));
    assert_eq!(records[0]["check_in_operator_id"], json!(f.guard_id));
    let captured: DateTime<Utc> = parse(&entry["queued_at"]);
    let time_in: DateTime<Utc> = parse(&records[0]["time_in"]);
    assert_eq!(time_in.timestamp_micros(), captured.timestamp_micros());

    assert_eq!(body["attendance"]["record_id"], records[0]["id"]);
    assert_eq!(body["attendance"]["outcome"], "checked_in");
    assert_eq!(body["attendance"]["full_name"], "Ana Santos");
    assert_eq!(body["resolved_by"]["username"], "guard.one");
    assert_eq!(body["exception"]["status"], "resolved");
    let resolution = &body["exception"]["resolution"];
    assert_eq!(resolution["note"], "Letter O for zero");
    assert_eq!(resolution["attendance_record_id"], records[0]["id"]);
    assert_eq!(resolution["resolved_by"]["operator_id"], json!(f.guard_id));

    let stored = f.exception(id).await;
    assert_eq!(stored["status"], "resolved");
    assert_ne!(stored["resolved_at"], Value::Null);
    assert_eq!(stored["resolved_by_operator_id"], json!(f.guard_id));
    assert_eq!(stored["resolution_note"], "Letter O for zero");
    assert_eq!(stored["resolved_attendance_record_id"], records[0]["id"]);
    // What was queued stays as evidence.
    assert_eq!(stored["payload"]["identifier_value"], MISTYPED);

    let audits = audit_rows(f.pool()).await;
    let actions: Vec<&str> = audits.iter().map(|row| row.0.as_str()).collect();
    assert_eq!(
        actions,
        [
            "offline_sync.exception_parked",
            "attendance.manual_check_in",
            "offline_sync.exception_retried"
        ]
    );
    assert_eq!(audits[1].5["sync_exception_id"], json!(id));
    let (_, actor, entity, reason, before, after) = &audits[2];
    assert_eq!(*actor, Some(f.guard_id));
    assert_eq!(*entity, Some(id.to_string()));
    assert_eq!(reason, "Letter O for zero");
    assert_eq!(before["status"], "pending");
    assert_eq!(before["failure_code"], "person_not_found");
    assert_eq!(after["status"], "resolved");
    assert_eq!(after["resolution"], "retry");
    assert_eq!(after["attendance_record_id"], records[0]["id"]);
    assert_eq!(after["edited_fields"], json!(["identifier_value"]));
    let logged = format!("{audits:?}");
    for private in ["Ana", STUDENT_NO, MISTYPED, LRN] {
        assert!(!logged.contains(private), "{private} in {logged}");
    }

    let (name, payload) = next_event(&mut sub).await;
    assert_eq!(name, "attendance_updated");
    assert_eq!(payload["record"]["id"], records[0]["id"]);
    let (name, payload) = next_event(&mut sub).await;
    assert_eq!(name, "sync_exception_resolved");
    assert_eq!(payload["exception_id"], json!(id));
    assert_eq!(payload["kiosk_name"], "Gate A");
    assert_eq!(payload["status"], "resolved");
    assert_eq!(payload["pending_count"], 0);
    assert_no_event(&mut sub).await;

    // The Kiosk may still send the entry again after a lost response. The
    // exception answers, because no receipt exists.
    let batch = json!({ "client_sent_at": Utc::now(), "entries": [entry] });
    let (_, body) = f.post(&f.guard, REPLAY_PATH, batch).await;
    assert_eq!(body["results"][0]["status"], "already_parked");
    assert_eq!(
        f.count("SELECT count(*) FROM offline_replay_receipts")
            .await,
        0
    );
    assert_eq!(f.records().await.len(), 1);
    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_010_failed_retry_writes_nothing_and_stays_pending() {
    let f = Fixture::new().await;
    let archived = insert_person(f.pool(), "student", "Ben", "archived").await;
    add_identifier(f.pool(), archived, "STUDENT_NO", "2026-00200").await;
    let id = f.park(&f.guard, f.manual(90)).await;
    let walk_in = f.park(&f.guard, f.visitor(80)).await;
    let before = f.written().await;
    let mut sub = f.state.realtime.subscribe();

    let conflict = StatusCode::CONFLICT;
    let invalid = StatusCode::UNPROCESSABLE_ENTITY;
    for (id, edit, status, error, failure_code) in [
        (
            id,
            json!({}),
            conflict,
            "entry_not_recorded",
            "person_not_found",
        ),
        (
            id,
            json!({ "identifier_value": "2026-00200" }),
            conflict,
            "entry_not_recorded",
            "person_not_active",
        ),
        (
            id,
            json!({ "identifier_value": STUDENT_NO, "reason": "other" }),
            invalid,
            "entry_not_recorded",
            "invalid_entry",
        ),
        (
            walk_in,
            json!({ "contact_number": "123" }),
            invalid,
            "entry_not_recorded",
            "invalid_entry",
        ),
        (
            id,
            json!({ "identifier_type": "LRN", "identifier_value": LRN }),
            invalid,
            "lrn_not_allowed",
            "",
        ),
        // Ana's LRN typed as another number.
        (
            id,
            json!({ "identifier_value": LRN }),
            invalid,
            "lrn_not_allowed",
            "",
        ),
        (
            id,
            json!({ "identifier_type": null, "identifier_value": "Ana Santos" }),
            invalid,
            "unsupported_identifier",
            "",
        ),
        (
            id,
            json!({ "mode": "check_out" }),
            invalid,
            "validation",
            "",
        ),
        (id, json!({ "pass_no": "V-020" }), invalid, "validation", ""),
    ] {
        let label = edit.to_string();
        let (actual, body) = f
            .resolve(&f.guard, id, "retry", json!({ "edit": edit }))
            .await;
        assert_eq!(actual, status, "{label}: {body}");
        assert_eq!(body["error"], error, "{label}");
        assert_eq!(
            body["failure_code"].as_str().unwrap_or(""),
            failure_code,
            "{label}"
        );
        if failure_code == "person_not_active" {
            assert_eq!(body["message"], "Not currently enrolled");
        }
        assert_private(&body);
        assert_eq!(f.written().await, before, "{label}");
    }
    assert_no_event(&mut sub).await;

    // It can still be resolved.
    let (status, body) = f.resolve(&f.guard, id, "retry", fix_id()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_010_walk_in_retry_registers_the_visitor_and_needs_their_permission() {
    let f = Fixture::new().await;
    let id = f.park(&f.guard, f.visitor(90)).await;
    let edit = json!({ "edit": { "contact_number": PHONE, "pass_no": "V-020" } });

    f.toggle(f.guard_id, "kiosk.visitor_register", false).await;
    let before = f.written().await;
    let (status, _) = f.resolve(&f.guard, id, "retry", edit.clone()).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(f.written().await, before);

    // An Admin resolves it from the dashboard, for the Kiosk that queued it.
    let (status, body) = f.resolve(&f.admin, id, "retry", edit).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_private(&body);
    assert_eq!(body["attendance"]["full_name"], "Cara Reyes");
    let records = f.records().await;
    assert_eq!(records[0]["pass_no"], "V-020");
    assert_eq!(records[0]["check_in_kiosk_id"], json!(f.kiosk));
    assert_eq!(records[0]["check_in_operator_id"], json!(f.admin_id));
    let audits = audit_rows(f.pool()).await;
    let last = audits.last().unwrap();
    assert_eq!(last.1, Some(f.admin_id));
    assert_eq!(
        last.5["edited_fields"],
        json!(["contact_number", "pass_no"])
    );
    let logged = format!("{audits:?}");
    for private in ["Cara", "Reyes", PHONE] {
        assert!(!logged.contains(private), "{private} in {logged}");
    }
    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_010_reviewed_clock_skew_is_recorded_unless_the_time_is_impossible() {
    let f = Fixture::new().await;
    let skewed = async |entry: Value| {
        let sent_at = Utc::now() + TimeDelta::minutes(10);
        let body = json!({ "client_sent_at": sent_at, "entries": [entry] });
        let (_, body) = f.post(&f.guard, REPLAY_PATH, body).await;
        assert_eq!(body["results"][0]["failure_code"], "clock_skew");
        parse::<Uuid>(&body["results"][0]["exception_id"])
    };
    let future = skewed(f.manual(-10)).await;
    let ancient = skewed(with(
        f.manual(0),
        json!({ "queued_at": "1970-01-01T00:03:00Z" }),
    ))
    .await;
    let plausible = skewed(f.manual(60)).await;

    for id in [future, ancient] {
        let person = json!({ "person_id": f.ana });
        for (action, body) in [("retry", fix_id()), ("match", person)] {
            let (status, body) = f.resolve(&f.guard, id, action, body).await;
            assert_eq!(status, StatusCode::CONFLICT, "{body}");
            assert_eq!(body["failure_code"], "clock_skew");
        }
        let reason = json!({ "reason": "The clock was wrong" });
        let (status, _) = f.resolve(&f.guard, id, "dismiss", reason).await;
        assert_eq!(status, StatusCode::OK);
    }
    let (status, body) = f.resolve(&f.guard, plausible, "retry", fix_id()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(f.records().await.len(), 1);
    f.db.cleanup().await;
}

// ---------------------------------------------------------------------------
// Match
// ---------------------------------------------------------------------------

#[tokio::test]
async fn fr_010_nfr_005_match_records_the_entry_for_an_active_person_only() {
    let f = Fixture::new().await;
    let id = f.park(&f.other_guard, f.manual(90)).await;
    let walk_in = f.park(&f.other_guard, f.visitor(80)).await;
    let mut blocked = Vec::new();
    for (given, status) in [("Ben", "archived"), ("Dan", "inactive")] {
        blocked.push(insert_person(f.pool(), "student", given, status).await);
    }
    let before = f.written().await;

    for person in blocked {
        let body = json!({ "person_id": person });
        let (status, body) = f.resolve(&f.admin, id, "match", body).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(body["error"], "entry_not_recorded");
        assert_eq!(body["failure_code"], "person_not_active");
        assert_eq!(body["message"], "Not currently enrolled");
    }
    for (id, person, code) in [
        (id, Uuid::new_v4(), "person_not_found"),
        (walk_in, f.ana, "not_a_visitor"),
    ] {
        let body = json!({ "person_id": person });
        let (status, body) = f.resolve(&f.admin, id, "match", body).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(body["failure_code"], code);
    }
    assert_eq!(f.written().await, before);

    let mut sub = f.state.realtime.subscribe();
    let body = json!({ "person_id": f.ana });
    let (status, body) = f.resolve(&f.admin, id, "match", body).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_private(&body);
    assert_eq!(body["attendance"]["person_id"], json!(f.ana));
    assert_eq!(body["resolved_by"]["operator_id"], json!(f.admin_id));
    let records = f.records().await;
    assert_eq!(records.len(), 1);
    // The Kiosk that captured it, not the Admin's dashboard.
    assert_eq!(records[0]["check_in_kiosk_id"], json!(f.other_kiosk));
    assert_eq!(f.exception(id).await["status"], "resolved");

    let audits = audit_rows(f.pool()).await;
    let (action, actor, entity, reason, before, after) = audits.last().unwrap();
    assert_eq!(action, "offline_sync.exception_matched");
    assert_eq!(*actor, Some(f.admin_id));
    assert_eq!(*entity, Some(id.to_string()));
    assert_eq!(reason, "Offline entry matched to an existing Person");
    assert_eq!(before["status"], "pending");
    assert_eq!(after["resolution"], "match");
    assert_eq!(after["person_id"], json!(f.ana));
    assert_eq!(after["attendance_record_id"], records[0]["id"]);
    assert_eq!(next_event(&mut sub).await.0, "attendance_updated");
    assert_eq!(next_event(&mut sub).await.1["pending_count"], 1);
    f.db.cleanup().await;
}

#[tokio::test]
async fn nfr_003_match_lookup_never_returns_an_lrn() {
    let f = Fixture::new().await;
    insert_person(f.pool(), "student", "Ben", "archived").await;
    for cookie in [&f.admin, &f.guard] {
        for query in [LRN, &format!("LRN:{LRN}"), STUDENT_NO, "ana santos"] {
            let (status, body) = f.post(cookie, LOOKUP_PATH, json!({ "query": query })).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            assert_eq!(body["status"], "found");
            let found = &body["matches"][0];
            assert_eq!(found["person_id"], json!(f.ana));
            assert_eq!(
                found["identifiers"],
                json!([{ "type": "STUDENT_NO", "value": STUDENT_NO }])
            );
            let text = found.to_string();
            for private in [LRN, PHONE, DATE_OF_BIRTH] {
                assert!(!text.contains(private), "{private} in {text}");
            }
        }
        let (_, body) = f.post(cookie, LOOKUP_PATH, json!({ "query": "ben" })).await;
        assert_eq!(body["status"], "inactive");
        assert_eq!(body["message"], "Not currently enrolled");
        let (status, _) = f.post(cookie, LOOKUP_PATH, json!({ "query": " " })).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    }

    f.set_unattended().await;
    let body = json!({ "query": STUDENT_NO });
    let (status, _) = f.post(&f.guard, LOOKUP_PATH, body.clone()).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let with_password = with(body, json!({ "password": PASSWORD }));
    let (status, _) = f.post(&f.guard, LOOKUP_PATH, with_password).await;
    assert_eq!(status, StatusCode::OK);
    f.db.cleanup().await;
}

// ---------------------------------------------------------------------------
// Dismiss
// ---------------------------------------------------------------------------

#[tokio::test]
async fn fr_010_nfr_005_dismissal_needs_a_reason_and_records_no_attendance() {
    let f = Fixture::new().await;
    let id = f.park(&f.guard, f.manual(90)).await;
    let before = f.written().await;
    for body in [
        json!({}),
        json!({ "reason": "" }),
        json!({ "reason": " \n " }),
        json!({ "reason": "x".repeat(1001) }),
        json!({ "reason": format!("LRN {LRN}") }),
        json!({ "reason": format!("It was {LRN}") }),
        json!({ "reason": "nul\0" }),
    ] {
        let (status, refused) = f.resolve(&f.guard, id, "dismiss", body.clone()).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        assert_eq!(refused["error"], "validation");
    }
    assert_eq!(f.written().await, before);

    let mut sub = f.state.realtime.subscribe();
    let body = json!({ "reason": " Entered twice by mistake " });
    let (status, body) = f.resolve(&f.guard, id, "dismiss", body).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["attendance"], Value::Null);
    assert_eq!(body["exception"]["status"], "dismissed");
    assert!(f.records().await.is_empty());
    let stored = f.exception(id).await;
    assert_eq!(stored["status"], "dismissed");
    assert_ne!(stored["resolved_at"], Value::Null);
    assert_eq!(stored["resolved_by_operator_id"], json!(f.guard_id));
    assert_eq!(stored["resolution_note"], "Entered twice by mistake");
    assert_eq!(stored["resolved_attendance_record_id"], Value::Null);

    let audits = audit_rows(f.pool()).await;
    assert_eq!(audits.len(), 2);
    let (action, actor, entity, reason, before, after) = &audits[1];
    assert_eq!(action, "offline_sync.exception_dismissed");
    assert_eq!(*actor, Some(f.guard_id));
    assert_eq!(*entity, Some(id.to_string()));
    assert_eq!(reason, "Entered twice by mistake");
    assert_eq!(before["status"], "pending");
    assert_eq!(after["status"], "dismissed");
    assert_eq!(after["attendance_record_id"], Value::Null);

    let (name, payload) = next_event(&mut sub).await;
    assert_eq!(name, "sync_exception_resolved");
    assert_eq!(payload["status"], "dismissed");
    assert!(!payload.to_string().contains("twice"), "{payload}");
    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_010_an_unreadable_payload_can_still_be_listed_and_dismissed() {
    let f = Fixture::new().await;
    let id = f.park(&f.guard, f.manual(90)).await;
    sqlx::query("UPDATE offline_sync_exceptions SET payload = '{\"lookup\": \"x\"}'")
        .execute(f.pool())
        .await
        .unwrap();
    let (_, body) = f.list(&f.guard, "").await;
    assert_eq!(ids(&body), [id]);
    assert_eq!(body["exceptions"][0]["entry"], Value::Null);
    let (status, body) = f.resolve(&f.guard, id, "retry", json!({})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["error"], "malformed_entry");
    let reason = json!({ "reason": "Unreadable" });
    let (status, _) = f.resolve(&f.guard, id, "dismiss", reason).await;
    assert_eq!(status, StatusCode::OK);
    f.db.cleanup().await;
}

// ---------------------------------------------------------------------------
// Concurrency and atomicity
// ---------------------------------------------------------------------------

#[tokio::test]
async fn fr_010_nfr_005_concurrent_resolutions_settle_an_exception_once() {
    let f = Fixture::new().await;
    let person = json!({ "person_id": f.ana });
    let reason = json!({ "reason": "Test entry" });
    for (round, (other, other_body)) in [
        ("retry", fix_id()),
        ("match", person.clone()),
        ("dismiss", reason.clone()),
    ]
    .into_iter()
    .enumerate()
    {
        // Far enough apart that no round is a duplicate of the last one.
        let id = f.park(&f.guard, f.manual(90 - 20 * round as i64)).await;
        let records = f.records().await.len();
        let audits = audit_rows(f.pool()).await.len();

        // Hold the row until the Guard and the Admin both wait for it.
        let mut holder = f.pool().begin().await.unwrap();
        sqlx::query("SELECT 1 FROM offline_sync_exceptions WHERE id = $1 FOR UPDATE")
            .bind(id)
            .execute(&mut *holder)
            .await
            .unwrap();
        let release = async {
            let waiting = "SELECT count(*) FROM pg_stat_activity
                           WHERE datname = current_database() AND wait_event_type = 'Lock'";
            while f.count(waiting).await < 2 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            holder.rollback().await.unwrap();
        };
        let (guard, admin, ()) = tokio::time::timeout(Duration::from_secs(20), async {
            tokio::join!(
                f.resolve(&f.guard, id, "match", person.clone()),
                f.resolve(&f.admin, id, other, other_body),
                release
            )
        })
        .await
        .expect("both resolutions finish");

        let mut results = [guard, admin];
        results.sort_by_key(|(status, _)| *status);
        let [(won, winner), (lost, loser)] = results;
        assert_eq!(won, StatusCode::OK, "{winner}");
        assert_eq!(lost, StatusCode::CONFLICT, "{loser}");
        assert_eq!(loser["error"], "already_resolved");
        assert_eq!(loser["status"], winner["exception"]["status"]);
        assert_ne!(loser["resolved_at"], Value::Null);
        let recorded = usize::from(winner["attendance"] != Value::Null);
        assert_eq!(f.records().await.len(), records + recorded);
        assert_eq!(audit_rows(f.pool()).await.len(), audits + 1 + recorded);

        // Later attempts change nothing either.
        let before = f.written().await;
        let mut sub = f.state.realtime.subscribe();
        for (action, body) in [
            ("retry", fix_id()),
            ("match", person.clone()),
            ("dismiss", reason.clone()),
        ] {
            let (status, body) = f.resolve(&f.admin, id, action, body).await;
            assert_eq!(status, StatusCode::CONFLICT, "{action}");
            assert_eq!(body["error"], "already_resolved");
        }
        assert_eq!(f.written().await, before);
        assert_no_event(&mut sub).await;
    }
    f.db.cleanup().await;
}

#[tokio::test]
async fn nfr_005_a_resolution_that_cannot_be_audited_writes_nothing() {
    let f = Fixture::new().await;
    let id = f.park(&f.guard, f.manual(90)).await;
    sqlx::raw_sql(
        "CREATE FUNCTION refuse_resolution_audit() RETURNS trigger LANGUAGE plpgsql AS $$
         BEGIN RAISE EXCEPTION 'audit refused'; END $$;
         CREATE TRIGGER refuse_resolution_audit BEFORE INSERT ON audit_log FOR EACH ROW
         WHEN (NEW.entity_type = 'offline_sync_exception')
         EXECUTE FUNCTION refuse_resolution_audit();",
    )
    .execute(f.pool())
    .await
    .unwrap();
    let before = f.written().await;
    let mut sub = f.state.realtime.subscribe();
    for (action, body) in [
        ("retry", fix_id()),
        ("match", json!({ "person_id": f.ana })),
        ("dismiss", json!({ "reason": "Test entry" })),
    ] {
        let (status, body) = f.resolve(&f.guard, id, action, body).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{action}");
        assert!(!body.to_string().contains("audit refused"));
        assert_eq!(f.written().await, before, "{action}");
    }
    assert_no_event(&mut sub).await;
    f.db.cleanup().await;
}

// ---------------------------------------------------------------------------
// Re-authentication
// ---------------------------------------------------------------------------

#[tokio::test]
async fn nfr_002_unattended_kiosk_needs_reauthentication_to_resolve() {
    let f = Fixture::new().await;
    store_pin(f.pool(), f.guard_id, GUARD_PIN).await;
    let second = insert_operator(f.pool(), "guard.three", "guard", PASSWORD).await;
    insert_operator(f.pool(), "registrar.one", "registrar", PASSWORD).await;
    let mut parked = Vec::new();
    for minutes_ago in [90, 60, 30] {
        parked.push(f.park(&f.guard, f.manual(minutes_ago)).await);
    }
    let elsewhere = f.park(&f.other_guard, f.manual(20)).await;
    f.set_unattended().await;
    let before = f.written().await;

    let calls = [
        ("match", json!({ "person_id": f.ana })),
        ("retry", fix_id()),
        ("dismiss", json!({ "reason": "Test entry" })),
    ];
    for (id, (action, body)) in parked.iter().zip(&calls) {
        for (extra, expected, error) in [
            (json!({}), StatusCode::UNPROCESSABLE_ENTITY, "validation"),
            (
                json!({ "password": "wrong" }),
                StatusCode::UNAUTHORIZED,
                "reauth_failed",
            ),
            (
                json!({ "username": "registrar.one", "password": PASSWORD }),
                StatusCode::FORBIDDEN,
                "forbidden",
            ),
        ] {
            let body = with(body.clone(), extra);
            let (status, body) = f.resolve(&f.guard, *id, action, body).await;
            assert_eq!(status, expected, "{action}: {body}");
            assert_eq!(body["error"], error);
        }
    }
    assert_eq!(f.written().await, before);
    // Another Kiosk's exception, or a bad request, never spends an attempt.
    let failures = lockout_state(f.pool(), f.guard_id).await.0;
    let wrong = json!({ "reason": "Test entry", "password": "wrong" });
    let (status, _) = f.resolve(&f.guard, elsewhere, "dismiss", wrong).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let blank = json!({ "reason": " ", "password": "wrong" });
    let (status, _) = f.resolve(&f.guard, parked[0], "dismiss", blank).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(lockout_state(f.pool(), f.guard_id).await.0, failures);

    // Reading the list stays open, and an Admin's dashboard is not a Kiosk.
    assert_eq!(f.list(&f.guard, "").await.0, StatusCode::OK);
    let reason = json!({ "reason": "Test entry" });
    let (status, _) = f.resolve(&f.admin, elsewhere, "dismiss", reason).await;
    assert_eq!(status, StatusCode::OK);

    for (index, (id, (action, body))) in parked.iter().zip(&calls).enumerate() {
        // The session's own Guard by PIN, then another one by password.
        let (extra, operator, method) = if index == 0 {
            (json!({ "pin": GUARD_PIN }), f.guard_id, "pin")
        } else {
            (
                json!({ "username": "guard.three", "password": PASSWORD }),
                second,
                "password",
            )
        };
        let body = with(body.clone(), extra);
        let (status, body) = f.resolve(&f.guard, *id, action, body).await;
        assert_eq!(status, StatusCode::OK, "{action}: {body}");
        assert_eq!(body["resolved_by"]["operator_id"], json!(operator));
        assert_eq!(body["resolved_by"]["reauth_method"], method);
        let audits = audit_rows(f.pool()).await;
        let last = audits.last().unwrap();
        assert_eq!(last.1, Some(operator));
        assert_eq!(last.5["session_operator_id"], json!(f.guard_id));
        assert_eq!(last.5["reauth_method"], method);
    }
    f.db.cleanup().await;
}
