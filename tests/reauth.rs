//! `Operator` PIN and re-authentication tests against a real PostgreSQL +
//! `pgvector` server (NFR-001, NFR-002, NFR-005, FR-1 D2): Argon2id PIN
//! storage, audited PIN changes, and one lockout counter shared by sign-in,
//! password re-authentication, and PIN re-authentication.

mod common;

use axum::http::{Method, StatusCode};
use common::TestDb;
use common::operators::*;
use facerecog::AppError;
use facerecog::auth::lockout::LOCKOUT_SCHEDULE_SECS;
use facerecog::auth::reauth::{self, Credential, ReauthError, ReauthMethod, ReauthTarget};
use facerecog::auth::{Password, Permission, Pin};
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;

const ADMIN_PASSWORD: &str = "tamarind-orbit-7-lantern";
const STAFF_PASSWORD: &str = "copper kettle meadow 42";
const WRONG_PASSWORD: &str = "definitely-not-the-password";
const PIN: &str = "480317";
const WRONG_PIN: &str = "905172";

async fn reauth_pin(
    pool: &PgPool,
    target: ReauthTarget<'_>,
    value: &str,
) -> Result<reauth::Reauthenticated, ReauthError> {
    reauth::reauthenticate(pool, target, Credential::Pin(Pin::new(value))).await
}

async fn reauth_password(
    pool: &PgPool,
    target: ReauthTarget<'_>,
    value: &str,
) -> Result<reauth::Reauthenticated, ReauthError> {
    reauth::reauthenticate(pool, target, Credential::Password(Password::new(value))).await
}

