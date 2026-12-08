//! Audited Guard Undo tests against a real PostgreSQL + `pgvector` server
//! (FR-006, FR-008, NFR-002, NFR-005).

mod common;

use std::time::Duration;

use axum::Router;
use axum::http::{Method, StatusCode};
use chrono::{DateTime, TimeDelta, Utc};
use common::TestDb;
use common::operators::{insert_operator, kiosk_session_cookie, request, send, sign_in, store_pin};
use facerecog::attendance::undo::{
    self, UNDO_CHECK_IN_HAS_CHECK_OUT_MESSAGE, UNDO_EXPIRED_MESSAGE,
    UNDO_NEWER_OPEN_SESSION_MESSAGE, UNDO_OTHER_NEEDS_NOTE_MESSAGE, UNDO_REAUTH_REQUIRED_MESSAGE,
    UNDO_UNAVAILABLE_MESSAGE,
};
use facerecog::attendance::undo_http::UNDO_PATH;
use facerecog::attendance::{self, ScanOutcome, ScanRequest, UndoAction, UndoGrant};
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
const WRONG_PIN: &str = "112233";
const WAIT: Duration = Duration::from_secs(5);

struct Fixture {
    db: TestDb,
    state: AppState,
    app: Router,
    guard_id: Uuid,
    other_guard_id: Uuid,
    kiosk: Uuid,
    /// `Kiosk` session cookie of `guard.one` on `kiosk`.
    kiosk_cookie: String,
    person: Uuid,
}

impl Fixture {
    async fn new() -> Self {
        let db = TestDb::migrated().await;
        let pool = db.pool.clone();
        let guard_id = insert_operator(&pool, "guard.one", "guard", GUARD_PASSWORD).await;
        let other_guard_id = insert_operator(&pool, "guard.two", "guard", OTHER_PASSWORD).await;
        store_pin(&pool, guard_id, PIN).await;
        let kiosk = insert_kiosk(&pool, "Gate A").await;
        let kiosk_cookie = kiosk_session_cookie(&pool, guard_id, kiosk).await;
        let person = insert_person(&pool).await;
        // Let one test record a check-in and its check-out seconds apart.
        sqlx::query("UPDATE institution_profile SET scan_cooldown_seconds = 1 WHERE id = 1")
            .execute(&pool)
            .await
            .unwrap();
        let state = AppState::new(pool);
        let dist = std::env::temp_dir().join("facerecog-undo-tests-no-spa");
        let app = router(state.clone(), &dist);
        Self {
            db,
            state,
            app,
            guard_id,
            other_guard_id,
            kiosk,
            kiosk_cookie,
            person,
        }
    }

    fn pool(&self) -> &PgPool {
        &self.db.pool
    }

    /// Records a face scan `seconds_ago` at the fixture `Kiosk`.
    async fn scan(&self, mode: KioskMode, seconds_ago: i64) -> ScanOutcome {
        let outcome = attendance::record_scan(
            self.pool(),
            &self.state.realtime,
            ScanRequest {
                person_id: self.person,
                kiosk_id: self.kiosk,
                mode,
                scanned_at: Utc::now() - TimeDelta::seconds(seconds_ago),
            },
        )
        .await
        .expect("scan records");
        assert!(outcome.is_recorded(), "{outcome:?}");
        outcome
    }

    /// Opens an Undo window for `outcome` starting at `issued_at`.
    fn grant(&self, outcome: &ScanOutcome, issued_at: DateTime<Utc>) -> UndoGrant {
        self.state
            .undo_tokens
            .issue_for_outcome(self.kiosk, outcome, issued_at, TimeDelta::seconds(30))
            .unwrap()
            .expect("a recorded scan opens an Undo window")
    }

    async fn undo(&self, cookie: &str, body: Value) -> (StatusCode, Value) {
        let (status, _, body) = send(
            &self.app,
            request(Method::POST, UNDO_PATH, Some(cookie), Some(body)),
        )
        .await;
        (status, body)
    }

