//! Walk-in `Visitor` search, registration, and returning check-in tests
//! against a real PostgreSQL + `pgvector` server (FR-006, FR-012, NFR-002,
//! NFR-003, NFR-005). Every name and number is made up.

mod common;

use std::time::Duration;

use axum::Router;
use axum::http::{Method, StatusCode};
use chrono::{DateTime, TimeDelta, Utc};
use common::operators::{
    audit_rows, create_kiosk, insert_operator, kiosk_session_cookie, lockout_state, request, send,
    sign_in, store_pin,
};
use common::{TestDb, vector_literal};
use facerecog::attendance::manual_checkin::{MANUAL_CHECK_IN_PATH, RAIL_REAUTH_REQUIRED_MESSAGE};
use facerecog::attendance::manual_lookup::LOOKUP_PATH;
use facerecog::attendance::undo_http::UNDO_PATH;
use facerecog::attendance::{AttendanceError, ScanOutcome};
use facerecog::kiosks::KioskMode;
use facerecog::realtime::bus::{Received, Subscription};
use facerecog::realtime::{AttendanceChange, RealtimeEvent};
use facerecog::visitors::checkin_existing::{self, CHECK_IN_PATH, ExistingOutcome};
use facerecog::visitors::register_walkin::{self, NewVisitor, REGISTER_PATH};
use facerecog::visitors::search::SEARCH_PATH;
use facerecog::visitors::{Visit, VisitorEntry, VisitorEntryError};
use facerecog::{AppState, router};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const GUARD_PASSWORD: &str = "copper kettle meadow 42";
const OTHER_PASSWORD: &str = "lantern orchard river 7";
const PIN: &str = "480317";
const PHONE: &str = "09171234567";
const LRN: &str = "000000000142";
const BIRTH_DATE: &str = "1990-05-17";

struct Fixture {
    db: TestDb,
    state: AppState,
    app: Router,
    guard_id: Uuid,
    other_guard_id: Uuid,
    kiosk: Uuid,
    cookie: String,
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
        let state = AppState::new(pool);
        let dist = std::env::temp_dir().join("facerecog-visitor-tests-no-spa");
        let app = router(state.clone(), &dist);
        Self {
            db,
            state,
            app,
            guard_id,
            other_guard_id,
            kiosk,
            cookie,
        }
    }

    fn pool(&self) -> &PgPool {
        &self.db.pool
    }

    async fn post_as(&self, cookie: &str, path: &str, body: Value) -> (StatusCode, Value) {
        let request = request(Method::POST, path, Some(cookie), Some(body));
        let (status, _, body) = send(&self.app, request).await;
        (status, body)
    }

    async fn post(&self, path: &str, body: Value) -> (StatusCode, Value) {
        self.post_as(&self.cookie, path, body).await
    }

    /// Posts and expects HTTP 200.
    async fn ok(&self, path: &str, body: Value) -> Value {
        let (status, body) = self.post(path, body).await;
        assert_eq!(status, StatusCode::OK, "{path}: {body}");
        body
    }

    async fn execute(&self, sql: &'static str) {
        sqlx::raw_sql(sql).execute(self.pool()).await.unwrap();
    }

    /// Moves every record into the past, out of the per-person cooldown.
    async fn age_records(&self) {
        self.execute(
            "UPDATE attendance_records
             SET time_in = time_in - interval '2 minutes',
                 time_out = time_out - interval '2 minutes'",
        )
        .await;
    }

    async fn count(&self, sql: &'static str) -> i64 {
        sqlx::query_scalar(sql)
            .fetch_one(self.pool())
            .await
            .unwrap()
    }

    /// Nothing a `Visitor` entry writes exists.
    async fn assert_nothing_written(&self) {
        let written = "SELECT (SELECT count(*) FROM people) + (SELECT count(*) FROM audit_log)
             + (SELECT count(*) FROM person_identifiers)
             + (SELECT count(*) FROM attendance_records)";
        assert_eq!(self.count(written).await, 0);
        assert!(self.state.undo_tokens.is_empty());
    }

    /// Records a check-out through `Manual Check-In` after the cooldown.
    async fn check_out(&self, person: &Value) -> Value {
        self.age_records().await;
        let body = json!({ "person_id": person, "reason": "biometric_opt_out" });
        let recorded = self.ok(MANUAL_CHECK_IN_PATH, body).await;
        assert_eq!(recorded["outcome"], "checked_out");
        recorded
    }

    async fn undo(&self, recorded: &Value) -> (StatusCode, Value) {
        let token = &recorded["undo"]["undo_token"];
        let body = json!({ "undo_token": token, "reason": "accidental_scan" });
        self.post(UNDO_PATH, body).await
    }

    /// `person_id`s a `Manual Check-In` lookup finds.
    async fn lookup(&self, query: &str) -> Vec<Value> {
        let found = self.ok(LOOKUP_PATH, json!({ "query": query })).await;
        let Some(matches) = found["matches"].as_array() else {
            return Vec::new();
        };
        matches.iter().map(|m| m["person_id"].clone()).collect()
    }

    async fn search(&self, query: &str) -> Vec<Value> {
        let found = self.ok(SEARCH_PATH, json!({ "query": query })).await;
        assert_eq!(found["truncated"], false);
        found["matches"].as_array().unwrap().clone()
    }

    fn entry<'a>(&self, visit: &'a Visit, recorded_at: DateTime<Utc>) -> VisitorEntry<'a> {
        VisitorEntry {
            kiosk_id: self.kiosk,
            kiosk_mode: KioskMode::Auto,
            recorded_at,
            operator_id: self.guard_id,
            visit,
            offline_queued: true,
            audit_context: json!({ "client_entry_id": Uuid::nil() }),
        }
    }
}

