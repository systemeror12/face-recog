//! Server-side RBAC tests against a real PostgreSQL + `pgvector` server
//! (NFR-002, NFR-005): role presets, per-`Operator` toggles, `Kiosk` session
//! scope, and audited `Admin` permission changes.

mod common;

use axum::http::{Method, StatusCode};
use axum::routing::get;
use axum::{Json, Router};
use common::TestDb;
use common::operators::*;
use facerecog::AppState;
use facerecog::auth::{Permission, Require, perm};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

const ADMIN_PASSWORD: &str = "tamarind-orbit-7-lantern";
const STAFF_PASSWORD: &str = "copper kettle meadow 42";

/// A router with one probe route per guarded capability, mounted the way
/// downstream handlers use [`Require`].
fn probe_app(pool: &PgPool) -> Router {
    async fn probe(operator_id: Uuid) -> Json<Value> {
        Json(json!({ "operator_id": operator_id }))
    }
    Router::new()
        .route(
            "/probe/kiosk-activate",
            get(|Require(s, _): Require<perm::KioskActivate>| probe(s.operator.id)),
        )
        .route(
            "/probe/kiosk-control",
            get(|Require(s, _): Require<perm::KioskControl>| probe(s.operator.id)),
        )
        .route(
            "/probe/reports-export",
            get(|Require(s, _): Require<perm::ReportsExport>| probe(s.operator.id)),
        )
        .route(
            "/probe/settings-kiosk-manage",
            get(|Require(s, _): Require<perm::SettingsKioskManage>| probe(s.operator.id)),
        )
        .with_state(AppState::new(pool.clone()))
}

async fn probe(app: &Router, path: &str, cookie: Option<&str>) -> StatusCode {
    send(app, request(Method::GET, path, cookie, None)).await.0
}

fn permissions_uri(id: Uuid) -> String {
    format!("/api/admin/operators/{id}/permissions")
}

async fn put_permissions(
    app: &Router,
    cookie: &str,
    target: Uuid,
    body: Value,
) -> (StatusCode, Value) {
    let (status, _, body) = send(
        app,
        request(
            Method::PUT,
            &permissions_uri(target),
            Some(cookie),
            Some(body),
        ),
    )
    .await;
    (status, body)
}

