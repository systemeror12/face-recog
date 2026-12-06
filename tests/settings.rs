//! `Kiosk` settings and DepEd DO 003 checklist tests against a real
//! PostgreSQL + `pgvector` server (FR-001, FR-002, NFR-002, NFR-003,
//! NFR-005, NFR-006).

mod common;

use axum::Router;
use axum::http::{Method, StatusCode};
use axum::response::IntoResponse;
use common::TestDb;
use common::operators::*;
use facerecog::AppError;
use facerecog::settings::compliance::{self, CHECKLIST_PATH, ComplianceItem};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const ADMIN_PASSWORD: &str = "tamarind-orbit-7-lantern";
const STAFF_PASSWORD: &str = "copper kettle meadow 42";
const KIOSK: &str = "/api/settings/kiosk";

struct Fixture {
    db: TestDb,
    app: Router,
    admin_id: Uuid,
    admin: String,
    guard_id: Uuid,
    guard: String,
    registrar: String,
}

async fn fixture() -> Fixture {
    let db = TestDb::migrated().await;
    let admin_id = insert_operator(&db.pool, "admin.one", "admin", ADMIN_PASSWORD).await;
    let guard_id = insert_operator(&db.pool, "guard.one", "guard", STAFF_PASSWORD).await;
    insert_operator(&db.pool, "registrar.one", "registrar", STAFF_PASSWORD).await;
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
        registrar,
    }
}

async fn call(
    app: &Router,
    method: Method,
    uri: &str,
    cookie: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let (status, _, body) = send(app, request(method, uri, cookie, body)).await;
    (status, body)
}

async fn patch_kiosk(
    app: &Router,
    cookie: &str,
    changes: Value,
    reason: &str,
) -> (StatusCode, Value) {
    call(
        app,
        Method::PATCH,
        KIOSK,
        Some(cookie),
        Some(json!({ "changes": changes, "reason": reason })),
    )
    .await
}

async fn patch_compliance(app: &Router, cookie: &str, body: Value) -> (StatusCode, Value) {
    call(app, Method::PATCH, CHECKLIST_PATH, Some(cookie), Some(body)).await
}