fn with(mut base: Value, extra: Value) -> Value {
    if let (Some(base), Value::Object(extra)) = (base.as_object_mut(), extra) {
        base.extend(extra);
    }
    base
}

fn visit(pass_no: &str) -> Value {
    json!({
        "visit_purpose": "Enrollment inquiry",
        "visit_host": "Registrar office",
        "pass_no": pass_no,
    })
}

fn newcomer(given: &str, phone: &str, pass_no: &str) -> Value {
    with(
        visit(pass_no),
        json!({
            "given_name": given, "family_name": "Reyes",
            "contact_number": phone, "is_minor": false,
        }),
    )
}

fn returning(person: &Value, pass_no: &str) -> Value {
    with(visit(pass_no), json!({ "person_id": person }))
}

fn parse<T: serde::de::DeserializeOwned>(value: &Value) -> T {
    serde_json::from_value(value.clone()).unwrap()
}

#[derive(Debug, sqlx::FromRow)]
struct Row {
    person_id: Uuid,
    status: String,
    time_in: DateTime<Utc>,
    check_in_method: String,
    check_in_kiosk_id: Option<Uuid>,
    check_in_operator_id: Option<Uuid>,
    offline_queued: bool,
    visit_purpose: Option<String>,
    visit_host: Option<String>,
    pass_no: Option<String>,
}

/// Every `Attendance Record`, oldest first.
async fn rows(pool: &PgPool) -> Vec<Row> {
    sqlx::query_as("SELECT * FROM attendance_records ORDER BY created_at")
        .fetch_all(pool)
        .await
        .unwrap()
}

/// Every `PASS_NO` and its `Person`.
async fn passes(pool: &PgPool) -> Vec<(String, Uuid)> {
    sqlx::query_as(
        "SELECT identifier_value, person_id FROM person_identifiers
         WHERE identifier_type = 'PASS_NO' ORDER BY identifier_value, created_at",
    )
    .fetch_all(pool)
    .await
    .unwrap()
}

