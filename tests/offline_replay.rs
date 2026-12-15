//! Offline queue replay and exception parking tests against a real PostgreSQL
//! and `pgvector` server (FR-008, FR-010, NFR-002, NFR-004, NFR-005). Every
//! name and number is made up.

mod common;

use std::time::Duration;

use axum::Router;
use axum::http::{Method, StatusCode};
use chrono::{DateTime, TimeDelta, Utc};
use common::TestDb;
use common::operators::{
    audit_rows, create_kiosk, insert_operator, kiosk_session_cookie, request, send, sign_in,
};
use facerecog::attendance::{self, ScanRequest};
use facerecog::kiosks::KioskMode;
use facerecog::realtime::bus::{Received, Subscription};
use facerecog::sync_exceptions::replay::{
    self, Application, ApplyError, BATCH_TOO_LARGE_MESSAGE, MAX_BATCH_ENTRIES, REPLAY_PATH,
};
use facerecog::sync_exceptions::{FailureCode, QueuedEntry, QueuedPayload};
use facerecog::visitors::register_walkin::REGISTER_PATH;
use facerecog::{AppState, router};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const GUARD_PASSWORD: &str = "copper kettle meadow 42";
/// No real learner has this `LRN`.
const LRN: &str = "000000000142";
const STUDENT_NO: &str = "2026-00142";
const PHONE: &str = "09171234567";

struct Fixture {
    db: TestDb,
    state: AppState,
    app: Router,
    guard_id: Uuid,
    kiosk: Uuid,
    other_kiosk: Uuid,
    cookie: String,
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
        let guard_id = insert_operator(&pool, "guard.one", "guard", GUARD_PASSWORD).await;
        let kiosk = create_kiosk(&pool, "Gate A").await;
        let other_kiosk = create_kiosk(&pool, "Gate B").await;
        let cookie = kiosk_session_cookie(&pool, guard_id, kiosk).await;
        let ana = insert_person(&pool, "Ana", "active").await;
        add_identifier(&pool, ana, "LRN", LRN).await;
        add_identifier(&pool, ana, "STUDENT_NO", STUDENT_NO).await;
        let state = AppState::new(pool);
        let dist = std::env::temp_dir().join("facerecog-replay-tests-no-spa");
        let app = router(state.clone(), &dist);
        Self {
            db,
            state,
            app,
            guard_id,
            kiosk,
            other_kiosk,
            cookie,
            ana,
            now: Utc::now(),
        }
    }

    fn pool(&self) -> &PgPool {
        &self.db.pool
    }

    fn ago(&self, minutes: i64) -> DateTime<Utc> {
        self.now - TimeDelta::minutes(minutes)
    }

    async fn post(&self, cookie: &str, path: &str, body: Value) -> (StatusCode, Value) {
        let request = request(Method::POST, path, Some(cookie), Some(body));
        let (status, _, body) = send(&self.app, request).await;
        (status, body)
    }

    async fn send_batch(&self, entries: &[Value]) -> (StatusCode, Value) {
        let body = json!({ "client_sent_at": Utc::now(), "entries": entries });
        self.post(&self.cookie, REPLAY_PATH, body).await
    }

    /// Replays a batch, expects HTTP 200, and returns its results.
    async fn replay(&self, entries: &[Value]) -> Vec<Value> {
        let (status, body) = self.send_batch(entries).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["results"].as_array().unwrap().clone()
    }

    async fn replay_one(&self, entry: Value) -> Value {
        self.replay(&[entry]).await.remove(0)
    }

    /// A queued `Manual Check-In` of Ana.
    fn manual(&self, minutes_ago: i64, mode: &str) -> Value {
        json!({
            "client_entry_id": Uuid::new_v4(),
            "kind": "manual_check_in",
            "queued_at": self.ago(minutes_ago),
            "mode": mode,
            "identifier_type": "STUDENT_NO",
            "identifier_value": STUDENT_NO,
            "reason": "offline_capture",
        })
    }

    fn visitor(&self, minutes_ago: i64, pass_no: &str) -> Value {
        with(
            walk_in(pass_no),
            json!({
                "client_entry_id": Uuid::new_v4(),
                "kind": "walk_in_visitor",
                "queued_at": self.ago(minutes_ago),
                "mode": "auto",
            }),
        )
    }

    /// A live face scan of Ana.
    async fn scan(&self, kiosk_id: Uuid, minutes_ago: i64, mode: KioskMode) {
        let outcome = attendance::record_scan(
            self.pool(),
            &self.state.realtime,
            ScanRequest {
                person_id: self.ana,
                kiosk_id,
                mode,
                scanned_at: self.ago(minutes_ago),
            },
        )
        .await
        .unwrap();
        assert!(outcome.is_recorded(), "{outcome:?}");
    }

    async fn count(&self, sql: &'static str) -> i64 {
        sqlx::query_scalar(sql)
            .fetch_one(self.pool())
            .await
            .unwrap()
    }

    /// Every row a replay can write, as text.
    async fn written(&self) -> String {
        let rows: Vec<String> = sqlx::query_scalar(
            "SELECT to_jsonb(a)::text FROM attendance_records AS a
             UNION ALL SELECT to_jsonb(r)::text FROM offline_replay_receipts AS r
             UNION ALL SELECT to_jsonb(e)::text FROM offline_sync_exceptions AS e
             UNION ALL SELECT to_jsonb(l)::text FROM audit_log AS l",
        )
        .fetch_all(self.pool())
        .await
        .unwrap();
        rows.join("\n")
    }

    /// `Attendance Records` as JSON, oldest check-in first.
    async fn records(&self) -> Vec<Value> {
        sqlx::query_scalar("SELECT to_jsonb(a) FROM attendance_records AS a ORDER BY time_in")
            .fetch_all(self.pool())
            .await
            .unwrap()
    }

    async fn exceptions(&self) -> Vec<Value> {
        sqlx::query_scalar(
            "SELECT to_jsonb(e) FROM offline_sync_exceptions AS e ORDER BY queued_at",
        )
        .fetch_all(self.pool())
        .await
        .unwrap()
    }
}