#[tokio::test]
async fn nfr_002_presets_resolve_server_side_and_deny_with_403() {
    let db = TestDb::migrated().await;
    insert_operator(&db.pool, "admin.one", "admin", ADMIN_PASSWORD).await;
    insert_operator(&db.pool, "registrar.one", "registrar", STAFF_PASSWORD).await;
    let guard = insert_operator(&db.pool, "guard.one", "guard", STAFF_PASSWORD).await;
    let app = app(&db.pool);
    let probes = probe_app(&db.pool);

    let (admin, login_body) = sign_in(&app, "admin.one", ADMIN_PASSWORD).await;
    let all: Vec<String> = Permission::ALL.iter().map(|p| p.key().to_owned()).collect();
    let mut sorted = all.clone();
    sorted.sort();
    assert_eq!(permission_keys(&login_body), sorted);
    assert_eq!(login_body["has_pin"], false);

    let (registrar, _) = sign_in(&app, "registrar.one", STAFF_PASSWORD).await;
    let (status, body) = me(&app, &registrar).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        permission_keys(&body),
        ["attendance.manage", "people.manage", "reports.export"]
    );

    let (guard_cookie, _) = sign_in(&app, "guard.one", STAFF_PASSWORD).await;
    let (_, body) = me(&app, &guard_cookie).await;
    assert_eq!(
        permission_keys(&body),
        [
            "kiosk.activate",
            "kiosk.control",
            "kiosk.manual_check_in",
            "kiosk.undo",
            "kiosk.visitor_register",
            "settings.kiosk.view",
        ]
    );

    // Admin passes every probe; the other presets only their own.
    for path in [
        "/probe/kiosk-activate",
        "/probe/kiosk-control",
        "/probe/reports-export",
        "/probe/settings-kiosk-manage",
    ] {
        assert_eq!(probe(&probes, path, Some(&admin)).await, StatusCode::OK);
        assert_eq!(probe(&probes, path, None).await, StatusCode::UNAUTHORIZED);
    }
    assert_eq!(
        probe(&probes, "/probe/kiosk-activate", Some(&guard_cookie)).await,
        StatusCode::OK
    );
    assert_eq!(
        probe(&probes, "/probe/reports-export", Some(&guard_cookie)).await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        probe(&probes, "/probe/settings-kiosk-manage", Some(&guard_cookie)).await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        probe(&probes, "/probe/reports-export", Some(&registrar)).await,
        StatusCode::OK
    );
    assert_eq!(
        probe(&probes, "/probe/kiosk-activate", Some(&registrar)).await,
        StatusCode::FORBIDDEN
    );

    // Operator management routes need `operators.manage` (Admin only).
    for cookie in [&registrar, &guard_cookie] {
        let (status, _, body) = send(
            &app,
            request(Method::GET, &permissions_uri(guard), Some(cookie), None),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(body["error"], "forbidden");
        let (status, _) = put_permissions(
            &app,
            cookie,
            guard,
            json!({ "permissions": {}, "reason": "Trying to escalate" }),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }
    let (status, _, body) = send(
        &app,
        request(Method::GET, &permissions_uri(guard), Some(&admin), None),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["role_preset"], "guard");
    assert_eq!(body["overrides"], json!({}));

    db.cleanup().await;
}

#[tokio::test]
async fn nfr_002_nfr_005_operator_toggles_override_presets_on_the_next_request() {
    let db = TestDb::migrated().await;
    let admin = insert_operator(&db.pool, "admin.two", "admin", ADMIN_PASSWORD).await;
    let guard = insert_operator(&db.pool, "guard.two", "guard", STAFF_PASSWORD).await;
    let app = app(&db.pool);
    let probes = probe_app(&db.pool);
    let (admin_cookie, _) = sign_in(&app, "admin.two", ADMIN_PASSWORD).await;
    let (guard_cookie, _) = sign_in(&app, "guard.two", STAFF_PASSWORD).await;

    assert_eq!(
        probe(&probes, "/probe/kiosk-activate", Some(&guard_cookie)).await,
        StatusCode::OK
    );
    assert_eq!(
        probe(&probes, "/probe/reports-export", Some(&guard_cookie)).await,
        StatusCode::FORBIDDEN
    );

    let (status, body) = put_permissions(
        &app,
        &admin_cookie,
        guard,
        json!({
            "permissions": { "kiosk.activate": false, "reports.export": true },
            "reason": "Gate guard also prints daily reports"
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        body["overrides"],
        json!({ "kiosk.activate": false, "reports.export": true })
    );
    assert!(
        !body["permissions"]
            .as_array()
            .unwrap()
            .contains(&json!("kiosk.activate"))
    );

    // The same, still-open session sees the change without signing in again.
    assert_eq!(
        probe(&probes, "/probe/kiosk-activate", Some(&guard_cookie)).await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        probe(&probes, "/probe/reports-export", Some(&guard_cookie)).await,
        StatusCode::OK
    );
    assert_eq!(
        probe(&probes, "/probe/kiosk-control", Some(&guard_cookie)).await,
        StatusCode::OK
    );
    let (_, me_body) = me(&app, &guard_cookie).await;
    assert!(permission_keys(&me_body).contains(&"reports.export".to_owned()));
    assert!(!permission_keys(&me_body).contains(&"kiosk.activate".to_owned()));

    let audits = audit_rows(&db.pool).await;
    assert_eq!(audits.len(), 1);
    let (action, actor, entity, reason, before, after) = &audits[0];
    assert_eq!(action, "operator.permissions_update");
    assert_eq!(*actor, Some(admin));
    assert_eq!(entity.as_deref(), Some(guard.to_string().as_str()));
    assert_eq!(reason, "Gate guard also prints daily reports");
    assert_eq!(before["overrides"], json!({}));
    assert!(
        before["permissions"]
            .as_array()
            .unwrap()
            .contains(&json!("kiosk.activate"))
    );
    assert_eq!(
        after["overrides"],
        json!({ "kiosk.activate": false, "reports.export": true })
    );

    // Clearing the toggles restores the preset.
    let (status, _) = put_permissions(
        &app,
        &admin_cookie,
        guard,
        json!({ "permissions": {}, "reason": "Back to the Guard preset" }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        probe(&probes, "/probe/kiosk-activate", Some(&guard_cookie)).await,
        StatusCode::OK
    );
    assert_eq!(audit_rows(&db.pool).await.len(), 2);

    db.cleanup().await;
}

#[tokio::test]
async fn nfr_002_nfr_005_invalid_permission_changes_are_rejected_without_audit() {
    let db = TestDb::migrated().await;
    let admin = insert_operator(&db.pool, "admin.three", "admin", ADMIN_PASSWORD).await;
    let other_admin = insert_operator(&db.pool, "admin.four", "admin", ADMIN_PASSWORD).await;
    let guard = insert_operator(&db.pool, "guard.three", "guard", STAFF_PASSWORD).await;
    let app = app(&db.pool);
    let probes = probe_app(&db.pool);
    let (admin_cookie, _) = sign_in(&app, "admin.three", ADMIN_PASSWORD).await;

    let cases = [
        // Admin-only permissions are never grantable to other presets.
        (
            guard,
            json!({ "permissions": { "settings.kiosk.manage": true }, "reason": "Escalate" }),
        ),
        (
            guard,
            json!({ "permissions": { "operators.manage": true }, "reason": "Escalate" }),
        ),
        // Unknown keys are refused rather than silently stored.
        (
            guard,
            json!({ "permissions": { "kiosk.fly": true }, "reason": "Typo" }),
        ),
        // Admin permissions are fixed, including for oneself.
        (
            other_admin,
            json!({ "permissions": { "operators.manage": false }, "reason": "Demote" }),
        ),
        (
            admin,
            json!({ "permissions": { "kiosk.activate": false }, "reason": "Self" }),
        ),
        // A reason is mandatory for the Audit Log.
        (
            guard,
            json!({ "permissions": { "kiosk.undo": false }, "reason": "  " }),
        ),
    ];
    for (target, body) in cases {
        let (status, response) = put_permissions(&app, &admin_cookie, target, body.clone()).await;
        assert_eq!(
            status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{body} -> {response}"
        );
        assert_eq!(response["error"], "validation");
    }

    let (status, _) = put_permissions(
        &app,
        &admin_cookie,
        Uuid::new_v4(),
        json!({ "permissions": {}, "reason": "Missing operator" }),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    // A toggle written straight into the database still cannot escalate.
    sqlx::query(
        "UPDATE operators SET permissions = '{\"settings.kiosk.manage\": true}'::jsonb
         WHERE id = $1",
    )
    .bind(guard)
    .execute(&db.pool)
    .await
    .unwrap();
    let (guard_cookie, _) = sign_in(&app, "guard.three", STAFF_PASSWORD).await;
    assert_eq!(
        probe(&probes, "/probe/settings-kiosk-manage", Some(&guard_cookie)).await,
        StatusCode::FORBIDDEN
    );

    let stored: Value = sqlx::query_scalar("SELECT permissions FROM operators WHERE id = $1")
        .bind(other_admin)
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(stored, json!({}));
    assert!(audit_rows(&db.pool).await.is_empty());

    db.cleanup().await;
}

#[tokio::test]
async fn nfr_002_kiosk_sessions_cannot_reach_dashboard_permissions() {
    let db = TestDb::migrated().await;
    let admin = insert_operator(&db.pool, "admin.kiosk", "admin", ADMIN_PASSWORD).await;
    let guard = insert_operator(&db.pool, "guard.kiosk", "guard", STAFF_PASSWORD).await;
    let kiosk = create_kiosk(&db.pool, "Main Gate").await;
    let app = app(&db.pool);
    let probes = probe_app(&db.pool);

    // Even an Admin-activated Kiosk browser only carries Kiosk-scoped rights.
    let kiosk_cookie = kiosk_session_cookie(&db.pool, admin, kiosk).await;
    let (status, body) = me(&app, &kiosk_cookie).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["session"]["kind"], "kiosk");
    assert_eq!(
        permission_keys(&body),
        [
            "kiosk.control",
            "kiosk.manual_check_in",
            "kiosk.undo",
            "kiosk.visitor_register",
            "settings.kiosk.view",
        ]
    );
    assert_eq!(
        probe(&probes, "/probe/kiosk-control", Some(&kiosk_cookie)).await,
        StatusCode::OK
    );
    for path in [
        "/probe/settings-kiosk-manage",
        "/probe/kiosk-activate",
        "/probe/reports-export",
    ] {
        assert_eq!(
            probe(&probes, path, Some(&kiosk_cookie)).await,
            StatusCode::FORBIDDEN,
            "{path}"
        );
    }
    let (status, _, _) = send(
        &app,
        request(
            Method::GET,
            &permissions_uri(guard),
            Some(&kiosk_cookie),
            None,
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _, _) = send(
        &app,
        request(
            Method::POST,
            &format!("/api/admin/operators/{guard}/unlock"),
            Some(&kiosk_cookie),
            Some(json!({ "reason": "From the kiosk" })),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    db.cleanup().await;
}
