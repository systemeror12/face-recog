//! Named `Kiosk` activation, DO 003 gate, takeover, and re-authenticated
//! station control tests against a real PostgreSQL + `pgvector` server
//! (FR-001, NFR-001, NFR-002, NFR-005).

mod common;

use axum::Router;
use axum::http::{HeaderMap, Method, StatusCode, header};
use common::TestDb;
use common::operators::*;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const ADMIN_PASSWORD: &str = "tamarind-orbit-7-lantern";
const STAFF_PASSWORD: &str = "copper kettle meadow 42";
const WRONG_PASSWORD: &str = "not the right passphrase";
const PIN: &str = "480317";
const WRONG_PIN: &str = "112233";

struct Fixture {
    db: TestDb,
    app: Router,
    admin_id: Uuid,
    admin: String,
    guard_id: Uuid,
    guard: String,
    other_guard_id: Uuid,
    registrar: String,
}

async fn fixture() -> Fixture {
    let db = TestDb::migrated().await;
    let admin_id = insert_operator(&db.pool, "admin.one", "admin", ADMIN_PASSWORD).await;
    let guard_id = insert_operator(&db.pool, "guard.one", "guard", STAFF_PASSWORD).await;
    let other_guard_id = insert_operator(&db.pool, "guard.two", "guard", STAFF_PASSWORD).await;
    insert_operator(&db.pool, "registrar.one", "registrar", STAFF_PASSWORD).await;
    store_pin(&db.pool, guard_id, PIN).await;
    let app = app(&db.pool);
    let (admin, _) = sign_in(&app, "admin.one", ADMIN_PASSWORD).await;
    let (guard, _) = sign_in(&app, "guard.one", STAFF_PASSWORD).await;
    let (registrar, _) = sign_in(&app, "registrar.one", STAFF_PASSWORD).await;
    Fixture {
        db,
        app,
        admin_id,
        admin,
        guard_id,
        guard,
        other_guard_id,
        registrar,
    }
}

async fn call(
    app: &Router,
    method: Method,
    uri: &str,
    cookie: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, HeaderMap, Value) {
    send(app, request(method, uri, cookie, body)).await
}

fn cookie_from(headers: &HeaderMap) -> Option<String> {
    headers.get(header::SET_COOKIE).map(|value| {
        value
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_owned()
    })
}

/// Activates `kiosk` and returns the status, the new `Kiosk` cookie, and the
/// body.
async fn activate(
    app: &Router,
    cookie: &str,
    kiosk: Uuid,
    body: Value,
) -> (StatusCode, Option<String>, Value) {
    let (status, headers, body) = call(
        app,
        Method::POST,
        &format!("/api/kiosks/{kiosk}/activate"),
        Some(cookie),
        Some(body),
    )
    .await;
    (status, cookie_from(&headers), body)
}

/// Activates `kiosk` and expects success.
async fn activate_ok(app: &Router, cookie: &str, kiosk: Uuid, body: Value) -> (String, Value) {
    let (status, kiosk_cookie, body) = activate(app, cookie, kiosk, body).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    (
        kiosk_cookie.expect("activation sets the Kiosk cookie"),
        body,
    )
}

async fn current(app: &Router, cookie: &str) -> (StatusCode, Value) {
    let (status, _, body) = call(app, Method::GET, "/api/kiosks/current", Some(cookie), None).await;
    (status, body)
}

async fn control(
    app: &Router,
    cookie: &str,
    path: &str,
    body: Value,
) -> (StatusCode, HeaderMap, Value) {
    call(
        app,
        Method::POST,
        &format!("/api/kiosks/current/{path}"),
        Some(cookie),
        Some(body),
    )
    .await
}