    async fn set_lock_mode(&self, lock_mode: &str) {
        sqlx::query("UPDATE kiosks SET lock_mode = $2 WHERE id = $1")
            .bind(self.kiosk)
            .bind(lock_mode)
            .execute(self.pool())
            .await
            .unwrap();
    }
}

async fn insert_kiosk(pool: &PgPool, name: &str) -> Uuid {
    sqlx::query_scalar("INSERT INTO kiosks (name) VALUES ($1) RETURNING id")
        .bind(name)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn insert_person(pool: &PgPool) -> Uuid {
    sqlx::query_scalar(
        "INSERT INTO people (person_type, academic_level, given_name, family_name)
         VALUES ('student', 'jhs', 'Ana', 'Santos') RETURNING id",
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

fn body(grant: &UndoGrant, reason: &str) -> Value {
    json!({ "undo_token": grant.token.to_hex(), "reason": reason })
}

fn with(mut base: Value, extra: Value) -> Value {
    if let (Some(base), Value::Object(extra)) = (base.as_object_mut(), extra) {
        base.extend(extra);
    }
    base
}

#[derive(Debug, PartialEq, Eq, sqlx::FromRow)]
struct Row {
    status: String,
    time_out: Option<DateTime<Utc>>,
    check_out_method: Option<String>,
    check_out_kiosk_id: Option<Uuid>,
}

async fn row(pool: &PgPool, id: Uuid) -> Row {
    sqlx::query_as(
        "SELECT status, time_out, check_out_method, check_out_kiosk_id
         FROM attendance_records WHERE id = $1",
    )
    .bind(id)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn record_count(pool: &PgPool) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM attendance_records")
        .fetch_one(pool)
        .await
        .unwrap()
}

/// `(action, actor_operator_id, entity_id, reason, before_state, after_state)`
/// of every Guard Undo `Audit Log` row, oldest first.
async fn undo_audits(pool: &PgPool) -> Vec<(String, Option<Uuid>, String, String, Value, Value)> {
    sqlx::query_as(
        "SELECT action, actor_operator_id, entity_id, reason, before_state, after_state
         FROM audit_log WHERE action LIKE 'attendance.undo%' ORDER BY occurred_at, id",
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

fn record_id(outcome: &ScanOutcome) -> Uuid {
    outcome.session().unwrap().record_id
}

#[tokio::test]
async fn fr_006_fr_008_nfr_005_attended_undo_voids_check_in_with_audit_and_live_update() {
    let f = Fixture::new().await;
    let mut sub = f.state.realtime.subscribe();
    let check_in = f.scan(KioskMode::Auto, 0).await;
    let id = record_id(&check_in);
    assert_eq!(
        next_attendance_event(&mut sub).await,
        (id, AttendanceChange::CheckedIn, "open".to_owned())
    );
    let grant = f.grant(&check_in, Utc::now());
    assert_eq!(grant.action, UndoAction::CheckIn);

    let (status, undone) = f
        .undo(&f.kiosk_cookie, body(&grant, "wrong_person_matched"))
        .await;
    assert_eq!(status, StatusCode::OK, "{undone}");
    assert_eq!(undone["action"], "check_in");
    assert_eq!(undone["status"], "voided");
    assert_eq!(undone["record"]["record_id"], json!(id));
    assert_eq!(undone["record"]["time_out"], Value::Null);
    assert_eq!(undone["reason"], "wrong_person_matched");
    assert_eq!(undone["audit_reason"], "Wrong person matched");
    assert_eq!(undone["undone_by"]["operator_id"], json!(f.guard_id));
    assert_eq!(undone["undone_by"]["username"], "guard.one");
    assert_eq!(undone["undone_by"]["reauth_method"], Value::Null);

    // Never hard-deleted: the row stays, marked voided.
    assert_eq!(record_count(f.pool()).await, 1);
    assert_eq!(
        row(f.pool(), id).await,
        Row {
            status: "voided".into(),
            time_out: None,
            check_out_method: None,
            check_out_kiosk_id: None,
        }
    );

    let audits = undo_audits(f.pool()).await;
    assert_eq!(audits.len(), 1);
    let (action, actor, entity, reason, before, after) = &audits[0];
    assert_eq!(action, "attendance.undo_check_in");
    assert_eq!(*actor, Some(f.guard_id));
    assert_eq!(entity, &id.to_string());
    assert_eq!(reason, "Wrong person matched");
    assert_eq!(before, &json!({ "status": "open", "time_out": null }));
    assert_eq!(after["status"], "voided");
    assert_eq!(after["undo_action"], "check_in");
    assert_eq!(after["undo_reason"], "wrong_person_matched");
    assert_eq!(after["kiosk_id"], json!(f.kiosk));
    assert_eq!(after["session_operator_id"], json!(f.guard_id));
    assert_eq!(after["reauth_method"], Value::Null);
    assert!(undone["audit_log_id"].as_i64().is_some());

    // FR-008: the live dashboard sees the Undo after commit.
    assert_eq!(
        next_attendance_event(&mut sub).await,
        (id, AttendanceChange::Undone, "voided".to_owned())
    );

    // Single use: the same token is gone.
    let (status, again) = f
        .undo(&f.kiosk_cookie, body(&grant, "wrong_person_matched"))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{again}");
    assert_eq!(again["message"], UNDO_UNAVAILABLE_MESSAGE);
    assert_eq!(undo_audits(f.pool()).await.len(), 1);
    assert_no_event(&mut sub).await;
    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_006_nfr_005_undo_reverts_check_out_to_open_with_empty_time_out() {
    let f = Fixture::new().await;
    let check_in = f.scan(KioskMode::Auto, 3).await;
    let check_out = f.scan(KioskMode::Auto, 1).await;
    let id = record_id(&check_in);
    assert_eq!(record_id(&check_out), id);
    let closed = row(f.pool(), id).await;
    assert_eq!(closed.status, "closed");
    let time_out = closed.time_out.expect("check-out recorded");
    let mut sub = f.state.realtime.subscribe();
    let grant = f.grant(&check_out, Utc::now());
    assert_eq!(grant.action, UndoAction::CheckOut);

    let (status, undone) = f
        .undo(&f.kiosk_cookie, body(&grant, "accidental_scan"))
        .await;
    assert_eq!(status, StatusCode::OK, "{undone}");
    assert_eq!(undone["action"], "check_out");
    assert_eq!(undone["status"], "open");
    assert_eq!(undone["record"]["time_out"], Value::Null);
    assert_eq!(
        row(f.pool(), id).await,
        Row {
            status: "open".into(),
            time_out: None,
            check_out_method: None,
            check_out_kiosk_id: None,
        }
    );

    let audits = undo_audits(f.pool()).await;
    assert_eq!(audits.len(), 1);
    let (action, actor, _, reason, before, after) = &audits[0];
    assert_eq!(action, "attendance.undo_check_out");
    assert_eq!(*actor, Some(f.guard_id));
    assert_eq!(reason, "Accidental scan");
    assert_eq!(before["status"], "closed");
    assert_eq!(
        before["time_out"]
            .as_str()
            .unwrap()
            .parse::<DateTime<Utc>>()
            .unwrap(),
        time_out
    );
    assert_eq!(before["check_out_method"], "face");
    assert_eq!(before["check_out_kiosk_id"], json!(f.kiosk));
    assert_eq!(after["status"], "open");
    assert_eq!(after["time_out"], Value::Null);
    assert_eq!(after["check_out_method"], Value::Null);
    assert_eq!(after["undo_action"], "check_out");
    assert_eq!(
        next_attendance_event(&mut sub).await,
        (id, AttendanceChange::Undone, "open".to_owned())
    );
    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_006_expired_undo_window_is_rejected_and_writes_nothing() {
    let f = Fixture::new().await;
    let check_in = f.scan(KioskMode::Auto, 0).await;
    let id = record_id(&check_in);
    let stale = f.grant(&check_in, Utc::now() - TimeDelta::seconds(31));

    let (status, refused) = f
        .undo(&f.kiosk_cookie, body(&stale, "accidental_scan"))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"], "conflict");
    assert_eq!(refused["message"], UNDO_EXPIRED_MESSAGE);
    assert_eq!(row(f.pool(), id).await.status, "open");
    assert!(undo_audits(f.pool()).await.is_empty());

    // The window comes from the configured `undo_window_seconds`.
    sqlx::query("UPDATE institution_profile SET undo_window_seconds = 5 WHERE id = 1")
        .execute(f.pool())
        .await
        .unwrap();
    let grant = undo::issue_for_outcome(f.pool(), &f.state.undo_tokens, f.kiosk, &check_in)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(grant.expires_at - grant.issued_at, TimeDelta::seconds(5));
    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_006_closed_session_guard_refuses_voiding_a_checked_out_check_in() {
    let f = Fixture::new().await;
    let check_in = f.scan(KioskMode::Auto, 3).await;
    let check_in_grant = f.grant(&check_in, Utc::now());
    let check_out = f.scan(KioskMode::Auto, 1).await;
    let check_out_grant = f.grant(&check_out, Utc::now());
    let id = record_id(&check_in);

    let (status, refused) = f
        .undo(
            &f.kiosk_cookie,
            body(&check_in_grant, "wrong_person_matched"),
        )
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["message"], UNDO_CHECK_IN_HAS_CHECK_OUT_MESSAGE);
    assert_eq!(row(f.pool(), id).await.status, "closed");
    assert!(undo_audits(f.pool()).await.is_empty());

    // Undoing the check-out first reopens the session. The refused check-in
    // token was kept, so it can now void the session.
    let (status, undone) = f
        .undo(&f.kiosk_cookie, body(&check_out_grant, "accidental_scan"))
        .await;
    assert_eq!(status, StatusCode::OK, "{undone}");
    let (status, undone) = f
        .undo(
            &f.kiosk_cookie,
            body(&check_in_grant, "wrong_person_matched"),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{undone}");
    assert_eq!(row(f.pool(), id).await.status, "voided");
    let actions: Vec<String> = undo_audits(f.pool())
        .await
        .into_iter()
        .map(|audit| audit.0)
        .collect();
    assert_eq!(
        actions,
        ["attendance.undo_check_out", "attendance.undo_check_in"]
    );
    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_006_check_out_revert_refuses_when_a_newer_session_is_open() {
    let f = Fixture::new().await;
    let check_in = f.scan(KioskMode::Auto, 5).await;
    let check_out = f.scan(KioskMode::Auto, 3).await;
    let grant = f.grant(&check_out, Utc::now());
    let newer = f.scan(KioskMode::Auto, 1).await;
    assert_ne!(record_id(&newer), record_id(&check_in));

    let (status, refused) = f
        .undo(&f.kiosk_cookie, body(&grant, "accidental_scan"))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["message"], UNDO_NEWER_OPEN_SESSION_MESSAGE);
    assert_eq!(row(f.pool(), record_id(&check_in)).await.status, "closed");
    assert_eq!(row(f.pool(), record_id(&newer)).await.status, "open");
    assert!(undo_audits(f.pool()).await.is_empty());
    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_006_nfr_005_failed_audit_rolls_back_undo_and_keeps_token() {
    let f = Fixture::new().await;
    let mut sub = f.state.realtime.subscribe();
    let check_in = f.scan(KioskMode::Auto, 0).await;
    let id = record_id(&check_in);
    next_attendance_event(&mut sub).await;
    let grant = f.grant(&check_in, Utc::now());

    // Fail the Audit Log insert, which runs after the attendance UPDATE and
    // before the commit.
    sqlx::raw_sql(
        "CREATE FUNCTION fail_undo_audit() RETURNS trigger LANGUAGE plpgsql AS $$
         BEGIN
             IF NEW.action LIKE 'attendance.undo%' THEN
                 RAISE EXCEPTION 'injected audit failure';
             END IF;
             RETURN NEW;
         END $$;
         CREATE TRIGGER fail_undo_audit BEFORE INSERT ON audit_log
             FOR EACH ROW EXECUTE FUNCTION fail_undo_audit();",
    )
    .execute(f.pool())
    .await
    .unwrap();

    let (status, failed) = f
        .undo(&f.kiosk_cookie, body(&grant, "wrong_person_matched"))
        .await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{failed}");
    assert_eq!(failed["error"], "internal");
    assert_eq!(row(f.pool(), id).await.status, "open");
    assert!(undo_audits(f.pool()).await.is_empty());
    assert_no_event(&mut sub).await;
    // The token survived the rollback.
    f.state
        .undo_tokens
        .check(&grant.token.to_hex(), f.kiosk, Utc::now())
        .expect("token still open after rollback");

    sqlx::raw_sql("DROP TRIGGER fail_undo_audit ON audit_log")
        .execute(f.pool())
        .await
        .unwrap();
    let (status, undone) = f
        .undo(&f.kiosk_cookie, body(&grant, "wrong_person_matched"))
        .await;
    assert_eq!(status, StatusCode::OK, "{undone}");
    assert_eq!(row(f.pool(), id).await.status, "voided");
    assert_eq!(undo_audits(f.pool()).await.len(), 1);
    assert_eq!(
        next_attendance_event(&mut sub).await,
        (id, AttendanceChange::Undone, "voided".to_owned())
    );
    f.db.cleanup().await;
}

#[tokio::test]
async fn nfr_002_unattended_kiosk_undo_requires_reauthentication() {
    let f = Fixture::new().await;
    f.set_lock_mode("unattended").await;
    let check_in = f.scan(KioskMode::Auto, 0).await;
    let id = record_id(&check_in);
    let grant = f.grant(&check_in, Utc::now());

    let (status, refused) = f
        .undo(&f.kiosk_cookie, body(&grant, "accidental_scan"))
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    assert_eq!(refused["message"], UNDO_REAUTH_REQUIRED_MESSAGE);

    let (status, refused) = f
        .undo(
            &f.kiosk_cookie,
            with(body(&grant, "accidental_scan"), json!({ "pin": WRONG_PIN })),
        )
        .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{refused}");
    assert_eq!(refused["error"], "reauth_failed");
    assert_eq!(row(f.pool(), id).await.status, "open");
    assert!(undo_audits(f.pool()).await.is_empty());

    // A different Guard steps up with their own password.
    let (status, undone) = f
        .undo(
            &f.kiosk_cookie,
            with(
                body(&grant, "accidental_scan"),
                json!({ "username": "guard.two", "password": OTHER_PASSWORD }),
            ),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{undone}");
    assert_eq!(undone["undone_by"]["operator_id"], json!(f.other_guard_id));
    assert_eq!(undone["undone_by"]["username"], "guard.two");
    assert_eq!(undone["undone_by"]["reauth_method"], "password");
    let audits = undo_audits(f.pool()).await;
    let (_, actor, _, _, _, after) = &audits[0];
    assert_eq!(*actor, Some(f.other_guard_id));
    assert_eq!(after["reauth_method"], "password");
    assert_eq!(after["session_operator_id"], json!(f.guard_id));
    assert_eq!(row(f.pool(), id).await.status, "voided");
    f.db.cleanup().await;
}

#[tokio::test]
async fn nfr_002_attended_undo_accepts_pin_reauth_from_the_session_operator() {
    let f = Fixture::new().await;
    let check_in = f.scan(KioskMode::Auto, 0).await;
    let grant = f.grant(&check_in, Utc::now());
    let (status, undone) = f
        .undo(
            &f.kiosk_cookie,
            with(body(&grant, "accidental_scan"), json!({ "pin": PIN })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{undone}");
    assert_eq!(undone["undone_by"]["operator_id"], json!(f.guard_id));
    assert_eq!(undone["undone_by"]["reauth_method"], "pin");
    f.db.cleanup().await;
}

#[tokio::test]
async fn nfr_002_undo_needs_kiosk_undo_permission_on_the_issuing_kiosk() {
    let f = Fixture::new().await;
    let check_in = f.scan(KioskMode::Auto, 0).await;
    let id = record_id(&check_in);
    let grant = f.grant(&check_in, Utc::now());

    // A dashboard session is not a Kiosk session.
    let (dashboard, _) = sign_in(&f.app, "guard.one", GUARD_PASSWORD).await;
    let (status, _) = f.undo(&dashboard, body(&grant, "accidental_scan")).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // Another Kiosk cannot use this Kiosk's token.
    let gate_b = insert_kiosk(f.pool(), "Gate B").await;
    let gate_b_cookie = kiosk_session_cookie(f.pool(), f.other_guard_id, gate_b).await;
    let (status, refused) = f
        .undo(&gate_b_cookie, body(&grant, "accidental_scan"))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["message"], UNDO_UNAVAILABLE_MESSAGE);

    // A Guard whose `kiosk.undo` is toggled off is refused.
    let limited = insert_operator(f.pool(), "guard.three", "guard", GUARD_PASSWORD).await;
    sqlx::query(r#"UPDATE operators SET permissions = '{"kiosk.undo": false}' WHERE id = $1"#)
        .bind(limited)
        .execute(f.pool())
        .await
        .unwrap();
    let (status, _) = f
        .undo(
            &f.kiosk_cookie,
            with(
                body(&grant, "accidental_scan"),
                json!({ "username": "guard.three", "password": GUARD_PASSWORD }),
            ),
        )
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    // On an Attended Kiosk without re-authentication, the session's own
    // Operator needs `kiosk.undo` too.
    let gate_c = insert_kiosk(f.pool(), "Gate C").await;
    let limited_cookie = kiosk_session_cookie(f.pool(), limited, gate_c).await;
    let gate_c_grant = f
        .state
        .undo_tokens
        .issue(
            id,
            f.person,
            gate_c,
            UndoAction::CheckIn,
            Utc::now(),
            TimeDelta::seconds(30),
        )
        .unwrap();
    let (status, _) = f
        .undo(&limited_cookie, body(&gate_c_grant, "accidental_scan"))
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    assert_eq!(row(f.pool(), id).await.status, "open");
    assert!(undo_audits(f.pool()).await.is_empty());

    // The token was never spent by the refusals.
    let (status, undone) = f
        .undo(&f.kiosk_cookie, body(&grant, "accidental_scan"))
        .await;
    assert_eq!(status, StatusCode::OK, "{undone}");
    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_006_other_reason_requires_a_note_recorded_in_the_audit_log() {
    let f = Fixture::new().await;
    let check_in = f.scan(KioskMode::Auto, 0).await;
    let grant = f.grant(&check_in, Utc::now());

    for note in [json!(null), json!("   ")] {
        let (status, refused) = f
            .undo(
                &f.kiosk_cookie,
                with(body(&grant, "other"), json!({ "note": note })),
            )
            .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
        assert_eq!(refused["message"], UNDO_OTHER_NEEDS_NOTE_MESSAGE);
    }
    let (status, _) = f.undo(&f.kiosk_cookie, body(&grant, "mistake")).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    let (status, undone) = f
        .undo(
            &f.kiosk_cookie,
            with(
                body(&grant, "other"),
                json!({ "note": "  Guard tapped the wrong card  " }),
            ),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{undone}");
    assert_eq!(undone["reason"], "other");
    assert_eq!(undone["audit_reason"], "Other: Guard tapped the wrong card");
    assert_eq!(
        undo_audits(f.pool()).await[0].3,
        "Other: Guard tapped the wrong card"
    );
    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_006_concurrent_taps_on_one_token_undo_once() {
    let f = Fixture::new().await;
    let check_in = f.scan(KioskMode::Auto, 0).await;
    let grant = f.grant(&check_in, Utc::now());

    let taps: Vec<_> = (0..4)
        .map(|_| {
            let app = f.app.clone();
            let cookie = f.kiosk_cookie.clone();
            let body = body(&grant, "accidental_scan");
            tokio::spawn(async move {
                send(
                    &app,
                    request(Method::POST, UNDO_PATH, Some(&cookie), Some(body)),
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
    assert_eq!(
        statuses,
        [
            StatusCode::OK,
            StatusCode::CONFLICT,
            StatusCode::CONFLICT,
            StatusCode::CONFLICT
        ]
    );
    assert_eq!(undo_audits(f.pool()).await.len(), 1);
    assert_eq!(row(f.pool(), record_id(&check_in)).await.status, "voided");
    f.db.cleanup().await;
}