async fn insert_person(pool: &PgPool, person_type: &str, given: &str, status: &str) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO people (person_type, given_name, family_name, sex, date_of_birth,
                             contact_info, status, archived_at)
         VALUES ($1, $2, 'Reyes', 'female', $3::date, $4, $5,
                 CASE WHEN $5 = 'archived' THEN now() END)
         RETURNING id",
    )
    .bind(person_type)
    .bind(given)
    .bind(BIRTH_DATE)
    .bind(PHONE)
    .bind(status)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn next_change(sub: &mut Subscription) -> (Uuid, AttendanceChange) {
    match tokio::time::timeout(Duration::from_secs(5), sub.recv()).await {
        Ok(Received::Event(published)) => match &published.envelope.event {
            RealtimeEvent::AttendanceUpdated(update) => (update.record.id, update.change),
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
// Search
// ---------------------------------------------------------------------------

#[tokio::test]
async fn fr_012_search_by_name_or_phone_reuses_the_returning_visitor() {
    let f = Fixture::new().await;
    let cara = f.ok(REGISTER_PATH, newcomer("Cara", PHONE, "V-014")).await["person_id"].clone();
    f.ok(REGISTER_PATH, newcomer("Dina", "09180000002", "V-015"))
        .await;
    f.check_out(&cara).await;
    f.age_records().await;

    for query in [
        "Cara",
        "reyes, cara",
        "09171234567",
        "9171234567",
        "+63 917 123 4567",
    ] {
        let found = f.search(query).await;
        assert_eq!(found.len(), 1, "{query}");
        assert_eq!(found[0]["person_id"], cara, "{query}");
    }
    assert_eq!(f.search("Reyes").await.len(), 2);
    for query in ["Nobody", "0917123", "09171234560", "c", "%%"] {
        assert!(f.search(query).await.is_empty(), "{query}");
    }

    let recorded = f
        .ok(
            CHECK_IN_PATH,
            with(
                returning(&cara, "V-020"),
                json!({ "visit_purpose": "Pick up records" }),
            ),
        )
        .await;
    assert_eq!(recorded["outcome"], "checked_in");
    assert_eq!(recorded["person_id"], cara);
    assert_eq!(recorded["person_created"], false);
    assert_eq!(f.count("SELECT count(*) FROM people").await, 2);
    let stored = rows(f.pool()).await;
    assert_eq!(stored.len(), 3);
    assert_eq!(stored[2].person_id, parse::<Uuid>(&cara));
    assert_eq!(stored[2].status, "open");
    assert_eq!(stored[2].visit_purpose.as_deref(), Some("Pick up records"));
    assert_eq!(stored[2].pass_no.as_deref(), Some("V-020"));
    // The earlier visit keeps its own details, and Cara holds only one pass.
    assert_eq!(
        stored[0].visit_purpose.as_deref(),
        Some("Enrollment inquiry")
    );
    assert_eq!(stored[0].pass_no.as_deref(), Some("V-014"));
    let held = passes(f.pool()).await;
    assert_eq!(held.len(), 2);
    assert_eq!(held[1], ("V-020".to_owned(), parse(&cara)));
    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_012_nfr_003_search_lists_only_active_visitors_without_private_data() {
    let f = Fixture::new().await;
    let cara = insert_person(f.pool(), "visitor", "Cara", "active").await;
    insert_person(f.pool(), "visitor", "Dina", "archived").await;
    insert_person(f.pool(), "visitor", "Eli", "inactive").await;
    insert_person(f.pool(), "student", "Finn", "active").await;
    sqlx::query(
        "INSERT INTO person_identifiers (person_id, identifier_type, identifier_value)
         VALUES ($1, 'LRN', $2)",
    )
    .bind(cara)
    .bind(LRN)
    .execute(f.pool())
    .await
    .unwrap();

    for query in ["Reyes", PHONE] {
        assert_eq!(
            f.ok(SEARCH_PATH, json!({ "query": query })).await,
            json!({
                "matches": [{
                    "person_id": cara,
                    "full_name": "Cara Reyes",
                    "contact_last_four": "4567",
                    "is_minor": null,
                    "has_active_biometrics": false,
                    "checked_in_since": null,
                }],
                "truncated": false,
            })
        );
    }
    assert!(f.search(LRN).await.is_empty());
    for query in ["", "  ", "a\u{0}b", &"x".repeat(201)] {
        let (status, _) = f.post(SEARCH_PATH, json!({ "query": query })).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    }
    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_012_search_reports_active_biometrics_and_an_open_visit() {
    let f = Fixture::new().await;
    let recorded = f.ok(REGISTER_PATH, newcomer("Cara", PHONE, "V-014")).await;
    let person: Uuid = parse(&recorded["person_id"]);
    let found = &f.search("Cara").await[0];
    assert_eq!(found["has_active_biometrics"], false);
    assert_eq!(found["is_minor"], false);
    assert_eq!(
        parse::<DateTime<Utc>>(&found["checked_in_since"]),
        rows(f.pool()).await[0].time_in
    );

    let consent: Uuid = sqlx::query_scalar(
        "INSERT INTO consent_records (person_id, is_minor) VALUES ($1, FALSE) RETURNING id",
    )
    .bind(person)
    .fetch_one(f.pool())
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO face_embeddings (person_id, consent_record_id, embedding, model_version,
                                      expires_at)
         VALUES ($1, $2, $3::vector, 'test', now() + interval '1 day')",
    )
    .bind(person)
    .bind(consent)
    .bind(vector_literal(512, 0.5))
    .execute(f.pool())
    .await
    .unwrap();
    let active = async || f.search("Cara").await[0]["has_active_biometrics"].clone();
    assert_eq!(active().await, true);
    f.execute("UPDATE face_embeddings SET expires_at = now() - interval '1 day'")
        .await;
    assert_eq!(active().await, false);
    f.execute(
        "UPDATE face_embeddings SET expires_at = NULL;
         UPDATE consent_records SET withdrawn_at = now();",
    )
    .await;
    assert_eq!(active().await, false);
    f.db.cleanup().await;
}

// ---------------------------------------------------------------------------
// Registration
// ---------------------------------------------------------------------------

#[tokio::test]
async fn fr_012_fr_006_nfr_005_registration_is_stored_audited_published_and_undoable() {
    let f = Fixture::new().await;
    // A walk-in is a check-in whatever the Kiosk mode.
    f.execute("UPDATE kiosks SET mode = 'check_out'").await;
    let mut sub = f.state.realtime.subscribe();
    let recorded = f
        .ok(REGISTER_PATH, newcomer("Cara", PHONE, "PASS_NO:V-014"))
        .await;
    assert_eq!(recorded["outcome"], "checked_in");
    assert_eq!(recorded["full_name"], "Cara Reyes");
    assert_eq!(recorded["person_created"], true);
    assert_eq!(recorded["pass_no"], "V-014");
    assert_eq!(recorded["duplicate_confirmed"], false);
    assert_eq!(
        recorded["recorded_by"],
        json!({ "operator_id": f.guard_id, "username": "guard.one", "reauth_method": null })
    );

    let person: Uuid = parse(&recorded["person_id"]);
    let stored = &rows(f.pool()).await[0];
    assert_eq!(stored.person_id, person);
    assert_eq!(stored.status, "open");
    assert_eq!(stored.check_in_method, "manual");
    assert_eq!(stored.check_in_kiosk_id, Some(f.kiosk));
    assert_eq!(stored.check_in_operator_id, Some(f.guard_id));
    assert!(!stored.offline_queued);
    assert_eq!(stored.visit_purpose.as_deref(), Some("Enrollment inquiry"));
    assert_eq!(stored.visit_host.as_deref(), Some("Registrar office"));
    assert_eq!(stored.pass_no.as_deref(), Some("V-014"));
    assert_eq!(passes(f.pool()).await, [("V-014".to_owned(), person)]);
    let biometric_rows = "SELECT (SELECT count(*) FROM consent_records)
         + (SELECT count(*) FROM face_embeddings)";
    assert_eq!(f.count(biometric_rows).await, 0);

    let logged = audit_rows(f.pool()).await;
    assert_eq!(logged.len(), 1);
    let (action, actor, entity, reason, before, after) = &logged[0];
    assert_eq!(action, "visitor.register_walkin");
    assert_eq!(*actor, Some(f.guard_id));
    assert_eq!(json!(entity), recorded["record_id"]);
    assert_eq!(reason, "Walk-in Visitor registration");
    assert_eq!(before["status"], Value::Null);
    assert_eq!(after["person_id"], recorded["person_id"]);
    assert_eq!(after["person_created"], true);
    assert_eq!(after["pass_no"], "V-014");
    assert_eq!(after["kiosk_mode"], "check_out");
    assert_eq!(after["session_operator_id"], json!(f.guard_id));
    for private in ["Cara", "Reyes", PHONE, "Registrar office"] {
        assert!(!after.to_string().contains(private), "{private}");
    }
    let record_id: Uuid = parse(&recorded["record_id"]);
    assert_eq!(
        next_change(&mut sub).await,
        (record_id, AttendanceChange::CheckedIn)
    );

    assert_eq!(recorded["undo"]["action"], "check_in");
    let left = parse::<DateTime<Utc>>(&recorded["undo"]["expires_at"]) - Utc::now();
    assert!(left > TimeDelta::seconds(20) && left <= TimeDelta::seconds(30));
    let (status, undone) = f.undo(&recorded).await;
    assert_eq!(status, StatusCode::OK, "{undone}");
    assert_eq!(rows(f.pool()).await[0].status, "voided");
    // The voided visit freed the pass.
    f.ok(REGISTER_PATH, newcomer("Dina", "09180000002", "V-014"))
        .await;
    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_012_registration_keeps_phone_text_minor_flag_and_optional_sex() {
    let f = Fixture::new().await;
    for (given, phone, extra, stored) in [
        ("Cara", "09171234567", json!({}), (false, None)),
        (
            "Dina",
            "9180000002",
            json!({ "is_minor": true, "sex": "female" }),
            (true, Some("female")),
        ),
        ("Eli", "09180000003", json!({ "sex": null }), (false, None)),
    ] {
        let body = with(newcomer(given, phone, given), extra);
        let recorded = f.ok(REGISTER_PATH, body).await;
        let row: (String, String, Option<bool>, Option<String>, Option<String>) = sqlx::query_as(
            "SELECT person_type, contact_info, is_minor, sex, date_of_birth::text
             FROM people WHERE id = $1",
        )
        .bind(parse::<Uuid>(&recorded["person_id"]))
        .fetch_one(f.pool())
        .await
        .unwrap();
        assert_eq!(
            row,
            (
                "visitor".into(),
                phone.into(),
                Some(stored.0),
                stored.1.map(str::to_owned),
                None
            )
        );
    }
    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_012_registration_requires_every_field_and_writes_nothing_without_one() {
    let f = Fixture::new().await;
    let complete = newcomer("Cara", PHONE, "V-014");
    for field in [
        "given_name",
        "family_name",
        "contact_number",
        "is_minor",
        "visit_purpose",
        "visit_host",
        "pass_no",
    ] {
        let mut missing = complete.clone();
        missing.as_object_mut().unwrap().remove(field);
        let blank = with(complete.clone(), json!({ field: "  " }));
        for body in [missing, blank] {
            let (status, refused) = f.post(REGISTER_PATH, body).await;
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{field}");
            assert!(refused.is_null() || refused["error"] == "validation");
        }
    }
    for extra in [
        json!({ "contact_number": "not a number" }),
        json!({ "sex": "x" }),
        json!({ "pass_no": "STUDENT_NO:2026-00142" }),
    ] {
        let (status, _) = f.post(REGISTER_PATH, with(complete.clone(), extra)).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    }
    f.assert_nothing_written().await;
    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_012_registering_a_returning_visitor_again_is_refused_with_their_id() {
    let f = Fixture::new().await;
    let cara = f.ok(REGISTER_PATH, newcomer("Cara", PHONE, "V-014")).await;
    for (given, phone) in [("cara", "9171234567"), (" CARA ", "+63 917 123 4567")] {
        let (status, refused) = f.post(REGISTER_PATH, newcomer(given, phone, "V-015")).await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(refused["error"], "visitor_exists");
        assert_eq!(refused["person_id"], cara["person_id"]);
    }
    assert_eq!(f.count("SELECT count(*) FROM people").await, 1);
    // A relative sharing the number, or a junior, is someone else.
    f.ok(REGISTER_PATH, newcomer("Dina", PHONE, "V-015")).await;
    let junior = with(
        newcomer("Cara", PHONE, "V-016"),
        json!({ "name_suffix": "Jr." }),
    );
    f.ok(REGISTER_PATH, junior).await;
    f.db.cleanup().await;
}

// ---------------------------------------------------------------------------
// Returning check-in
// ---------------------------------------------------------------------------

#[tokio::test]
async fn fr_012_returning_check_in_warns_inside_the_cooldown_and_notes_a_missed_checkout() {
    let f = Fixture::new().await;
    let cara = f.ok(REGISTER_PATH, newcomer("Cara", PHONE, "V-014")).await;
    let body = returning(&cara["person_id"], "v-014");
    let (status, warning) = f.post(CHECK_IN_PATH, body.clone()).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(warning["error"], "duplicate_check_in");
    assert_eq!(warning["recent_duplicate"]["last_action"], "check_in");
    assert_eq!(rows(f.pool()).await.len(), 1);
    assert_eq!(audit_rows(f.pool()).await.len(), 1);

    // Confirming replaces the open visit, so its own pass is no conflict.
    let confirmed = with(body, json!({ "confirm_duplicate": true }));
    let recorded = f.ok(CHECK_IN_PATH, confirmed).await;
    assert_eq!(recorded["duplicate_confirmed"], true);
    assert_eq!(recorded["guard_notice"]["notice"], "missed_checkout_marked");
    let stored = rows(f.pool()).await;
    assert_eq!(stored[0].status, "missed_checkout");
    assert_eq!(stored[1].status, "open");
    let logged = audit_rows(f.pool()).await;
    let (action, _, _, reason, before, after) = &logged[1];
    assert_eq!(action, "visitor.check_in");
    assert_eq!(reason, "Returning Visitor check-in");
    assert_eq!(after["person_created"], false);
    assert_eq!(after["duplicate_of"], warning["recent_duplicate"]);
    assert_eq!(
        before["previous_session"],
        json!({ "record_id": cara["record_id"], "status": "open" })
    );
    assert_eq!(after["previous_session"]["status"], "missed_checkout");
    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_012_returning_check_in_refuses_unknown_inactive_and_other_people() {
    let f = Fixture::new().await;
    let archived = insert_person(f.pool(), "visitor", "Dina", "archived").await;
    let student = insert_person(f.pool(), "student", "Finn", "active").await;
    for (person, expected) in [
        (Uuid::new_v4(), StatusCode::NOT_FOUND),
        (archived, StatusCode::CONFLICT),
        (student, StatusCode::CONFLICT),
    ] {
        let (status, _) = f
            .post(CHECK_IN_PATH, returning(&json!(person), "V-014"))
            .await;
        assert_eq!(status, expected);
    }
    assert!(rows(f.pool()).await.is_empty());
    assert!(passes(f.pool()).await.is_empty());
    f.db.cleanup().await;
}

// ---------------------------------------------------------------------------
// Reusable passes
// ---------------------------------------------------------------------------

#[tokio::test]
async fn fr_012_concurrent_open_visits_cannot_share_a_pass() {
    let f = Fixture::new().await;
    let tasks: Vec<_> = (0..4)
        .map(|i| {
            // The same pass, typed in different cases for four people.
            let pass = if i % 2 == 0 { "V-014" } else { "v-014" };
            let body = newcomer(&format!("Guest{i}"), &format!("0918000000{i}"), pass);
            let (app, cookie) = (f.app.clone(), f.cookie.clone());
            tokio::spawn(async move {
                let request = request(Method::POST, REGISTER_PATH, Some(&cookie), Some(body));
                let (status, _, body) = send(&app, request).await;
                (status, body)
            })
        })
        .collect();
    let mut recorded = 0;
    for task in tasks {
        let (status, body) = task.await.unwrap();
        if status == StatusCode::OK {
            recorded += 1;
        } else {
            assert_eq!(status, StatusCode::CONFLICT, "{body}");
            assert_eq!(body["error"], "pass_no_in_use");
        }
    }
    assert_eq!(recorded, 1);
    // The refused registrations left nobody behind.
    assert_eq!(f.count("SELECT count(*) FROM people").await, 1);
    assert_eq!(rows(f.pool()).await.len(), 1);
    assert_eq!(passes(f.pool()).await.len(), 1);

    // The index holds even for a writer that skips the check.
    let other = insert_person(f.pool(), "visitor", "Dina", "active").await;
    let insert = sqlx::query(
        "INSERT INTO attendance_records (person_id, attendance_date, time_in, check_in_method,
                                         pass_no)
         VALUES ($1, current_date, now(), 'manual', 'v-014')",
    )
    .bind(other)
    .execute(f.pool())
    .await
    .unwrap_err();
    assert_eq!(
        insert.as_database_error().unwrap().constraint(),
        Some("attendance_records_open_pass_no_key")
    );
    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_012_concurrent_registrations_of_one_visitor_create_one_person() {
    let f = Fixture::new().await;
    let tasks: Vec<_> = (0..4)
        .map(|i| {
            let body = newcomer("Cara", PHONE, &format!("V-{i}"));
            let (app, cookie) = (f.app.clone(), f.cookie.clone());
            tokio::spawn(async move {
                let request = request(Method::POST, REGISTER_PATH, Some(&cookie), Some(body));
                send(&app, request).await.0
            })
        })
        .collect();
    let mut statuses = Vec::new();
    for task in tasks {
        statuses.push(task.await.unwrap());
    }
    statuses.sort();
    assert_eq!(statuses[0], StatusCode::OK);
    assert!(statuses[1..].iter().all(|s| *s == StatusCode::CONFLICT));
    assert_eq!(f.count("SELECT count(*) FROM people").await, 1);
    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_012_returned_pass_is_reused_and_the_lookup_finds_the_new_holder() {
    let f = Fixture::new().await;
    let cara = f.ok(REGISTER_PATH, newcomer("Cara", PHONE, "V-014")).await["person_id"].clone();
    let dina_body = newcomer("Dina", "09180000002", "V-014");
    let (status, refused) = f.post(REGISTER_PATH, dina_body.clone()).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(refused["error"], "pass_no_in_use");
    assert_eq!(f.lookup("PASS_NO:V-014").await, std::slice::from_ref(&cara));

    let checked_out = f.check_out(&cara).await;
    // Until someone else gets the pass, it still finds its last holder.
    assert_eq!(f.lookup("PASS_NO:V-014").await, std::slice::from_ref(&cara));

    let dina = f.ok(REGISTER_PATH, dina_body).await["person_id"].clone();
    for query in ["PASS_NO:V-014", "v-014"] {
        assert_eq!(
            f.lookup(query).await,
            std::slice::from_ref(&dina),
            "{query}"
        );
    }
    assert_eq!(
        passes(f.pool()).await,
        [("V-014".to_owned(), parse::<Uuid>(&dina))]
    );

    // Undoing Cara's check-out would put the pass on two open visits.
    let (status, _) = f.undo(&checked_out).await;
    assert_eq!(status, StatusCode::CONFLICT);
    let statuses = async || -> Vec<String> {
        let rows = rows(f.pool()).await;
        rows.into_iter().map(|row| row.status).collect()
    };
    assert_eq!(statuses().await, ["closed", "open"]);

    // Dina checks out by the pass the lookup found.
    f.check_out(&f.lookup("V-014").await[0]).await;
    assert_eq!(statuses().await, ["closed", "closed"]);
    assert_eq!(f.lookup("V-014").await, [dina]);
    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_012_lookup_follows_the_open_visit_when_the_identifier_has_moved_on() {
    let f = Fixture::new().await;
    let cara = f.ok(REGISTER_PATH, newcomer("Cara", PHONE, "V-014")).await["person_id"].clone();
    let checked_out = f.check_out(&cara).await;
    let dina = f
        .ok(REGISTER_PATH, newcomer("Dina", "09180000002", "V-014"))
        .await;
    // Dina got the pass by mistake, and Cara had not really left.
    assert_eq!(f.undo(&dina).await.0, StatusCode::OK);
    assert_eq!(f.undo(&checked_out).await.0, StatusCode::OK);
    assert_eq!(f.lookup("V-014").await, [cara]);
    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_012_assigning_a_pass_leaves_other_peoples_identifiers_alone() {
    let f = Fixture::new().await;
    let student = insert_person(f.pool(), "student", "Finn", "active").await;
    sqlx::query(
        "INSERT INTO person_identifiers (person_id, identifier_type, identifier_value)
         VALUES ($1, 'PASS_NO', 'V-014'), ($1, 'STUDENT_NO', 'V-015')",
    )
    .bind(student)
    .execute(f.pool())
    .await
    .unwrap();
    let cara = f.ok(REGISTER_PATH, newcomer("Cara", PHONE, "V-014")).await["person_id"].clone();
    assert_eq!(passes(f.pool()).await.len(), 2);
    assert_eq!(f.lookup("V-014").await, [cara]);
    // Another identifier type with the same text as an open pass still shows.
    f.ok(REGISTER_PATH, newcomer("Dina", "09180000002", "V-015"))
        .await;
    assert_eq!(f.lookup("STUDENT_NO:V-015").await, [json!(student)]);
    assert_eq!(f.lookup("V-015").await.len(), 2);
    // Every other identifier type stays unique for good.
    let duplicate = sqlx::query(
        "INSERT INTO person_identifiers (person_id, identifier_type, identifier_value)
         VALUES ($1, 'STUDENT_NO', 'V-015')",
    )
    .bind(student)
    .execute(f.pool())
    .await;
    assert!(duplicate.is_err());
    f.db.cleanup().await;
}

// ---------------------------------------------------------------------------
// Authorization
// ---------------------------------------------------------------------------

#[tokio::test]
async fn nfr_002_fr_012_unattended_kiosk_needs_reauthentication() {
    let f = Fixture::new().await;
    let dina = insert_person(f.pool(), "visitor", "Dina", "active").await;
    f.execute("UPDATE kiosks SET lock_mode = 'unattended'")
        .await;
    let calls = [
        (SEARCH_PATH, json!({ "query": "Dina" })),
        (REGISTER_PATH, newcomer("Cara", PHONE, "V-014")),
        (CHECK_IN_PATH, returning(&json!(dina), "V-015")),
    ];
    for (path, body) in &calls {
        let (status, refused) = f.post(path, body.clone()).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{path}");
        assert_eq!(refused["message"], RAIL_REAUTH_REQUIRED_MESSAGE);
        let wrong = with(body.clone(), json!({ "pin": "112233" }));
        let (status, refused) = f.post(path, wrong).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{path}");
        assert_eq!(refused["error"], "reauth_failed");
    }
    assert!(rows(f.pool()).await.is_empty());
    // A bad request is refused before it spends a lockout attempt.
    let attempts = lockout_state(f.pool(), f.guard_id).await.0;
    let bad = with(
        newcomer("Cara", "none", "V-014"),
        json!({ "pin": "112233" }),
    );
    assert_eq!(
        f.post(REGISTER_PATH, bad).await.0,
        StatusCode::UNPROCESSABLE_ENTITY
    );
    assert_eq!(lockout_state(f.pool(), f.guard_id).await.0, attempts);

    for (path, body) in calls {
        // A different Guard steps up, and the records name them.
        let other = json!({ "username": "guard.two", "password": OTHER_PASSWORD });
        f.ok(path, with(body, other)).await;
    }
    let logged = audit_rows(f.pool()).await;
    assert_eq!(logged.len(), 2);
    for row in rows(f.pool()).await {
        assert_eq!(row.check_in_operator_id, Some(f.other_guard_id));
    }
    for (_, actor, _, _, _, after) in logged {
        assert_eq!(actor, Some(f.other_guard_id));
        assert_eq!(after["reauth_method"], "password");
        assert_eq!(after["session_operator_id"], json!(f.guard_id));
    }
    f.db.cleanup().await;
}

#[tokio::test]
async fn nfr_002_fr_012_needs_a_kiosk_session_and_the_visitor_permission() {
    let f = Fixture::new().await;
    let limited = insert_operator(f.pool(), "guard.three", "guard", GUARD_PASSWORD).await;
    sqlx::query(
        r#"UPDATE operators SET permissions = '{"kiosk.visitor_register": false}'
           WHERE id = $1"#,
    )
    .bind(limited)
    .execute(f.pool())
    .await
    .unwrap();
    let gate_b = create_kiosk(f.pool(), "Gate B").await;
    let limited_cookie = kiosk_session_cookie(f.pool(), limited, gate_b).await;
    let (dashboard, _) = sign_in(&f.app, "guard.one", GUARD_PASSWORD).await;

    for (path, body) in [
        (SEARCH_PATH, json!({ "query": "Cara" })),
        (REGISTER_PATH, newcomer("Cara", PHONE, "V-014")),
        (CHECK_IN_PATH, returning(&json!(Uuid::nil()), "V-014")),
    ] {
        let anonymous = request(Method::POST, path, None, Some(body.clone()));
        assert_eq!(send(&f.app, anonymous).await.0, StatusCode::UNAUTHORIZED);
        for cookie in [&dashboard, &limited_cookie] {
            let (status, _) = f.post_as(cookie, path, body.clone()).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
        }
        let reauth = json!({ "username": "guard.three", "password": GUARD_PASSWORD });
        let (status, _) = f.post(path, with(body, reauth)).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
    }
    f.assert_nothing_written().await;
    f.db.cleanup().await;
}

// ---------------------------------------------------------------------------
// Rollback and reuse
// ---------------------------------------------------------------------------

#[tokio::test]
async fn nfr_005_fr_012_any_failed_write_rolls_the_registration_back() {
    let f = Fixture::new().await;
    let mut sub = f.state.realtime.subscribe();
    f.execute(
        "CREATE FUNCTION fail_write() RETURNS trigger LANGUAGE plpgsql AS $$
         BEGIN RAISE EXCEPTION 'storage down'; END; $$;",
    )
    .await;
    for (create, drop) in [
        (
            "CREATE TRIGGER fail_it BEFORE INSERT ON attendance_records
             FOR EACH ROW EXECUTE FUNCTION fail_write()",
            "DROP TRIGGER fail_it ON attendance_records",
        ),
        (
            "CREATE TRIGGER fail_it BEFORE INSERT ON person_identifiers
             FOR EACH ROW EXECUTE FUNCTION fail_write()",
            "DROP TRIGGER fail_it ON person_identifiers",
        ),
        (
            "CREATE TRIGGER fail_it BEFORE INSERT ON audit_log
             FOR EACH ROW EXECUTE FUNCTION fail_write()",
            "DROP TRIGGER fail_it ON audit_log",
        ),
    ] {
        f.execute(create).await;
        let (status, _) = f
            .post(REGISTER_PATH, newcomer("Cara", PHONE, "V-014"))
            .await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
        f.assert_nothing_written().await;
        f.execute(drop).await;
    }
    assert_no_event(&mut sub).await;

    // A returning check-in keeps the earlier visit and pass when it fails.
    let cara = f.ok(REGISTER_PATH, newcomer("Cara", PHONE, "V-014")).await["person_id"].clone();
    f.age_records().await;
    f.execute(
        "CREATE TRIGGER fail_it BEFORE INSERT ON audit_log
         FOR EACH ROW EXECUTE FUNCTION fail_write()",
    )
    .await;
    let (status, _) = f.post(CHECK_IN_PATH, returning(&cara, "V-020")).await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    let stored = rows(f.pool()).await;
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].status, "open");
    assert_eq!(
        passes(f.pool()).await,
        [("V-014".to_owned(), parse::<Uuid>(&cara))]
    );
    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_012_nfr_005_service_helpers_replay_captured_entries_in_the_callers_transaction() {
    let f = Fixture::new().await;
    let queued = newcomer("Cara", PHONE, "V-014");
    let visitor = NewVisitor::new(&parse(&queued)).unwrap();
    let visit = Visit::new(&parse(&queued)).unwrap();
    let captured = Utc::now() - TimeDelta::minutes(5);
    let entry = f.entry(&visit, captured);

    let mut tx = f.pool().begin().await.unwrap();
    register_walkin::register_walkin_in(&mut tx, &visitor, &entry)
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    f.assert_nothing_written().await;

    let mut tx = f.pool().begin().await.unwrap();
    let record = register_walkin::register_walkin_in(&mut tx, &visitor, &entry)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert!(record.person_created);
    assert!(matches!(record.outcome, ScanOutcome::CheckedIn { .. }));
    let stored = &rows(f.pool()).await[0];
    assert!(stored.offline_queued);
    assert_eq!(
        stored.time_in.timestamp_micros(),
        captured.timestamp_micros()
    );
    let (_, _, _, _, _, after) = &audit_rows(f.pool()).await[0];
    assert_eq!(after["offline_queued"], true);
    assert_eq!(after["client_entry_id"], json!(Uuid::nil()));

    // A replayed registration of a known Visitor names them, so the caller
    // can check them in instead.
    let mut tx = f.pool().begin().await.unwrap();
    let err = register_walkin::register_walkin_in(&mut tx, &visitor, &entry)
        .await
        .unwrap_err();
    drop(tx);
    let VisitorEntryError::AlreadyRegistered { person_id } = err else {
        panic!("expected AlreadyRegistered, got {err:?}");
    };
    assert_eq!(person_id, record.person_id);

    let at = |minutes| f.entry(&visit, captured + TimeDelta::minutes(minutes));
    let mut tx = f.pool().begin().await.unwrap();
    let err = checkin_existing::checkin_existing_in(&mut tx, person_id, true, &at(-1))
        .await
        .unwrap_err();
    assert!(matches!(
        err,
        VisitorEntryError::Attendance(AttendanceError::OutOfOrder { .. })
    ));
    let duplicate = checkin_existing::checkin_existing_in(&mut tx, person_id, false, &at(0))
        .await
        .unwrap();
    assert!(matches!(duplicate, ExistingOutcome::Duplicate(_)));
    let again = checkin_existing::checkin_existing_in(&mut tx, person_id, false, &at(2))
        .await
        .unwrap();
    assert!(matches!(again, ExistingOutcome::Recorded(_)));
    tx.commit().await.unwrap();
    assert_eq!(rows(f.pool()).await.len(), 2);
    assert_eq!(f.count("SELECT count(*) FROM people").await, 1);
    f.db.cleanup().await;
}