/// The stored `Institution Profile` settings columns, for before/after
/// comparisons that bypass the API.
async fn stored_profile(pool: &PgPool) -> Value {
    sqlx::query_scalar(
        "SELECT to_jsonb(p) - 'updated_at' - 'created_at' FROM institution_profile p WHERE id = 1",
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

#[tokio::test]
async fn fr_002_nfr_006_kiosk_settings_defaults_match_the_spec() {
    let f = fixture().await;

    let (status, body) = call(&f.app, Method::GET, KIOSK, Some(&f.admin), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["recognition_similarity_threshold"], 0.6);
    assert_eq!(body["anti_spoof_threshold"], 0.5);
    assert_eq!(body["stability_lock_ms"], 750);
    assert_eq!(body["scan_cooldown_seconds"], 60);
    assert_eq!(body["undo_window_seconds"], 30);
    assert_eq!(body["kiosk_photo_display"], true);
    assert_eq!(body["day_rollover_time"], "04:00");
    assert_eq!(body["school_timezone"], "Asia/Manila");
    assert_eq!(body["visitor_biometric_retention_days"], 30);
    assert_eq!(body["scan_event_retention_days"], 90);
    assert_eq!(body["updated_by_operator_id"], Value::Null);

    let (default_tz, check_violation): (String, bool) = sqlx::query_as(
        "SELECT column_default, EXISTS (
             SELECT 1 FROM pg_constraint
             WHERE conname = 'institution_profile_school_timezone_not_blank')
         FROM information_schema.columns
         WHERE table_name = 'institution_profile' AND column_name = 'school_timezone'",
    )
    .fetch_one(&f.db.pool)
    .await
    .unwrap();
    assert!(default_tz.contains("Asia/Manila"));
    assert!(check_violation);

    f.db.cleanup().await;
}

#[tokio::test]
async fn nfr_002_nfr_003_kiosk_settings_read_allows_guard_admin_and_kiosk_only() {
    let f = fixture().await;
    let kiosk_id = create_kiosk(&f.db.pool, "North Gate").await;
    let kiosk = kiosk_session_cookie(&f.db.pool, f.guard_id, kiosk_id).await;

    for cookie in [&f.admin, &f.guard, &kiosk] {
        let (status, body) = call(&f.app, Method::GET, KIOSK, Some(cookie), None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    let (status, _) = call(&f.app, Method::GET, KIOSK, Some(&f.registrar), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = call(&f.app, Method::GET, KIOSK, None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_002_nfr_002_non_admin_settings_updates_are_forbidden() {
    let f = fixture().await;
    let kiosk_id = create_kiosk(&f.db.pool, "North Gate").await;
    let admin_kiosk = kiosk_session_cookie(&f.db.pool, f.admin_id, kiosk_id).await;
    let before = stored_profile(&f.db.pool).await;

    for cookie in [&f.guard, &f.registrar, &admin_kiosk] {
        let (status, body) = patch_kiosk(
            &f.app,
            cookie,
            json!({ "recognition_similarity_threshold": 0.3 }),
            "Loosen matching",
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        assert_eq!(body["error"], "forbidden");

        let (status, _) = call(&f.app, Method::GET, CHECKLIST_PATH, Some(cookie), None).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, _) = patch_compliance(
            &f.app,
            cookie,
            json!({ "gate_enforced": true, "reason": "Turn on the gate" }),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }

    assert_eq!(stored_profile(&f.db.pool).await, before);
    assert!(audit_rows(&f.db.pool).await.is_empty());

    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_002_nfr_005_admin_kiosk_settings_update_is_audited() {
    let f = fixture().await;

    let (status, body) = patch_kiosk(
        &f.app,
        &f.admin,
        json!({
            "recognition_similarity_threshold": 0.65,
            "scan_cooldown_seconds": 45,
            "kiosk_photo_display": false,
            "day_rollover_time": "03:30",
            "school_timezone": "UTC",
            "scan_event_retention_days": 120,
        }),
        "  Tune for the new entrance  ",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["recognition_similarity_threshold"], 0.65);
    assert_eq!(body["scan_cooldown_seconds"], 45);
    assert_eq!(body["kiosk_photo_display"], false);
    assert_eq!(body["day_rollover_time"], "03:30");
    assert_eq!(body["school_timezone"], "UTC");
    assert_eq!(body["scan_event_retention_days"], 120);
    assert_eq!(body["undo_window_seconds"], 30);
    assert_eq!(body["updated_by_operator_id"], json!(f.admin_id));

    // A Guard reads the new values right away.
    let (_, seen) = call(&f.app, Method::GET, KIOSK, Some(&f.guard), None).await;
    assert_eq!(seen["scan_cooldown_seconds"], 45);

    let rows = audit_rows(&f.db.pool).await;
    assert_eq!(rows.len(), 1);
    let (action, actor, entity_id, reason, before, after) = &rows[0];
    assert_eq!(action, "settings.kiosk_update");
    assert_eq!(*actor, Some(f.admin_id));
    assert_eq!(entity_id.as_deref(), Some("1"));
    assert_eq!(reason, "Tune for the new entrance");
    assert_eq!(
        before,
        &json!({
            "recognition_similarity_threshold": 0.6,
            "scan_cooldown_seconds": 60,
            "kiosk_photo_display": true,
            "day_rollover_time": "04:00",
            "school_timezone": "Asia/Manila",
            "scan_event_retention_days": 90,
        })
    );
    assert_eq!(
        after,
        &json!({
            "recognition_similarity_threshold": 0.65,
            "scan_cooldown_seconds": 45,
            "kiosk_photo_display": false,
            "day_rollover_time": "03:30",
            "school_timezone": "UTC",
            "scan_event_retention_days": 120,
        })
    );

    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_002_nfr_006_kiosk_settings_reject_out_of_range_values_and_unknown_timezones() {
    let f = fixture().await;
    let before = stored_profile(&f.db.pool).await;

    for changes in [
        json!({ "recognition_similarity_threshold": 0 }),
        json!({ "recognition_similarity_threshold": 1.2 }),
        json!({ "anti_spoof_threshold": -0.1 }),
        json!({ "stability_lock_ms": 400 }),
        json!({ "stability_lock_ms": 1500 }),
        json!({ "scan_cooldown_seconds": 0 }),
        json!({ "undo_window_seconds": 0 }),
        json!({ "visitor_biometric_retention_days": 6 }),
        json!({ "visitor_biometric_retention_days": 91 }),
        json!({ "scan_event_retention_days": 29 }),
        json!({ "scan_event_retention_days": 366 }),
        json!({ "day_rollover_time": "25:00" }),
        json!({ "school_timezone": "Mars/Olympus_Mons" }),
        json!({ "school_timezone": "asia/manila" }),
        json!({ "school_timezone": "" }),
        // Valid values do not save when another value in the request fails.
        json!({ "scan_cooldown_seconds": 30, "stability_lock_ms": 2000 }),
    ] {
        let (status, body) = patch_kiosk(&f.app, &f.admin, changes.clone(), "Try it").await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{changes} -> {body}"
        );
        assert_eq!(body["error"], "validation", "{changes}");
    }

    // Unknown fields fail to parse rather than doing nothing.
    let (status, _) = patch_kiosk(&f.app, &f.admin, json!({ "cooldown": 5 }), "Try it").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    assert_eq!(stored_profile(&f.db.pool).await, before);
    assert!(audit_rows(&f.db.pool).await.is_empty());

    for timezone in ["America/New_York", "Etc/GMT-8", "Asia/Manila"] {
        let (status, body) = patch_kiosk(
            &f.app,
            &f.admin,
            json!({ "school_timezone": timezone, "scan_cooldown_seconds": 61 + timezone.len() }),
            "Time zone check",
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{timezone} -> {body}");
    }

    f.db.cleanup().await;
}

#[tokio::test]
async fn nfr_005_settings_mutations_require_a_reason_and_a_change() {
    let f = fixture().await;
    let before = stored_profile(&f.db.pool).await;

    for reason in ["", "   "] {
        let (status, body) = patch_kiosk(
            &f.app,
            &f.admin,
            json!({ "scan_cooldown_seconds": 30 }),
            reason,
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        let (status, _) = patch_compliance(
            &f.app,
            &f.admin,
            json!({ "gate_enforced": true, "reason": reason }),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    }
    // A missing reason fails to parse.
    let (status, _) = call(
        &f.app,
        Method::PATCH,
        KIOSK,
        Some(&f.admin),
        Some(json!({ "changes": { "scan_cooldown_seconds": 30 } })),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    // Empty requests and requests that keep every value are rejected.
    for changes in [json!({}), json!({ "scan_cooldown_seconds": 60 })] {
        let (status, body) = patch_kiosk(&f.app, &f.admin, changes, "Nothing").await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    }
    let (status, _) = patch_compliance(
        &f.app,
        &f.admin,
        json!({ "gate_enforced": false, "reason": "Nothing" }),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

    assert_eq!(stored_profile(&f.db.pool).await, before);
    assert!(audit_rows(&f.db.pool).await.is_empty());

    f.db.cleanup().await;
}

#[tokio::test]
async fn nfr_005_failed_audit_append_rolls_back_settings_changes() {
    let f = fixture().await;
    let before = stored_profile(&f.db.pool).await;

    sqlx::raw_sql(
        "CREATE FUNCTION test_fail_audit() RETURNS trigger LANGUAGE plpgsql AS $$
         BEGIN RAISE EXCEPTION 'audit store unavailable'; END $$;
         CREATE TRIGGER test_fail_audit BEFORE INSERT ON audit_log
             FOR EACH ROW EXECUTE FUNCTION test_fail_audit();",
    )
    .execute(&f.db.pool)
    .await
    .unwrap();

    let (status, body) = patch_kiosk(
        &f.app,
        &f.admin,
        json!({ "scan_cooldown_seconds": 30 }),
        "Rollback",
    )
    .await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{body}");
    let (status, body) = patch_compliance(
        &f.app,
        &f.admin,
        json!({
            "gate_enforced": true,
            "items": { "pia_completed": { "date": "2026-01-15", "reference": "PIA-1" } },
            "reason": "Rollback",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{body}");

    assert_eq!(stored_profile(&f.db.pool).await, before);
    assert!(audit_rows(&f.db.pool).await.is_empty());

    f.db.cleanup().await;
}

fn attestation(date: &str, reference: &str) -> Value {
    json!({ "date": date, "reference": reference })
}

#[tokio::test]
async fn fr_001_nfr_005_do003_checklist_attestations_drive_the_compliance_gate() {
    let f = fixture().await;

    let (status, body) = call(&f.app, Method::GET, CHECKLIST_PATH, Some(&f.admin), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["gate_enforced"], false);
    assert_eq!(body["complete"], false);
    assert_eq!(body["gate_passes"], true);
    assert_eq!(body["items"].as_array().unwrap().len(), 4);
    assert_eq!(
        body["incomplete_items"],
        json!([
            "pia_completed",
            "ai_registry_logged",
            "privacy_notice_opt_out_active",
            "human_oversight_attested"
        ])
    );
    let mut conn = f.db.pool.acquire().await.unwrap();
    compliance::check_gate(&mut conn).await.unwrap();

    // Enforce the gate with two of four items attested.
    let (status, body) = patch_compliance(
        &f.app,
        &f.admin,
        json!({
            "gate_enforced": true,
            "items": {
                "pia_completed": attestation("2026-01-15", "PIA-2026-01"),
                "ai_registry_logged": attestation("2026-01-20", "REG-0042"),
            },
            "reason": "Enable DO 003 gate",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["gate_enforced"], true);
    assert_eq!(body["gate_passes"], false);
    assert_eq!(
        body["incomplete_items"],
        json!(["privacy_notice_opt_out_active", "human_oversight_attested"])
    );
    let pia = &body["items"][0];
    assert_eq!(pia["item"], "pia_completed");
    assert_eq!(pia["complete"], true);
    assert_eq!(pia["attestation"]["date"], "2026-01-15");
    assert_eq!(pia["attestation"]["reference"], "PIA-2026-01");
    assert_eq!(
        pia["attestation"]["attested_by_operator_id"],
        json!(f.admin_id)
    );

    let status = compliance::gate_status(&mut conn).await.unwrap();
    assert!(status.enforced && !status.passes());
    let err = compliance::check_gate(&mut conn).await.unwrap_err();
    let AppError::ComplianceGate(blocked) = &err else {
        panic!("expected ComplianceGate, got {err:?}");
    };
    assert_eq!(
        blocked.incomplete_items,
        vec![
            ComplianceItem::PrivacyNoticeOptOutActive,
            ComplianceItem::HumanOversightAttested
        ]
    );
    let response = err.into_response();
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let error: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(error["error"], "compliance_gate_blocked");
    assert_eq!(error["checklist_path"], CHECKLIST_PATH);
    assert_eq!(
        error["incomplete_items"][0]["item"],
        "privacy_notice_opt_out_active"
    );

    // Attest the rest: the gate passes.
    let (status, body) = patch_compliance(
        &f.app,
        &f.admin,
        json!({
            "items": {
                "privacy_notice_opt_out_active": attestation("2026-02-01", "Memo 12"),
                "human_oversight_attested": attestation("2026-02-02", "Memo 13"),
            },
            "reason": "Checklist complete",
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["complete"], true);
    assert_eq!(body["gate_passes"], true);
    compliance::check_gate(&mut conn).await.unwrap();

    // Clearing an item blocks the gate again.
    let (status, body) = patch_compliance(
        &f.app,
        &f.admin,
        json!({ "items": { "ai_registry_logged": null }, "reason": "Registry entry withdrawn" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["incomplete_items"], json!(["ai_registry_logged"]));
    assert!(compliance::check_gate(&mut conn).await.is_err());
    drop(conn);

    let rows = audit_rows(&f.db.pool).await;
    assert_eq!(rows.len(), 3);
    let (action, actor, entity_id, reason, before, after) = &rows[0];
    assert_eq!(action, "settings.do003_update");
    assert_eq!(*actor, Some(f.admin_id));
    assert_eq!(entity_id.as_deref(), Some("1"));
    assert_eq!(reason, "Enable DO 003 gate");
    assert_eq!(
        before,
        &json!({ "gate_enforced": false, "pia_completed": null, "ai_registry_logged": null })
    );
    assert_eq!(after["gate_enforced"], true);
    assert_eq!(after["pia_completed"]["reference"], "PIA-2026-01");
    let (_, _, _, _, before, after) = &rows[2];
    assert_eq!(before["ai_registry_logged"]["reference"], "REG-0042");
    assert_eq!(after, &json!({ "ai_registry_logged": null }));

    f.db.cleanup().await;
}

#[tokio::test]
async fn fr_001_nfr_006_do003_checklist_rejects_invalid_attestations() {
    let f = fixture().await;
    let before = stored_profile(&f.db.pool).await;

    for body in [
        json!({ "items": { "unknown_item": attestation("2026-01-15", "x") }, "reason": "r" }),
        json!({ "items": { "pia_completed": attestation("2026-02-30", "x") }, "reason": "r" }),
        json!({ "items": { "pia_completed": attestation("15/01/2026", "x") }, "reason": "r" }),
        json!({ "items": { "pia_completed": attestation("2999-01-01", "x") }, "reason": "r" }),
        json!({ "items": { "pia_completed": attestation("2026-01-15", "  ") }, "reason": "r" }),
        json!({ "items": { "pia_completed": attestation("2026-01-15", &"x".repeat(201)) }, "reason": "r" }),
        // There is no document upload.
        json!({
            "items": { "pia_completed": {
                "date": "2026-01-15", "reference": "x", "document": "pia.pdf"
            } },
            "reason": "r",
        }),
        json!({ "gate_enforced": "yes", "reason": "r" }),
    ] {
        let (status, response) = patch_compliance(&f.app, &f.admin, body.clone()).await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{body} -> {response}"
        );
    }

    assert_eq!(stored_profile(&f.db.pool).await, before);
    assert!(audit_rows(&f.db.pool).await.is_empty());

    f.db.cleanup().await;
}