fn with(mut base: Value, extra: Value) -> Value {
    if let (Some(base), Value::Object(extra)) = (base.as_object_mut(), extra) {
        base.extend(extra);
    }
    base
}

fn walk_in(pass_no: &str) -> Value {
    json!({
        "given_name": "Cara", "family_name": "Reyes", "contact_number": PHONE,
        "is_minor": false, "visit_purpose": "Enrollment inquiry",
        "visit_host": "Registrar office", "pass_no": pass_no,
    })
}

async fn insert_person(pool: &PgPool, given: &str, status: &str) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO people (person_type, given_name, family_name, status, archived_at)
         VALUES ('student', $1, 'Santos', $2, CASE WHEN $2 = 'archived' THEN now() END)
         RETURNING id",
    )
    .bind(given)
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

fn parse<T: serde::de::DeserializeOwned>(value: &Value) -> T {
    serde_json::from_value(value.clone()).unwrap()
}

fn field<'a>(results: &'a [Value], name: &str) -> Vec<&'a str> {
    results
        .iter()
        .map(|result| result[name].as_str().unwrap_or("null"))
        .collect()
}

/// The next event as `(type, payload)`.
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
// Valid entries
// ---------------------------------------------------------------------------

#[tokio::test]
async fn fr_008_fr_010_nfr_005_mixed_batch_replays_in_captured_order() {
    let f = Fixture::new().await;
    // The Kiosk is in another mode by now. The captured mode must win.
    sqlx::query("UPDATE kiosks SET mode = 'check_in'")
        .execute(f.pool())
        .await
        .unwrap();
    let ana_in = f.manual(240, "auto");
    let visitor_in = f.visitor(200, "PASS_NO:V-014");
    let ana_out = with(
        f.manual(120, "check_out"),
        json!({ "identifier_type": null, "identifier_value": "STUDENT_NO:2026-00142" }),
    );
    let visitor_out = with(
        f.manual(60, "auto"),
        json!({ "identifier_type": "PASS_NO", "identifier_value": "v-014" }),
    );
    let mut sub = f.state.realtime.subscribe();

    // Sent in the wrong order on purpose.
    let results = f
        .replay(&[
            visitor_out.clone(),
            ana_out.clone(),
            visitor_in.clone(),
            ana_in.clone(),
        ])
        .await;

    assert_eq!(field(&results, "status"), ["synced"; 4], "{results:?}");
    assert_eq!(
        field(&results, "outcome"),
        ["checked_in", "checked_in", "checked_out", "checked_out"]
    );
    for (result, (index, entry)) in results.iter().zip([
        (3, &ana_in),
        (2, &visitor_in),
        (1, &ana_out),
        (0, &visitor_out),
    ]) {
        assert_eq!(result["index"], index);
        assert_eq!(result["client_entry_id"], entry["client_entry_id"]);
        assert_eq!(result["failure_code"], Value::Null);
        assert_eq!(result["exception_id"], Value::Null);
    }

    let records = f.records().await;
    assert_eq!(records.len(), 2);
    for (record, in_ago, out_ago, pass_no) in [
        (&records[0], 240, 120, json!(null)),
        (&records[1], 200, 60, json!("V-014")),
    ] {
        assert_eq!(record["status"], "closed");
        assert_eq!(record["offline_queued"], true);
        assert_eq!(record["check_in_method"], "manual");
        assert_eq!(record["check_out_method"], "manual");
        assert_eq!(record["check_in_kiosk_id"], json!(f.kiosk));
        assert_eq!(record["check_in_operator_id"], json!(f.guard_id));
        assert_eq!(record["pass_no"], pass_no);
        for (column, ago) in [("time_in", in_ago), ("time_out", out_ago)] {
            let stored: DateTime<Utc> = parse(&record[column]);
            let captured = f.ago(ago).timestamp_micros();
            assert_eq!(stored.timestamp_micros(), captured, "{column}");
        }
    }

    // Each entry has its own Audit Log row, without names or the identifier.
    let audits = audit_rows(f.pool()).await;
    assert_eq!(
        audits.iter().map(|row| row.0.as_str()).collect::<Vec<_>>(),
        [
            "attendance.manual_check_in",
            "visitor.register_walkin",
            "attendance.manual_check_out",
            "attendance.manual_check_out",
        ]
    );
    for (audit, result) in audits.iter().zip(&results) {
        assert_eq!(audit.1, Some(f.guard_id));
        assert_eq!(audit.2.as_deref(), result["record_id"].as_str());
        assert_eq!(audit.5["offline_queued"], true);
        assert_eq!(audit.5["client_entry_id"], result["client_entry_id"]);
        let text = format!("{audit:?}");
        for private in ["Cara", "Ana", PHONE, STUDENT_NO, LRN] {
            assert!(!text.contains(private), "{private} in {text}");
        }
    }
    assert_eq!(audits[0].3, "Offline capture");
    assert_eq!(audits[2].5["kiosk_mode"], "check_out");

    for (result, change) in
        results
            .iter()
            .zip(["checked_in", "checked_in", "checked_out", "checked_out"])
    {
        let (name, payload) = next_event(&mut sub).await;
        assert_eq!(name, "attendance_updated");
        assert_eq!(payload["change"], change);
        assert_eq!(payload["record"]["id"], result["record_id"]);
        assert_eq!(payload["record"]["offline_queued"], true);
    }
    assert_no_event(&mut sub).await;
    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_010_entries_captured_at_the_same_time_replay_in_id_order() {
    let f = Fixture::new().await;
    let entry = |id: u128| {
        with(
            f.manual(30, "auto"),
            json!({ "client_entry_id": Uuid::from_u128(id) }),
        )
    };
    let results = f.replay(&[entry(2), entry(3), entry(1)]).await;
    let ids: Vec<Uuid> = results
        .iter()
        .map(|result| parse(&result["client_entry_id"]))
        .collect();
    assert_eq!(ids, [1, 2, 3].map(Uuid::from_u128));
    // The first one wins, and the other two are duplicates of it.
    assert_eq!(field(&results, "status"), ["synced", "parked", "parked"]);
    assert_eq!(results[1]["failure_code"], "duplicate_check_in");
    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_010_walk_in_who_already_exists_is_checked_in_not_duplicated() {
    let f = Fixture::new().await;
    let (status, online) = f.post(&f.cookie, REGISTER_PATH, walk_in("V-014")).await;
    assert_eq!(status, StatusCode::OK, "{online}");
    sqlx::query(
        "UPDATE attendance_records SET time_in = time_in - interval '3 hours',
             time_out = time_in - interval '2 hours', status = 'closed',
             check_out_method = 'manual'",
    )
    .execute(f.pool())
    .await
    .unwrap();

    let result = f.replay_one(f.visitor(60, "V-020")).await;

    assert_eq!(result["status"], "synced", "{result}");
    assert_eq!(result["outcome"], "checked_in");
    assert_eq!(
        f.count("SELECT count(*) FROM people WHERE person_type = 'visitor'")
            .await,
        1
    );
    let records = f.records().await;
    assert_eq!(records.len(), 2);
    assert_eq!(records[1]["person_id"], online["person_id"]);
    assert_eq!(records[1]["pass_no"], "V-020");
    assert_eq!(records[1]["offline_queued"], true);
    assert_eq!(records[0]["offline_queued"], false);
    assert_eq!(
        audit_rows(f.pool()).await.last().unwrap().0,
        "visitor.check_in"
    );
    f.db.cleanup().await;
}

// ---------------------------------------------------------------------------
// Retries
// ---------------------------------------------------------------------------

#[tokio::test]
async fn fr_010_retried_batches_never_record_or_park_twice() {
    let f = Fixture::new().await;
    let unknown = with(
        f.manual(90, "auto"),
        json!({ "identifier_value": "nobody" }),
    );
    let batch = [f.manual(120, "auto"), f.visitor(100, "V-014"), unknown];

    // The same batch twice at once, as after a lost response. Holding Ana's
    // lock until both requests wait makes them overlap on the first entry.
    let mut holder = f.pool().begin().await.unwrap();
    attendance::lock_person(&mut holder, f.ana).await.unwrap();
    let release = async {
        let waiting = "SELECT count(*) FROM pg_locks AS l
                       JOIN pg_database AS d ON d.oid = l.database
                       WHERE d.datname = current_database() AND NOT l.granted";
        while f.count(waiting).await < 2 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        holder.rollback().await.unwrap();
    };
    let (first, second, ()) = tokio::time::timeout(Duration::from_secs(20), async {
        tokio::join!(f.replay(&batch), f.replay(&batch), release)
    })
    .await
    .expect("both batches finish");
    for (a, b) in first.iter().zip(&second) {
        let mut statuses = [a["status"].as_str().unwrap(), b["status"].as_str().unwrap()];
        statuses.sort_unstable();
        assert!(
            [["already_synced", "synced"], ["already_parked", "parked"]].contains(&statuses),
            "{statuses:?}"
        );
        for same in ["record_id", "exception_id", "outcome", "failure_code"] {
            assert_eq!(a[same], b[same], "{same}");
        }
    }

    let before = f.written().await;
    let mut sub = f.state.realtime.subscribe();
    let third = f.replay(&batch).await;
    assert_eq!(
        field(&third, "status"),
        ["already_synced", "already_synced", "already_parked"]
    );
    assert_eq!(third[2]["failure_code"], "person_not_found");
    assert_eq!(f.written().await, before);
    assert_no_event(&mut sub).await;

    // A retry from a Kiosk whose clock drifted since still gets its answer.
    let body = json!({ "client_sent_at": f.ago(30), "entries": batch });
    let (_, body) = f.post(&f.cookie, REPLAY_PATH, body).await;
    assert_eq!(body["results"], json!(third));

    assert_eq!(f.records().await.len(), 2);
    assert_eq!(f.exceptions().await.len(), 1);
    assert_eq!(
        f.count("SELECT count(*) FROM people WHERE person_type = 'visitor'")
            .await,
        1
    );
    assert_eq!(audit_rows(f.pool()).await.len(), 3);
    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_010_retry_keeps_an_undone_entry_undone_and_is_scoped_to_the_kiosk() {
    let f = Fixture::new().await;
    let entry = f.manual(120, "auto");
    let first = f.replay_one(entry.clone()).await;
    sqlx::query("UPDATE attendance_records SET status = 'voided'")
        .execute(f.pool())
        .await
        .unwrap();

    let again = f.replay_one(entry.clone()).await;
    assert_eq!(again["status"], "already_synced");
    assert_eq!(again["record_id"], first["record_id"]);
    assert_eq!(f.records().await.len(), 1);

    // The same UUID from another Kiosk is another entry.
    let cookie = kiosk_session_cookie(f.pool(), f.guard_id, f.other_kiosk).await;
    let body = json!({ "client_sent_at": Utc::now(), "entries": [entry] });
    let (_, body) = f.post(&cookie, REPLAY_PATH, body).await;
    assert_eq!(body["results"][0]["status"], "synced", "{body}");
    assert_eq!(f.records().await.len(), 2);
    f.db.cleanup().await;
}

// ---------------------------------------------------------------------------
// LRN and unreadable entries
// ---------------------------------------------------------------------------

#[tokio::test]
async fn nfr_004_lrn_entries_are_rejected_and_stored_nowhere() {
    let f = Fixture::new().await;
    let mut sub = f.state.realtime.subscribe();
    let typed = |extra: Value| with(f.manual(60, "auto"), extra);
    let batch = [
        typed(json!({ "identifier_type": "LRN", "identifier_value": LRN })),
        typed(json!({ "identifier_type": null, "identifier_value": format!("LRN:{LRN}") })),
        typed(json!({ "identifier_value": format!("lrn: {LRN}") })),
        typed(json!({ "note": format!("LRN {LRN}") })),
        // Ana's LRN typed as another number. It matches nobody, so it would
        // otherwise be parked.
        typed(json!({ "identifier_value": LRN })),
        typed(json!({ "identifier_value": "0000-0000-0142" })),
        typed(json!({ "identifier_value": "nobody", "note": format!("Maybe {LRN}") })),
        with(
            f.visitor(60, "V-014"),
            json!({ "pass_no": format!("LRN:{LRN}") }),
        ),
    ];

    let results = f.replay(&batch).await;

    assert_eq!(results.len(), batch.len());
    for result in &results {
        assert_eq!(result["status"], "rejected", "{result}");
        assert_eq!(result["failure_code"], "lrn_not_allowed");
        assert_eq!(result["exception_id"], Value::Null);
        assert_eq!(result["record_id"], Value::Null);
        assert!(!result.to_string().contains(LRN));
    }
    assert_eq!(f.written().await, "");
    assert_eq!(
        f.count("SELECT count(*) FROM people WHERE person_type = 'visitor'")
            .await,
        0
    );
    assert_no_event(&mut sub).await;
    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_010_unreadable_entries_do_not_block_the_batch() {
    let f = Fixture::new().await;
    let id = Uuid::new_v4();
    let results = f
        .replay(&[
            json!("not an entry"),
            json!({ "client_entry_id": id, "kind": "manual_check_in" }),
            with(
                f.manual(80, "auto"),
                json!({ "identifier_type": null, "identifier_value": "Ana Santos" }),
            ),
            f.manual(60, "auto"),
        ])
        .await;
    assert_eq!(
        field(&results, "status"),
        ["synced", "rejected", "rejected", "rejected"]
    );
    assert_eq!(
        field(&results, "failure_code"),
        [
            "null",
            "malformed_entry",
            "malformed_entry",
            "unsupported_identifier"
        ]
    );
    assert_eq!(results[1]["client_entry_id"], Value::Null);
    assert_eq!(results[2]["client_entry_id"], json!(id));
    assert!(f.exceptions().await.is_empty());
    f.db.cleanup().await;
}

// ---------------------------------------------------------------------------
// Parked entries
// ---------------------------------------------------------------------------

#[tokio::test]
async fn fr_008_fr_010_nfr_005_failed_entries_park_alone_with_a_live_alert() {
    let f = Fixture::new().await;
    let archived = insert_person(f.pool(), "Ben", "archived").await;
    add_identifier(f.pool(), archived, "STUDENT_NO", "2026-00200").await;
    let inactive = insert_person(f.pool(), "Dan", "inactive").await;
    add_identifier(f.pool(), inactive, "EMPLOYEE_NO", "E-7").await;
    for (given, number) in [("Eva", "ab-1"), ("Fay", "AB-1")] {
        let person = insert_person(f.pool(), given, "active").await;
        add_identifier(f.pool(), person, "STUDENT_NO", number).await;
    }
    let claimed = insert_operator(f.pool(), "guard.two", "guard", GUARD_PASSWORD).await;
    let numbered = |ago, value: &str| {
        with(
            f.manual(ago, "auto"),
            json!({ "identifier_value": value, "queued_by_operator_id": claimed }),
        )
    };
    let batch = [
        f.manual(200, "check_in"),
        numbered(190, "2026-99999"),
        numbered(180, "2026-00200"),
        with(
            numbered(170, "EMPLOYEE_NO:E-7"),
            json!({ "identifier_type": null }),
        ),
        numbered(160, "Ab-1"),
        numbered(150, " "),
        with(f.visitor(140, "V-014"), json!({ "contact_number": "12" })),
        with(
            f.manual(130, "check_out"),
            json!({ "reason": "other", "queued_by_operator_id": Uuid::new_v4() }),
        ),
        f.manual(120, "check_out"),
    ];
    let mut sub = f.state.realtime.subscribe();

    let results = f.replay(&batch).await;

    // The entries before and after the parked ones still committed.
    assert_eq!(results[0]["outcome"], "checked_in");
    assert_eq!(results[8]["outcome"], "checked_out");
    assert_eq!(f.records().await.len(), 1);
    let parked = &results[1..8];
    assert_eq!(field(parked, "status"), ["parked"; 7]);
    let codes = [
        "person_not_found",
        "person_not_active",
        "person_not_active",
        "ambiguous_identifier",
        "invalid_entry",
        "invalid_entry",
        "invalid_entry",
    ];
    assert_eq!(field(parked, "failure_code"), codes);

    let stored = f.exceptions().await;
    assert_eq!(stored.len(), 7);
    let audits: Vec<_> = audit_rows(f.pool())
        .await
        .into_iter()
        .filter(|row| row.0 == "offline_sync.exception_parked")
        .collect();
    assert_eq!(audits.len(), 7);
    assert_eq!(next_event(&mut sub).await.0, "attendance_updated");
    for (index, (exception, result)) in stored.iter().zip(parked).enumerate() {
        assert_eq!(exception["id"], result["exception_id"]);
        assert_eq!(exception["client_entry_id"], result["client_entry_id"]);
        assert_eq!(exception["kiosk_id"], json!(f.kiosk));
        assert_eq!(exception["status"], "pending");
        assert_eq!(exception["failure_code"], codes[index]);

        let audit = &audits[index];
        assert_eq!(audit.1, Some(f.guard_id));
        assert_eq!(audit.2.as_deref(), exception["id"].as_str());
        assert_eq!(audit.5["failure_code"], codes[index]);

        let (name, payload) = next_event(&mut sub).await;
        assert_eq!(name, "sync_exception_parked");
        assert_eq!(payload["exception_id"], exception["id"]);
        assert_eq!(payload["kiosk_name"], "Gate A");
        assert_eq!(payload["failure_code"], codes[index]);
        assert_eq!(payload["pending_count"], index as i64 + 1);
        for private in [
            "2026-99999",
            "2026-00200",
            "E-7",
            "Cara",
            "Reyes",
            "Enrollment",
        ] {
            assert!(!payload.to_string().contains(private), "{payload}");
            assert!(!format!("{audit:?}").contains(private), "{audit:?}");
        }
    }
    assert_eq!(next_event(&mut sub).await.0, "attendance_updated");

    // The stored payload keeps what a Guard needs to fix the entry.
    assert_eq!(stored[2]["payload"]["identifier_type"], "EMPLOYEE_NO");
    assert_eq!(stored[2]["payload"]["identifier_value"], "E-7");
    assert_eq!(stored[2]["queued_by_operator_id"], json!(claimed));
    assert_eq!(stored[5]["entry_kind"], "walk_in_visitor");
    assert_eq!(stored[5]["payload"]["given_name"], "Cara");
    assert_eq!(
        stored[5]["failure_detail"],
        "Enter a contact number with 7 to 15 digits."
    );
    assert_eq!(stored[6]["entry_kind"], "manual_check_out");
    // An Operator id the browser made up is dropped.
    assert_eq!(stored[6]["queued_by_operator_id"], Value::Null);
    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_010_entries_with_more_than_five_minutes_clock_skew_park() {
    let f = Fixture::new().await;
    for drift in [-6, 6] {
        let entries = [f.manual(60, "auto"), f.visitor(50, "V-014")];
        let sent_at = Utc::now() + TimeDelta::minutes(drift);
        let body = json!({ "client_sent_at": sent_at, "entries": entries });
        let (status, body) = f.post(&f.cookie, REPLAY_PATH, body).await;
        assert_eq!(status, StatusCode::OK);
        for result in body["results"].as_array().unwrap() {
            assert_eq!(result["status"], "parked", "{result}");
            assert_eq!(result["failure_code"], "clock_skew");
        }
    }
    assert!(f.records().await.is_empty());

    // A correct clock now, but not when these were captured.
    let reset = with(
        f.manual(0, "auto"),
        json!({ "queued_at": "1970-01-01T00:03:00Z" }),
    );
    let results = f
        .replay(&[f.manual(-10, "auto"), reset, f.manual(600, "auto")])
        .await;
    assert_eq!(field(&results, "status"), ["parked", "synced", "parked"]);
    assert_eq!(results[2]["failure_code"], "clock_skew");
    assert_eq!(f.exceptions().await.len(), 6);
    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_010_online_records_survive_conflicting_entries() {
    let f = Fixture::new().await;
    // Gate B checked Ana in and out, then in again, while Gate A was offline.
    f.scan(f.other_kiosk, 180, KioskMode::Auto).await;
    f.scan(f.other_kiosk, 120, KioskMode::Auto).await;
    let closed = f.records().await;
    assert_eq!(closed[0]["status"], "closed");

    let no_open = f.replay_one(f.manual(100, "check_out")).await;
    assert_eq!(no_open["failure_code"], "no_active_check_in");

    f.scan(f.other_kiosk, 60, KioskMode::Auto).await;
    // Gate B handed this pass to another Visitor.
    let gate_b = kiosk_session_cookie(f.pool(), f.guard_id, f.other_kiosk).await;
    let other = with(
        walk_in("V-014"),
        json!({ "given_name": "Dina", "contact_number": "09180000002" }),
    );
    let (status, body) = f.post(&gate_b, REGISTER_PATH, other).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    let online = f.records().await;
    let people = f.count("SELECT count(*) FROM people").await;
    let results = f
        .replay(&[
            f.manual(150, "auto"),
            f.manual(90, "check_in"),
            f.manual(60, "check_out"),
            f.manual(30, "check_in"),
            f.visitor(20, "v-014"),
        ])
        .await;
    assert_eq!(field(&results, "status"), ["parked"; 5]);
    assert_eq!(
        field(&results, "failure_code"),
        [
            "out_of_order",
            "out_of_order",
            "duplicate_check_in",
            "open_session_elsewhere",
            "pass_no_in_use"
        ]
    );
    assert_eq!(f.records().await, online);
    assert_eq!(f.count("SELECT count(*) FROM people").await, people);
    assert_eq!(f.exceptions().await.len(), 6);

    // Leaving through Gate A is no conflict.
    let left = f.replay_one(f.manual(10, "auto")).await;
    assert_eq!(left["outcome"], "checked_out", "{left}");
    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_010_check_in_still_ends_a_stale_or_same_kiosk_session() {
    let f = Fixture::new().await;
    // Left open at Gate B yesterday, then checked in twice at Gate A.
    f.scan(f.other_kiosk, 30 * 60, KioskMode::CheckIn).await;
    let results = f
        .replay(&[f.manual(120, "check_in"), f.manual(60, "check_in")])
        .await;
    assert_eq!(field(&results, "status"), ["synced"; 2], "{results:?}");
    let records = f.records().await;
    assert_eq!(
        field(&records, "status"),
        ["missed_checkout", "missed_checkout", "open"]
    );
    f.db.cleanup().await;
}

// ---------------------------------------------------------------------------
// Authorization
// ---------------------------------------------------------------------------

#[tokio::test]
async fn nfr_002_replay_needs_a_live_kiosk_session_and_the_entry_permissions() {
    let f = Fixture::new().await;
    let batch = json!({
        "client_sent_at": Utc::now(),
        "entries": [f.manual(60, "auto"), f.visitor(50, "V-014")],
    });

    let anonymous = request(Method::POST, REPLAY_PATH, None, Some(batch.clone()));
    assert_eq!(send(&f.app, anonymous).await.0, StatusCode::UNAUTHORIZED);
    let (dashboard, _) = sign_in(&f.app, "guard.one", GUARD_PASSWORD).await;
    let (status, _) = f.post(&dashboard, REPLAY_PATH, batch.clone()).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // One missing permission refuses the whole batch before any write.
    for key in ["kiosk.manual_check_in", "kiosk.visitor_register"] {
        sqlx::query(
            "UPDATE operators SET permissions = jsonb_build_object($2::text, false) WHERE id = $1",
        )
        .bind(f.guard_id)
        .bind(key)
        .execute(f.pool())
        .await
        .unwrap();
        let (status, _) = f.post(&f.cookie, REPLAY_PATH, batch.clone()).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{key}");
    }
    let many = vec![json!({}); MAX_BATCH_ENTRIES + 1];
    let (status, body) = f.send_batch(&many).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["message"], BATCH_TOO_LARGE_MESSAGE);
    assert_eq!(f.written().await, "");

    // An Unattended Kiosk replays by itself, without re-authentication.
    sqlx::raw_sql(
        "UPDATE operators SET permissions = '{}'; UPDATE kiosks SET lock_mode = 'unattended'",
    )
    .execute(f.pool())
    .await
    .unwrap();
    let (status, body) = f.post(&f.cookie, REPLAY_PATH, batch.clone()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["results"][0]["status"], "synced");
    assert_eq!(body["results"][1]["status"], "synced");

    // A takeover ends the session.
    kiosk_session_cookie(f.pool(), f.guard_id, f.kiosk).await;
    let (status, _) = f.post(&f.cookie, REPLAY_PATH, batch).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    f.db.cleanup().await;
}

// ---------------------------------------------------------------------------
// Reuse by exception resolution
// ---------------------------------------------------------------------------

#[tokio::test]
async fn fr_010_a_parked_payload_can_be_applied_to_a_known_person() {
    let f = Fixture::new().await;
    f.replay_one(with(
        f.manual(90, "auto"),
        json!({ "identifier_value": "2026-0O142" }),
    ))
    .await;
    let stored = f.exceptions().await.remove(0);
    let mut entry = QueuedEntry {
        client_entry_id: parse(&stored["client_entry_id"]),
        queued_at: parse(&stored["queued_at"]),
        queued_by_operator_id: None,
        payload: parse::<QueuedPayload>(&stored["payload"]),
    };

    let mut tx = f.pool().begin().await.unwrap();
    let apply = |person_id| Application {
        kiosk_id: f.kiosk,
        operator_id: f.guard_id,
        entry: &entry,
        person_id,
        audit_context: json!({ "exception_id": stored["id"] }),
    };
    // A failed try leaves the transaction usable.
    let failed = replay::apply_in(&mut tx, &apply(None)).await;
    assert!(
        matches!(&failed, Err(ApplyError::Failed(failure)) if failure.code == FailureCode::PersonNotFound),
        "{failed:?}"
    );
    let matched = replay::apply_in(&mut tx, &apply(Some(f.ana)))
        .await
        .unwrap();
    assert_eq!(matched.session().unwrap().person_id, f.ana);
    tx.rollback().await.unwrap();

    // Or with the identifier corrected.
    if let QueuedPayload::ManualCheckIn(manual) = &mut entry.payload {
        manual.identifier_value = STUDENT_NO.to_owned();
    }
    entry.payload.normalize().unwrap();
    let mut tx = f.pool().begin().await.unwrap();
    let application = Application {
        kiosk_id: f.kiosk,
        operator_id: f.guard_id,
        entry: &entry,
        person_id: None,
        audit_context: json!({}),
    };
    let edited = replay::apply_in(&mut tx, &application).await.unwrap();
    assert_eq!(edited.session().unwrap().person_id, f.ana);
    tx.commit().await.unwrap();
    assert_eq!(f.records().await[0]["offline_queued"], true);
    f.db.cleanup().await;
}
