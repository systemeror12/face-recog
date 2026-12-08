//! `Admin` `Operator` list tests against a real PostgreSQL + `pgvector`
//! server (NFR-001, NFR-002): lockout state, toggles, and access rules for
//! `GET /api/admin/operators`.

mod common;

use axum::http::{Method, StatusCode};
use common::TestDb;
use common::operators::*;
use serde_json::{Value, json};

const ADMIN_PASSWORD: &str = "tamarind-orbit-7-lantern";
const STAFF_PASSWORD: &str = "copper kettle meadow 42";
const WRONG_PASSWORD: &str = "definitely-not-the-password";
const LIST_URI: &str = "/api/admin/operators";

async fn list(app: &axum::Router, cookie: Option<&str>) -> (StatusCode, Value) {
    let (status, _, body) = send(app, request(Method::GET, LIST_URI, cookie, None)).await;
    (status, body)
}

fn entry<'a>(body: &'a Value, username: &str) -> &'a Value {
    body.as_array()
        .unwrap()
        .iter()
        .find(|item| item["username"] == username)
        .unwrap_or_else(|| panic!("{username} missing from {body}"))
}

#[tokio::test]
async fn nfr_001_nfr_002_admin_lists_operators_with_lockout_and_permissions() {
    let db = TestDb::migrated().await;
    insert_operator(&db.pool, "admin.list", "admin", ADMIN_PASSWORD).await;
    let guard = insert_operator(&db.pool, "guard.toggled", "guard", STAFF_PASSWORD).await;
    insert_operator(&db.pool, "guard.locked", "guard", STAFF_PASSWORD).await;
    insert_operator(&db.pool, "registrar.list", "registrar", STAFF_PASSWORD).await;
    store_pin(&db.pool, guard, "482915").await;
    sqlx::query("UPDATE operators SET permissions = $2 WHERE id = $1")
        .bind(guard)
        .bind(json!({ "kiosk.activate": false, "reports.export": true }))
        .execute(&db.pool)
        .await
        .unwrap();
    let app = app(&db.pool);
    for _ in 0..5 {
        login(&app, "guard.locked", WRONG_PASSWORD).await;
    }

    let (status, _) = list(&app, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (guard_cookie, _) = sign_in(&app, "guard.toggled", STAFF_PASSWORD).await;
    let (status, body) = list(&app, Some(&guard_cookie)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["error"], "forbidden");
    let (registrar_cookie, _) = sign_in(&app, "registrar.list", STAFF_PASSWORD).await;
    let (status, _) = list(&app, Some(&registrar_cookie)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let (admin_cookie, _) = sign_in(&app, "admin.list", ADMIN_PASSWORD).await;
    let (status, body) = list(&app, Some(&admin_cookie)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body.as_array().unwrap().len(), 4);

    let locked = entry(&body, "guard.locked");
    assert_eq!(locked["role_preset"], "guard");
    assert_eq!(locked["is_active"], true);
    assert_eq!(locked["lockout_tier"], 1);
    assert_eq!(locked["failed_login_attempts"], 0);
    assert!(locked["locked_until"].is_string());
    let retry = locked["retry_after_secs"].as_u64().unwrap();
    assert!((1..=30).contains(&retry), "retry_after_secs {retry}");

    let toggled = entry(&body, "guard.toggled");
    assert_eq!(toggled["has_pin"], true);
    assert!(toggled["retry_after_secs"].is_null());
    assert!(toggled["locked_until"].is_null());
    assert_eq!(
        toggled["overrides"],
        json!({ "kiosk.activate": false, "reports.export": true })
    );
    let permissions = permission_keys(toggled);
    assert!(permissions.contains(&"reports.export".to_owned()));
    assert!(!permissions.contains(&"kiosk.activate".to_owned()));

    let admin = entry(&body, "admin.list");
    assert_eq!(admin["has_pin"], false);
    let admin_permissions = permission_keys(admin);
    assert_eq!(
        admin_permissions.len(),
        facerecog::auth::Permission::ALL.len()
    );
    assert!(admin_permissions.contains(&"realtime.view".to_owned()));

    for item in body.as_array().unwrap() {
        let object = item.as_object().unwrap();
        assert!(!object.contains_key("password_hash"));
        assert!(!object.contains_key("pin_hash"));
    }

    // Unlocking clears the countdown on the next read.
    let target = locked["id"].as_str().unwrap().to_owned();
    let (status, _, _) = send(
        &app,
        request(
            Method::POST,
            &format!("/api/admin/operators/{target}/unlock"),
            Some(&admin_cookie),
            Some(json!({ "reason": "Verified identity at the front office" })),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (_, body) = list(&app, Some(&admin_cookie)).await;
    let unlocked = entry(&body, "guard.locked");
    assert!(unlocked["retry_after_secs"].is_null());
    assert_eq!(unlocked["lockout_tier"], 0);

    db.cleanup().await;
}