/// Unrevoked sessions on `kiosk`, live or expired.
async fn unrevoked_sessions(pool: &PgPool, kiosk: Uuid) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM sessions WHERE kiosk_id = $1 AND revoked_at IS NULL")
        .bind(kiosk)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn kiosk_modes(pool: &PgPool, kiosk: Uuid) -> (String, String) {
    sqlx::query_as("SELECT mode, lock_mode FROM kiosks WHERE id = $1")
        .bind(kiosk)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn kiosk_audits(
    pool: &PgPool,
) -> Vec<(String, Option<Uuid>, Option<String>, String, Value, Value)> {
    sqlx::query_as(
        "SELECT action, actor_operator_id, entity_id, reason,
                COALESCE(before_state, 'null'::jsonb), COALESCE(after_state, 'null'::jsonb)
         FROM audit_log WHERE action LIKE 'kiosk.%' ORDER BY occurred_at, id",
    )
    .fetch_all(pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn fr_001_nfr_002_admin_creates_and_launcher_lists_named_kiosks() {
    let f = fixture().await;

    let (status, _, body) = call(
        &f.app,
        Method::POST,
        "/api/kiosks",
        Some(&f.admin),
        Some(json!({ "name": "  Front Gate  " })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["name"], "Front Gate");
    assert_eq!(body["mode"], "auto");
    assert_eq!(body["lock_mode"], "attended");
    assert_eq!(body["active_session"], Value::Null);
    let front: Uuid = body["id"].as_str().unwrap().parse().unwrap();

    // Names are unique ignoring case, never blank, and only Admins create.
    let (status, _, body) = call(
        &f.app,
        Method::POST,
        "/api/kiosks",
        Some(&f.admin),
        Some(json!({ "name": "FRONT GATE" })),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"], "conflict");
    let (status, _, _) = call(
        &f.app,
        Method::POST,
        "/api/kiosks",
        Some(&f.admin),
        Some(json!({ "name": "   " })),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, _, _) = call(
        &f.app,
        Method::POST,
        "/api/kiosks",
        Some(&f.guard),
        Some(json!({ "name": "Back Gate" })),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    create_kiosk(&f.db.pool, "Annex Gate").await;
    let (status, _, body) = call(&f.app, Method::GET, "/api/kiosks", Some(&f.guard), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let names: Vec<&str> = body
        .as_array()
        .unwrap()
        .iter()
        .map(|k| k["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["Annex Gate", "Front Gate"]);

    let (status, _, body) = call(
        &f.app,
        Method::GET,
        &format!("/api/kiosks/{front}"),
        Some(&f.guard),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["name"], "Front Gate");
    let (status, _, _) = call(
        &f.app,
        Method::GET,
        &format!("/api/kiosks/{}", Uuid::new_v4()),
        Some(&f.guard),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // Registrars do not launch Kiosks; anonymous callers are not signed in.
    let (status, _, _) = call(&f.app, Method::GET, "/api/kiosks", Some(&f.registrar), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _, _) = call(&f.app, Method::GET, "/api/kiosks", None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let audits = kiosk_audits(&f.db.pool).await;
    assert_eq!(audits.len(), 1);
    assert_eq!(audits[0].0, "kiosk.create");
    assert_eq!(audits[0].1, Some(f.admin_id));
    assert_eq!(audits[0].2.as_deref(), Some(front.to_string().as_str()));
    assert_eq!(audits[0].3, "Kiosk created.");

    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_001_nfr_001_activation_binds_a_16_hour_session_to_kiosk_mode_and_lock() {
    let f = fixture().await;
    let kiosk = create_kiosk(&f.db.pool, "North Gate").await;

    let (status, headers, body) = call(
        &f.app,
        Method::POST,
        &format!("/api/kiosks/{kiosk}/activate"),
        Some(&f.guard),
        Some(json!({ "mode": "check_in", "lock_mode": "unattended" })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let set_cookie = headers.get(header::SET_COOKIE).unwrap().to_str().unwrap();
    for flag in ["Max-Age=57600", "HttpOnly", "SameSite=Strict", "Secure"] {
        assert!(set_cookie.contains(flag), "{set_cookie}");
    }
    let kiosk_cookie = cookie_from(&headers).unwrap();
    assert_eq!(body["kiosk"]["mode"], "check_in");
    assert_eq!(body["kiosk"]["lock_mode"], "unattended");
    assert_eq!(
        body["kiosk"]["active_session"]["operator"]["username"],
        "guard.one"
    );
    assert_eq!(body["session"]["kind"], "kiosk");
    assert_eq!(body["taken_over"], Value::Null);

    // The session lives 16 hours from activation and is bound to the Kiosk.
    let (lifetime, kind, bound): (f64, String, Option<Uuid>) = sqlx::query_as(
        "SELECT EXTRACT(EPOCH FROM absolute_expires_at - created_at)::float8, session_kind, kiosk_id
         FROM sessions WHERE revoked_at IS NULL AND kiosk_id IS NOT NULL",
    )
    .fetch_one(&f.db.pool)
    .await
    .unwrap();
    assert_eq!(lifetime, 16.0 * 60.0 * 60.0);
    assert_eq!((kind.as_str(), bound), ("kiosk", Some(kiosk)));
    assert_eq!(
        kiosk_modes(&f.db.pool, kiosk).await,
        ("check_in".to_owned(), "unattended".to_owned())
    );

    let (status, body) = me(&f.app, &kiosk_cookie).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["session"]["kind"], "kiosk");
    let (status, body) = current(&f.app, &kiosk_cookie).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["id"], kiosk.to_string());
    assert_eq!(body["mode"], "check_in");

    // The Kiosk cookie replaced the dashboard cookie in this browser, so the
    // dashboard session that launched it is revoked.
    assert_eq!(me(&f.app, &f.guard).await.0, StatusCode::UNAUTHORIZED);
    // A dashboard session has no current Kiosk.
    assert_eq!(current(&f.app, &f.admin).await.0, StatusCode::FORBIDDEN);

    let audits = kiosk_audits(&f.db.pool).await;
    assert_eq!(audits.len(), 1);
    let (action, actor, entity, reason, before, after) = &audits[0];
    assert_eq!(action, "kiosk.activate");
    assert_eq!(*actor, Some(f.guard_id));
    assert_eq!(entity.as_deref(), Some(kiosk.to_string().as_str()));
    assert_eq!(reason, "Kiosk activated.");
    assert_eq!(
        *before,
        json!({ "mode": "auto", "lock_mode": "attended", "active_session": null })
    );
    assert_eq!(after["mode"], "check_in");
    assert_eq!(after["lock_mode"], "unattended");
    assert_eq!(after["operator_id"], f.guard_id.to_string());

    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_001_nfr_002_activation_rejects_bad_callers_and_bodies() {
    let f = fixture().await;
    let kiosk = create_kiosk(&f.db.pool, "Gym Gate").await;
    let body = json!({ "mode": "auto", "lock_mode": "attended" });

    // Registrars lack kiosk.activate; a Kiosk session cannot launch another.
    assert_eq!(
        activate(&f.app, &f.registrar, kiosk, body.clone()).await.0,
        StatusCode::FORBIDDEN
    );
    let station = kiosk_session_cookie(&f.db.pool, f.other_guard_id, kiosk).await;
    let other = create_kiosk(&f.db.pool, "Pool Gate").await;
    assert_eq!(
        activate(&f.app, &station, other, body.clone()).await.0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        activate(&f.app, &f.guard, Uuid::new_v4(), body.clone())
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    sqlx::query("UPDATE kiosks SET is_active = FALSE WHERE id = $1")
        .bind(other)
        .execute(&f.db.pool)
        .await
        .unwrap();
    assert_eq!(
        activate(&f.app, &f.guard, other, body.clone()).await.0,
        StatusCode::NOT_FOUND
    );
    for invalid in [
        json!({ "mode": "Auto", "lock_mode": "attended" }),
        json!({ "mode": "auto", "lock_mode": "locked" }),
        json!({ "mode": "auto" }),
    ] {
        let (status, _, _) = activate(&f.app, &f.guard, kiosk, invalid.clone()).await;
        assert!(status.is_client_error(), "{invalid}");
    }
    let (status, _, _) = activate(
        &f.app,
        &f.guard,
        kiosk,
        json!({ "mode": "auto", "lock_mode": "attended", "reason": "  " }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    // None of that touched the Kiosk or the Audit Log.
    assert_eq!(
        kiosk_modes(&f.db.pool, kiosk).await,
        ("auto".to_owned(), "attended".to_owned())
    );
    assert!(kiosk_audits(&f.db.pool).await.is_empty());

    f.db.cleanup().await;
}

/// Stores all four DO 003 attestations directly.
async fn complete_checklist(pool: &PgPool, admin: Uuid) {
    let attestation = |reference: &str| {
        json!({
            "date": "2026-11-30",
            "reference": reference,
            "attested_by_operator_id": admin,
            "attested_at": "2026-12-01T02:00:00Z",
        })
    };
    let checklist = json!({
        "pia_completed": attestation("PIA-2026-01"),
        "ai_registry_logged": attestation("AIR-2026-07"),
        "privacy_notice_opt_out_active": attestation("PN-2026-03"),
        "human_oversight_attested": attestation("HO-2026-02"),
    });
    sqlx::query("UPDATE institution_profile SET do003_checklist = $1 WHERE id = 1")
        .bind(checklist)
        .execute(pool)
        .await
        .unwrap();
}

#[tokio::test]
async fn fr_001_enforced_do003_gate_blocks_activation_with_checklist_link() {
    let f = fixture().await;
    let kiosk = create_kiosk(&f.db.pool, "Main Gate").await;
    let body = json!({ "mode": "auto", "lock_mode": "attended" });

    // Enforced gate with an empty checklist: blocked with all four items.
    let (status, body_out) = {
        let (status, _, body_out) = call(
            &f.app,
            Method::PATCH,
            "/api/settings/compliance/do003",
            Some(&f.admin),
            Some(json!({ "gate_enforced": true, "reason": "Enforce DO 003" })),
        )
        .await;
        (status, body_out)
    };
    assert_eq!(status, StatusCode::OK, "{body_out}");
    let (status, cookie, blocked) = activate(&f.app, &f.guard, kiosk, body.clone()).await;
    assert_eq!(status, StatusCode::CONFLICT, "{blocked}");
    assert_eq!(cookie, None);
    assert_eq!(blocked["error"], "compliance_gate_blocked");
    assert_eq!(blocked["checklist_path"], "/api/settings/compliance/do003");
    assert_eq!(blocked["incomplete_items"].as_array().unwrap().len(), 4);

    // Three of four items still block, naming the missing one.
    complete_checklist(&f.db.pool, f.admin_id).await;
    sqlx::query(
        "UPDATE institution_profile
         SET do003_checklist = do003_checklist - 'human_oversight_attested' WHERE id = 1",
    )
    .execute(&f.db.pool)
    .await
    .unwrap();
    let (status, _, blocked) = activate(&f.app, &f.guard, kiosk, body.clone()).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(
        blocked["incomplete_items"],
        json!([{ "item": "human_oversight_attested", "label": "Human oversight attested" }])
    );
    // A blocked activation creates no session, changes nothing, and audits
    // nothing.
    assert_eq!(unrevoked_sessions(&f.db.pool, kiosk).await, 0);
    assert!(kiosk_audits(&f.db.pool).await.is_empty());
    assert_eq!(me(&f.app, &f.guard).await.0, StatusCode::OK);

    // Once complete, activation passes.
    complete_checklist(&f.db.pool, f.admin_id).await;
    activate_ok(&f.app, &f.guard, kiosk, body.clone()).await;

    // With the gate off, an incomplete checklist does not block.
    let other = create_kiosk(&f.db.pool, "Side Gate").await;
    sqlx::query(
        "UPDATE institution_profile
         SET do003_gate_enforced = FALSE, do003_checklist = '{}'::jsonb WHERE id = 1",
    )
    .execute(&f.db.pool)
    .await
    .unwrap();
    let (admin_dashboard, _) = sign_in(&f.app, "admin.one", ADMIN_PASSWORD).await;
    activate_ok(&f.app, &admin_dashboard, other, body).await;

    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_001_nfr_001_active_kiosk_needs_confirmed_takeover_and_revokes_prior_session() {
    let f = fixture().await;
    let kiosk = create_kiosk(&f.db.pool, "East Gate").await;
    let (first, _) = activate_ok(
        &f.app,
        &f.guard,
        kiosk,
        json!({ "mode": "auto", "lock_mode": "attended" }),
    )
    .await;

    // A second activation without confirmation is a typed conflict that
    // names the current holder, and changes nothing.
    let (second_dashboard, _) = sign_in(&f.app, "guard.two", STAFF_PASSWORD).await;
    let (status, cookie, conflict) = activate(
        &f.app,
        &second_dashboard,
        kiosk,
        json!({ "mode": "check_out", "lock_mode": "unattended" }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{conflict}");
    assert_eq!(cookie, None);
    assert_eq!(conflict["error"], "kiosk_takeover_required");
    assert_eq!(conflict["kiosk_id"], kiosk.to_string());
    assert_eq!(
        conflict["active_session"]["operator"]["username"],
        "guard.one"
    );
    assert!(conflict["active_session"]["expires_at"].is_string());
    assert_eq!(current(&f.app, &first).await.0, StatusCode::OK);
    assert_eq!(me(&f.app, &second_dashboard).await.0, StatusCode::OK);
    let (status, _, _) = activate(
        &f.app,
        &second_dashboard,
        kiosk,
        json!({ "mode": "check_out", "lock_mode": "unattended", "takeover": false }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);

    // Confirmed takeover revokes the prior session.
    let (second, body) = activate_ok(
        &f.app,
        &second_dashboard,
        kiosk,
        json!({ "mode": "check_out", "lock_mode": "unattended", "takeover": true }),
    )
    .await;
    assert_eq!(body["taken_over"]["operator"]["username"], "guard.one");
    assert_eq!(
        body["kiosk"]["active_session"]["operator"]["username"],
        "guard.two"
    );
    assert_eq!(current(&f.app, &second).await.0, StatusCode::OK);
    assert_eq!(unrevoked_sessions(&f.db.pool, kiosk).await, 1);

    // The revoked station is rejected everywhere, including station controls.
    assert_eq!(current(&f.app, &first).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(me(&f.app, &first).await.0, StatusCode::UNAUTHORIZED);
    let (status, _, _) = control(
        &f.app,
        &first,
        "mode",
        json!({ "mode": "auto", "password": STAFF_PASSWORD }),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _, _) = control(&f.app, &first, "exit", json!({ "pin": PIN })).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let audits = kiosk_audits(&f.db.pool).await;
    let actions: Vec<&str> = audits.iter().map(|a| a.0.as_str()).collect();
    assert_eq!(actions, ["kiosk.activate", "kiosk.takeover"]);
    let (_, actor, _, reason, before, after) = &audits[1];
    assert_eq!(*actor, Some(f.other_guard_id));
    assert_eq!(reason, "Kiosk taken over after confirmation.");
    assert_eq!(
        before["active_session"]["operator_id"],
        f.guard_id.to_string()
    );
    assert_eq!(after["operator_id"], f.other_guard_id.to_string());

    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_001_nfr_001_expired_kiosk_session_is_replaced_without_takeover() {
    let f = fixture().await;
    let kiosk = create_kiosk(&f.db.pool, "West Gate").await;
    let stale = kiosk_session_cookie(&f.db.pool, f.other_guard_id, kiosk).await;
    // The 16 hours ran out, but nothing revoked the row.
    sqlx::query(
        "UPDATE sessions
         SET created_at = now() - interval '17 hours',
             idle_expires_at = now() - interval '1 hour',
             absolute_expires_at = now() - interval '1 hour'
         WHERE kiosk_id = $1",
    )
    .bind(kiosk)
    .execute(&f.db.pool)
    .await
    .unwrap();
    assert_eq!(current(&f.app, &stale).await.0, StatusCode::UNAUTHORIZED);

    let (status, _, list) = call(&f.app, Method::GET, "/api/kiosks", Some(&f.guard), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list[0]["active_session"], Value::Null);

    let (fresh, body) = activate_ok(
        &f.app,
        &f.guard,
        kiosk,
        json!({ "mode": "auto", "lock_mode": "attended" }),
    )
    .await;
    assert_eq!(body["taken_over"], Value::Null);
    assert_eq!(current(&f.app, &fresh).await.0, StatusCode::OK);
    assert_eq!(unrevoked_sessions(&f.db.pool, kiosk).await, 1);
    let actions: Vec<String> = kiosk_audits(&f.db.pool)
        .await
        .into_iter()
        .map(|a| a.0)
        .collect();
    assert_eq!(actions, ["kiosk.activate"]);

    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_001_nfr_001_concurrent_activations_serialize_on_the_kiosk_row() {
    const RACERS: usize = 6;
    let db = TestDb::migrated().await;
    let app = app(&db.pool);
    let mut usernames = Vec::new();
    let mut dashboards = Vec::new();
    for i in 0..RACERS {
        let username = format!("guard.race{i}");
        insert_operator(&db.pool, &username, "guard", STAFF_PASSWORD).await;
        dashboards.push(sign_in(&app, &username, STAFF_PASSWORD).await.0);
        usernames.push(username);
    }

    // Unconfirmed: exactly one wins, every other caller must confirm.
    let kiosk = create_kiosk(&db.pool, "Race Gate").await;
    let mut tasks = Vec::new();
    for cookie in dashboards.clone() {
        let app = app.clone();
        tasks.push(tokio::spawn(async move {
            activate(
                &app,
                &cookie,
                kiosk,
                json!({ "mode": "auto", "lock_mode": "attended" }),
            )
            .await
        }));
    }
    let mut won = 0;
    for task in tasks {
        let (status, _, body) = task.await.unwrap();
        match status {
            StatusCode::OK => won += 1,
            StatusCode::CONFLICT => assert_eq!(body["error"], "kiosk_takeover_required"),
            other => panic!("unexpected {other}: {body}"),
        }
    }
    assert_eq!(won, 1);
    assert_eq!(unrevoked_sessions(&db.pool, kiosk).await, 1);

    // Confirmed: every takeover succeeds in turn and one live session is
    // left, never a unique-index violation.
    // The winner's dashboard session was revoked, so everyone signs in again.
    let raced = create_kiosk(&db.pool, "Takeover Gate").await;
    let mut dashboards = Vec::new();
    for username in usernames.iter().skip(1) {
        dashboards.push(sign_in(&app, username, STAFF_PASSWORD).await.0);
    }
    let mut tasks = Vec::new();
    for cookie in dashboards {
        let app = app.clone();
        tasks.push(tokio::spawn(async move {
            activate(
                &app,
                &cookie,
                raced,
                json!({ "mode": "check_in", "lock_mode": "unattended", "takeover": true }),
            )
            .await
        }));
    }
    let mut stations = Vec::new();
    for task in tasks {
        let (status, cookie, body) = task.await.unwrap();
        assert_eq!(status, StatusCode::OK, "{body}");
        stations.push(cookie.unwrap());
    }
    assert_eq!(unrevoked_sessions(&db.pool, raced).await, 1);
    let mut live = 0;
    for station in &stations {
        if current(&app, station).await.0 == StatusCode::OK {
            live += 1;
        }
    }
    assert_eq!(live, 1);

    let raced_id = raced.to_string();
    let actions: Vec<String> = kiosk_audits(&db.pool)
        .await
        .into_iter()
        .filter(|a| a.2.as_deref() == Some(raced_id.as_str()))
        .map(|a| a.0)
        .collect();
    // `occurred_at` is each transaction's start time, so count instead of
    // relying on order: the first holder activated, everyone after took over.
    assert_eq!(actions.len(), RACERS - 1);
    assert_eq!(actions.iter().filter(|a| *a == "kiosk.activate").count(), 1);
    assert_eq!(
        actions.iter().filter(|a| *a == "kiosk.takeover").count(),
        RACERS - 2
    );

    db.cleanup().await;
}

#[tokio::test]
async fn nfr_002_nfr_005_mode_switch_requires_reauth_and_is_audited() {
    let f = fixture().await;
    let kiosk = create_kiosk(&f.db.pool, "South Gate").await;
    let (station, _) = activate_ok(
        &f.app,
        &f.guard,
        kiosk,
        json!({ "mode": "auto", "lock_mode": "attended" }),
    )
    .await;

    // No credential, both credentials, or a no-op: 422, nothing counted.
    for body in [
        json!({ "mode": "check_in" }),
        json!({ "mode": "check_in", "password": STAFF_PASSWORD, "pin": PIN }),
        json!({ "mode": "auto", "pin": PIN }),
        json!({ "pin": PIN }),
    ] {
        let (status, _, out) = control(&f.app, &station, "mode", body.clone()).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body} {out}");
    }
    assert_eq!(lockout_state(&f.db.pool, f.guard_id).await.0, 0);

    // A wrong secret is 401 reauth_failed, counts toward lockout, keeps the
    // session, and leaves the mode alone.
    let (status, _, out) = control(
        &f.app,
        &station,
        "mode",
        json!({ "mode": "check_in", "password": WRONG_PASSWORD }),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(out["error"], "reauth_failed");
    assert_eq!(lockout_state(&f.db.pool, f.guard_id).await.0, 1);
    assert_eq!(current(&f.app, &station).await.0, StatusCode::OK);
    assert_eq!(kiosk_modes(&f.db.pool, kiosk).await.0, "auto");

    // The session's own Operator re-authenticates with a PIN.
    let (status, _, out) = control(
        &f.app,
        &station,
        "mode",
        json!({ "mode": "check_in", "pin": PIN, "reason": "Morning arrivals" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{out}");
    assert_eq!(out["kiosk"]["mode"], "check_in");
    assert_eq!(out["kiosk"]["lock_mode"], "attended");
    assert_eq!(
        out["reauthenticated"]["operator_id"],
        f.guard_id.to_string()
    );
    assert_eq!(out["reauthenticated"]["method"], "pin");
    assert_eq!(lockout_state(&f.db.pool, f.guard_id).await.0, 0);

    // A different Guard steps up by username and password.
    let (status, _, out) = control(
        &f.app,
        &station,
        "mode",
        json!({
            "mode": "check_out",
            "lock_mode": "unattended",
            "username": "guard.two",
            "password": STAFF_PASSWORD,
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{out}");
    assert_eq!(
        kiosk_modes(&f.db.pool, kiosk).await,
        ("check_out".to_owned(), "unattended".to_owned())
    );

    // A Registrar re-authenticates fine but lacks kiosk.control.
    let (status, _, _) = control(
        &f.app,
        &station,
        "mode",
        json!({ "mode": "auto", "username": "registrar.one", "password": STAFF_PASSWORD }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    // A Guard whose kiosk.control toggle is off is refused too.
    sqlx::query("UPDATE operators SET permissions = '{\"kiosk.control\": false}' WHERE id = $1")
        .bind(f.other_guard_id)
        .execute(&f.db.pool)
        .await
        .unwrap();
    let (status, _, _) = control(
        &f.app,
        &station,
        "mode",
        json!({ "mode": "auto", "username": "guard.two", "password": STAFF_PASSWORD }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(kiosk_modes(&f.db.pool, kiosk).await.0, "check_out");

    // Dashboard sessions have no station to switch.
    let (status, _, _) = control(
        &f.app,
        &f.admin,
        "mode",
        json!({ "mode": "auto", "password": ADMIN_PASSWORD }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let audits: Vec<_> = kiosk_audits(&f.db.pool)
        .await
        .into_iter()
        .filter(|a| a.0 == "kiosk.mode_switch")
        .collect();
    assert_eq!(audits.len(), 2);
    let (_, actor, entity, reason, before, after) = &audits[0];
    assert_eq!(*actor, Some(f.guard_id));
    assert_eq!(entity.as_deref(), Some(kiosk.to_string().as_str()));
    assert_eq!(reason, "Morning arrivals");
    assert_eq!(*before, json!({ "mode": "auto" }));
    assert_eq!(
        *after,
        json!({
            "mode": "check_in",
            "reauth_method": "pin",
            "session_operator_id": f.guard_id,
        })
    );
    let (_, actor, _, reason, before, after) = &audits[1];
    assert_eq!(*actor, Some(f.other_guard_id));
    assert_eq!(reason, "Kiosk mode changed after re-authentication.");
    assert_eq!(
        *before,
        json!({ "mode": "check_in", "lock_mode": "attended" })
    );
    assert_eq!(after["lock_mode"], "unattended");
    assert_eq!(after["reauth_method"], "password");
    for (.., before, after) in &audits {
        let text = format!("{before}{after}");
        assert!(
            !text.contains(PIN) && !text.contains(STAFF_PASSWORD),
            "{text}"
        );
    }

    f.db.cleanup().await;
}

#[tokio::test]
async fn nfr_002_nfr_005_exit_fullscreen_requires_reauth_and_ends_the_kiosk_session() {
    let f = fixture().await;
    let kiosk = create_kiosk(&f.db.pool, "Library Gate").await;
    let (station, _) = activate_ok(
        &f.app,
        &f.guard,
        kiosk,
        json!({ "mode": "auto", "lock_mode": "attended" }),
    )
    .await;

    let (status, _, _) = control(&f.app, &station, "exit", json!({})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, headers, out) =
        control(&f.app, &station, "exit", json!({ "pin": WRONG_PIN })).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(out["error"], "reauth_failed");
    assert!(headers.get(header::SET_COOKIE).is_none());
    assert_eq!(current(&f.app, &station).await.0, StatusCode::OK);

    let (status, headers, out) = control(
        &f.app,
        &station,
        "exit",
        json!({ "password": STAFF_PASSWORD }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{out}");
    assert_eq!(out["kiosk_id"], kiosk.to_string());
    assert_eq!(out["reauthenticated"]["method"], "password");
    assert!(out["session_ended_at"].is_string());
    let cleared = headers.get(header::SET_COOKIE).unwrap().to_str().unwrap();
    assert!(cleared.contains("Max-Age=0"), "{cleared}");

    // The station is signed out and the Kiosk is free again.
    assert_eq!(current(&f.app, &station).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(unrevoked_sessions(&f.db.pool, kiosk).await, 0);
    let (admin_list_status, _, list) =
        call(&f.app, Method::GET, "/api/kiosks", Some(&f.admin), None).await;
    assert_eq!(admin_list_status, StatusCode::OK);
    assert_eq!(list[0]["active_session"], Value::Null);
    let (status, _, _) = control(&f.app, &station, "exit", json!({ "pin": PIN })).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let audits: Vec<_> = kiosk_audits(&f.db.pool)
        .await
        .into_iter()
        .filter(|a| a.0 == "kiosk.exit_fullscreen")
        .collect();
    assert_eq!(audits.len(), 1);
    let (_, actor, entity, reason, before, after) = &audits[0];
    assert_eq!(*actor, Some(f.guard_id));
    assert_eq!(entity.as_deref(), Some(kiosk.to_string().as_str()));
    assert_eq!(reason, "Kiosk fullscreen exited after re-authentication.");
    assert_eq!(before["session_active"], true);
    assert_eq!(after["session_active"], false);
    assert_eq!(after["reauth_method"], "password");

    f.db.cleanup().await;
}

#[tokio::test]
async fn nfr_002_nfr_005_unattended_rail_unlock_requires_reauth_and_is_audited() {
    let f = fixture().await;
    let attended = create_kiosk(&f.db.pool, "Clinic Gate").await;
    let (attended_station, _) = activate_ok(
        &f.app,
        &f.guard,
        attended,
        json!({ "mode": "auto", "lock_mode": "attended" }),
    )
    .await;

    // An Attended rail is already open: 409 before any credential check.
    let (status, _, out) = control(
        &f.app,
        &attended_station,
        "rail-unlock",
        json!({ "pin": WRONG_PIN }),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{out}");
    assert_eq!(out["error"], "conflict");
    assert_eq!(lockout_state(&f.db.pool, f.guard_id).await.0, 0);

    let unattended = create_kiosk(&f.db.pool, "Canteen Gate").await;
    let (dashboard, _) = sign_in(&f.app, "guard.one", STAFF_PASSWORD).await;
    let (station, _) = activate_ok(
        &f.app,
        &dashboard,
        unattended,
        json!({ "mode": "auto", "lock_mode": "unattended" }),
    )
    .await;

    let (status, _, _) = control(&f.app, &station, "rail-unlock", json!({})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, _, out) = control(
        &f.app,
        &station,
        "rail-unlock",
        json!({ "pin": WRONG_PIN, "action": "undo" }),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(out["error"], "reauth_failed");

    let (status, _, out) = control(
        &f.app,
        &station,
        "rail-unlock",
        json!({ "pin": PIN, "action": "manual_check_in" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{out}");
    assert_eq!(out["kiosk_id"], unattended.to_string());
    assert_eq!(out["lock_mode"], "unattended");
    assert_eq!(out["action"], "manual_check_in");
    assert_eq!(
        out["actions"],
        json!(["undo", "manual_check_in", "visitor_register"])
    );
    assert_eq!(out["reauthenticated"]["username"], "guard.one");

    // A Guard without kiosk.undo cannot unlock for Undo, but can for the
    // rail in general, and the response leaves Undo out.
    sqlx::query("UPDATE operators SET permissions = '{\"kiosk.undo\": false}' WHERE id = $1")
        .bind(f.other_guard_id)
        .execute(&f.db.pool)
        .await
        .unwrap();
    let (status, _, _) = control(
        &f.app,
        &station,
        "rail-unlock",
        json!({ "username": "guard.two", "password": STAFF_PASSWORD, "action": "undo" }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _, out) = control(
        &f.app,
        &station,
        "rail-unlock",
        json!({ "username": "guard.two", "password": STAFF_PASSWORD }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{out}");
    assert_eq!(
        out["actions"],
        json!(["manual_check_in", "visitor_register"])
    );
    assert_eq!(out["action"], Value::Null);

    // A Registrar re-authenticates but lacks kiosk.control.
    let (status, _, _) = control(
        &f.app,
        &station,
        "rail-unlock",
        json!({ "username": "registrar.one", "password": STAFF_PASSWORD }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let audits: Vec<_> = kiosk_audits(&f.db.pool)
        .await
        .into_iter()
        .filter(|a| a.0 == "kiosk.rail_unlock")
        .collect();
    assert_eq!(audits.len(), 2);
    let (_, actor, entity, reason, _, after) = &audits[0];
    assert_eq!(*actor, Some(f.guard_id));
    assert_eq!(entity.as_deref(), Some(unattended.to_string().as_str()));
    assert_eq!(
        reason,
        "Unattended Kiosk Guard rail unlocked after re-authentication."
    );
    assert_eq!(
        *after,
        json!({
            "lock_mode": "unattended",
            "action": "manual_check_in",
            "reauth_method": "pin",
            "session_operator_id": f.guard_id,
        })
    );
    assert_eq!(audits[1].1, Some(f.other_guard_id));

    f.db.cleanup().await;
}