async fn pin_hash(pool: &PgPool, id: Uuid) -> Option<String> {
    sqlx::query_scalar("SELECT pin_hash FROM operators WHERE id = $1")
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn nfr_001_nfr_005_pin_set_change_and_clear_store_only_argon2id_with_audit() {
    let db = TestDb::migrated().await;
    let guard = insert_operator(&db.pool, "guard.pin", "guard", STAFF_PASSWORD).await;
    let other = insert_operator(&db.pool, "guard.pin2", "guard", STAFF_PASSWORD).await;
    let app = app(&db.pool);
    let (cookie, _) = sign_in(&app, "guard.pin", STAFF_PASSWORD).await;
    let put_pin = |password: &str, pin: &str| {
        request(
            Method::PUT,
            "/api/auth/pin",
            Some(&cookie),
            Some(json!({ "password": password, "pin": pin })),
        )
    };

    let (status, _, _) = send(
        &app,
        request(
            Method::PUT,
            "/api/auth/pin",
            None,
            Some(json!({ "password": STAFF_PASSWORD, "pin": PIN })),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // Weak or malformed PINs are refused before the password is checked.
    for weak in ["123456", "111111", "48031", "48031x"] {
        let (status, _, body) = send(&app, put_pin(STAFF_PASSWORD, weak)).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{weak}");
        assert_eq!(body["error"], "validation");
        assert!(!body.to_string().contains(weak));
    }
    assert_eq!(lockout_state(&db.pool, guard).await.0, 0);

    // A wrong password counts toward lockout and keeps the session.
    let (status, _, body) = send(&app, put_pin(WRONG_PASSWORD, PIN)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["error"], "reauth_failed");
    assert_eq!(lockout_state(&db.pool, guard).await.0, 1);
    assert_eq!(pin_hash(&db.pool, guard).await, None);
    assert_eq!(me(&app, &cookie).await.0, StatusCode::OK);

    let (status, _, _) = send(&app, put_pin(STAFF_PASSWORD, PIN)).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let first_hash = pin_hash(&db.pool, guard).await.unwrap();
    assert!(first_hash.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"));
    assert!(!first_hash.contains(PIN));
    // A successful password re-authentication resets the counter.
    assert_eq!(lockout_state(&db.pool, guard).await.0, 0);
    let (_, body) = me(&app, &cookie).await;
    assert_eq!(body["has_pin"], true);

    // Two Operators with the same PIN get different salted hashes.
    store_pin(&db.pool, other, PIN).await;
    assert_ne!(pin_hash(&db.pool, other).await.unwrap(), first_hash);

    let (status, _, _) = send(&app, put_pin(STAFF_PASSWORD, "905172")).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_ne!(pin_hash(&db.pool, guard).await.unwrap(), first_hash);

    let delete = |password: &str| {
        request(
            Method::DELETE,
            "/api/auth/pin",
            Some(&cookie),
            Some(json!({ "password": password })),
        )
    };
    let (status, _, _) = send(&app, delete(WRONG_PASSWORD)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(pin_hash(&db.pool, guard).await.is_some());
    let (status, _, _) = send(&app, delete(STAFF_PASSWORD)).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(pin_hash(&db.pool, guard).await, None);
    assert_eq!(me(&app, &cookie).await.1["has_pin"], false);
    // Clearing an absent PIN is a no-op and is not audited.
    let (status, _, _) = send(&app, delete(STAFF_PASSWORD)).await;
    assert_eq!(status, StatusCode::NO_CONTENT);

    let audits = audit_rows(&db.pool).await;
    let actions: Vec<&str> = audits.iter().map(|a| a.0.as_str()).collect();
    assert_eq!(
        actions,
        [
            "operator.pin_set",
            "operator.pin_change",
            "operator.pin_clear"
        ]
    );
    for (_, actor, entity, _, before, after) in &audits {
        assert_eq!(*actor, Some(guard));
        assert_eq!(entity.as_deref(), Some(guard.to_string().as_str()));
        let text = format!("{before}{after}");
        assert!(!text.contains("argon2") && !text.contains(PIN), "{text}");
    }
    assert_eq!(audits[0].4, json!({ "has_pin": false }));
    assert_eq!(audits[0].5, json!({ "has_pin": true }));
    assert_eq!(audits[2].5, json!({ "has_pin": false }));

    db.cleanup().await;
}

#[tokio::test]
async fn nfr_002_pins_cannot_be_managed_from_a_kiosk_session() {
    let db = TestDb::migrated().await;
    let guard = insert_operator(&db.pool, "guard.station", "guard", STAFF_PASSWORD).await;
    let kiosk = create_kiosk(&db.pool, "Side Gate").await;
    let app = app(&db.pool);
    let cookie = kiosk_session_cookie(&db.pool, guard, kiosk).await;

    let (status, _, _) = send(
        &app,
        request(
            Method::PUT,
            "/api/auth/pin",
            Some(&cookie),
            Some(json!({ "password": STAFF_PASSWORD, "pin": PIN })),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(pin_hash(&db.pool, guard).await, None);
    assert_eq!(lockout_state(&db.pool, guard).await.0, 0);

    db.cleanup().await;
}

#[tokio::test]
async fn nfr_001_nfr_002_password_and_pin_failures_share_one_lockout_counter() {
    let db = TestDb::migrated().await;
    let guard = insert_operator(&db.pool, "guard.shared", "guard", STAFF_PASSWORD).await;
    store_pin(&db.pool, guard, PIN).await;
    let app = app(&db.pool);
    let me_target = ReauthTarget::Operator(guard);

    // Two failed sign-ins, then a failed PIN and a failed password.
    for _ in 0..2 {
        assert_eq!(
            login(&app, "guard.shared", WRONG_PASSWORD).await.0,
            StatusCode::UNAUTHORIZED
        );
    }
    assert!(matches!(
        reauth_pin(&db.pool, me_target, WRONG_PIN).await,
        Err(ReauthError::InvalidCredentials)
    ));
    assert!(matches!(
        reauth_password(&db.pool, me_target, WRONG_PASSWORD).await,
        Err(ReauthError::InvalidCredentials)
    ));
    assert_eq!(lockout_state(&db.pool, guard).await.0, 4);

    // The fifth failure, by PIN, locks for the first tier.
    match reauth_pin(&db.pool, me_target, WRONG_PIN).await {
        Err(ReauthError::LockedOut { retry_after_secs }) => {
            assert!(retry_after_secs <= LOCKOUT_SCHEDULE_SECS[0] as u64);
        }
        other => panic!("expected lockout, got {other:?}"),
    }
    let (failed, tier, remaining) = lockout_state(&db.pool, guard).await;
    assert_eq!((failed, tier), (0, 1));
    assert!(remaining.unwrap() > 25.0);

    // While locked, the right PIN, the right password, and sign-in all fail,
    // and none of them is counted.
    assert!(matches!(
        reauth_pin(&db.pool, me_target, PIN).await,
        Err(ReauthError::LockedOut { .. })
    ));
    assert!(matches!(
        reauth_password(&db.pool, me_target, STAFF_PASSWORD).await,
        Err(ReauthError::LockedOut { .. })
    ));
    assert_eq!(
        login(&app, "guard.shared", STAFF_PASSWORD).await.0,
        StatusCode::TOO_MANY_REQUESTS
    );
    assert_eq!(lockout_state(&db.pool, guard).await.0, 0);
    let mapped: AppError = ReauthError::LockedOut {
        retry_after_secs: 7,
    }
    .into();
    assert_eq!(mapped.status(), StatusCode::TOO_MANY_REQUESTS);

    // After the window, five more failures escalate to the second tier.
    expire_lock(&db.pool, guard).await;
    for _ in 0..4 {
        assert!(reauth_pin(&db.pool, me_target, WRONG_PIN).await.is_err());
    }
    assert_eq!(
        login(&app, "guard.shared", WRONG_PASSWORD).await.0,
        StatusCode::TOO_MANY_REQUESTS
    );
    let (_, tier, remaining) = lockout_state(&db.pool, guard).await;
    assert_eq!(tier, 2);
    assert!(remaining.unwrap() > (LOCKOUT_SCHEDULE_SECS[1] - 5) as f64);

    // A correct PIN after the window resets the counter and the tier.
    expire_lock(&db.pool, guard).await;
    assert!(reauth_pin(&db.pool, me_target, WRONG_PIN).await.is_err());
    let ok = reauth_pin(&db.pool, me_target, PIN).await.unwrap();
    assert_eq!(ok.operator_id, guard);
    assert_eq!(ok.method, ReauthMethod::Pin);
    assert_eq!(lockout_state(&db.pool, guard).await, (0, 0, None));

    db.cleanup().await;
}

#[tokio::test]
async fn nfr_002_reauth_by_username_returns_permissions_and_fails_closed() {
    let db = TestDb::migrated().await;
    let guard = insert_operator(&db.pool, "guard.relief", "guard", STAFF_PASSWORD).await;
    let registrar = insert_operator(&db.pool, "registrar.desk", "registrar", STAFF_PASSWORD).await;
    let inactive = insert_operator(&db.pool, "guard.former", "guard", STAFF_PASSWORD).await;
    store_pin(&db.pool, guard, PIN).await;
    store_pin(&db.pool, inactive, PIN).await;
    sqlx::query("UPDATE operators SET is_active = false WHERE id = $1")
        .bind(inactive)
        .execute(&db.pool)
        .await
        .unwrap();

    // Username lookup is case-insensitive and returns resolved permissions.
    let ok = reauth_pin(&db.pool, ReauthTarget::Username(" Guard.Relief "), PIN)
        .await
        .unwrap();
    assert_eq!(ok.operator_id, guard);
    assert_eq!(ok.username, "guard.relief");
    assert!(ok.require(Permission::KioskControl).is_ok());
    assert!(matches!(
        ok.require(Permission::SettingsKioskManage),
        Err(AppError::Forbidden)
    ));

    let ok = reauth_password(
        &db.pool,
        ReauthTarget::Username("registrar.desk"),
        STAFF_PASSWORD,
    )
    .await
    .unwrap();
    assert_eq!(ok.method, ReauthMethod::Password);
    assert!(matches!(
        ok.require(Permission::KioskControl),
        Err(AppError::Forbidden)
    ));

    // Toggles apply to re-authentication too.
    sqlx::query("UPDATE operators SET permissions = '{\"kiosk.control\": false}' WHERE id = $1")
        .bind(guard)
        .execute(&db.pool)
        .await
        .unwrap();
    let ok = reauth_pin(&db.pool, ReauthTarget::Operator(guard), PIN)
        .await
        .unwrap();
    assert!(!ok.permissions.contains(Permission::KioskControl));
    assert!(ok.permissions.contains(Permission::KioskUndo));

    // Unknown usernames and inactive Operators fail without counting.
    for target in [
        ReauthTarget::Username("nobody.here"),
        ReauthTarget::Username(""),
        ReauthTarget::Operator(Uuid::new_v4()),
        ReauthTarget::Username("guard.former"),
    ] {
        assert!(matches!(
            reauth_pin(&db.pool, target, PIN).await,
            Err(ReauthError::InvalidCredentials)
        ));
    }
    assert_eq!(lockout_state(&db.pool, inactive).await.0, 0);

    // A PIN for an Operator without one, a malformed PIN, and an oversized
    // password are all counted failures.
    let registrar_target = ReauthTarget::Operator(registrar);
    for value in [PIN, "12ab", "4803170"] {
        assert!(matches!(
            reauth_pin(&db.pool, registrar_target, value).await,
            Err(ReauthError::InvalidCredentials)
        ));
    }
    assert!(matches!(
        reauth_password(&db.pool, registrar_target, &"x7k-".repeat(40)).await,
        Err(ReauthError::InvalidCredentials)
    ));
    assert_eq!(lockout_state(&db.pool, registrar).await.0, 4);

    let mapped: AppError = ReauthError::InvalidCredentials.into();
    assert_eq!(mapped.status(), StatusCode::UNAUTHORIZED);

    db.cleanup().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nfr_001_nfr_002_concurrent_wrong_pins_cannot_lose_counts_or_bypass_lockout() {
    let db = TestDb::migrated().await;
    let guard = insert_operator(&db.pool, "guard.pinrace", "guard", STAFF_PASSWORD).await;
    store_pin(&db.pool, guard, PIN).await;

    // 20 simultaneous wrong PINs: exactly five are counted (four plain
    // failures, then the one that sets the lock) and the rest hit the lock.
    let attempts: Vec<_> = (0..20)
        .map(|_| {
            let pool = db.pool.clone();
            tokio::spawn(async move {
                reauth_pin(&pool, ReauthTarget::Operator(guard), WRONG_PIN).await
            })
        })
        .collect();
    let mut invalid = 0;
    let mut locked = 0;
    for attempt in attempts {
        match attempt.await.unwrap() {
            Err(ReauthError::InvalidCredentials) => invalid += 1,
            Err(ReauthError::LockedOut { .. }) => locked += 1,
            other => panic!("unexpected {other:?}"),
        }
    }
    assert_eq!((invalid, locked), (4, 16));
    let (failed, tier, _) = lockout_state(&db.pool, guard).await;
    assert_eq!((failed, tier), (0, 1));

    // Simultaneous correct PINs cannot slip past the lock either.
    let attempts: Vec<_> = (0..5)
        .map(|_| {
            let pool = db.pool.clone();
            tokio::spawn(async move { reauth_pin(&pool, ReauthTarget::Operator(guard), PIN).await })
        })
        .collect();
    for attempt in attempts {
        assert!(matches!(
            attempt.await.unwrap(),
            Err(ReauthError::LockedOut { .. })
        ));
    }
    assert_eq!(lockout_state(&db.pool, guard).await.1, 1);

    db.cleanup().await;
}

#[tokio::test]
async fn nfr_001_admin_login_reports_has_pin() {
    let db = TestDb::migrated().await;
    let admin = insert_operator(&db.pool, "admin.pin", "admin", ADMIN_PASSWORD).await;
    store_pin(&db.pool, admin, PIN).await;
    let app = app(&db.pool);
    let (_, body) = sign_in(&app, "admin.pin", ADMIN_PASSWORD).await;
    assert_eq!(body["has_pin"], true);
    assert!(!body.to_string().contains("argon2"));
    db.cleanup().await;
}
