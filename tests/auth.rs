//! `Operator` authentication tests against a real PostgreSQL + `pgvector`
//! server (NFR-001, FR-1 D3): CLI bootstrap, Argon2id hashing, cookie
//! sessions, progressive lockout, and `Admin` unlock.

mod common;

use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode, header};
use common::TestDb;
use facerecog::auth::bootstrap::{self, BootstrapError, BootstrapRequest};
use facerecog::auth::lockout::LOCKOUT_SCHEDULE_SECS;
use facerecog::auth::password::{self, Password};
use facerecog::auth::session::{self, SessionKind};
use facerecog::{AppState, router};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use tower::ServiceExt;
use uuid::Uuid;

const ADMIN_PASSWORD: &str = "tamarind-orbit-7-lantern";
const STAFF_PASSWORD: &str = "copper kettle meadow 42";
const WRONG_PASSWORD: &str = "definitely-not-the-password";

fn app(pool: &PgPool) -> Router {
    let dist = std::env::temp_dir().join("facerecog-auth-tests-no-spa");
    router(AppState::new(pool.clone()), &dist)
}

async fn insert_operator(pool: &PgPool, username: &str, role: &str, password: &str) -> Uuid {
    let hash = password::hash_password(&Password::new(password)).unwrap();
    sqlx::query_scalar(
        "INSERT INTO operators (username, display_name, role_preset, password_hash)
         VALUES ($1, 'Test Operator', $2, $3) RETURNING id",
    )
    .bind(username)
    .bind(role)
    .bind(hash)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn send(app: &Router, request: Request<Body>) -> (StatusCode, HeaderMap, Value) {
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, headers, body)
}

fn post_json(uri: &str, cookie: Option<&str>, body: Value) -> Request<Body> {
    let mut builder = Request::post(uri).header(header::CONTENT_TYPE, "application/json");
    if let Some(cookie) = cookie {
        builder = builder.header(header::COOKIE, cookie);
    }
    builder.body(Body::from(body.to_string())).unwrap()
}

async fn login(app: &Router, username: &str, password: &str) -> (StatusCode, HeaderMap, Value) {
    send(
        app,
        post_json(
            "/api/auth/login",
            None,
            json!({ "username": username, "password": password }),
        ),
    )
    .await
}

async fn me(app: &Router, cookie: &str) -> (StatusCode, Value) {
    let request = Request::get("/api/auth/me")
        .header(header::COOKIE, cookie)
        .body(Body::empty())
        .unwrap();
    let (status, _, body) = send(app, request).await;
    (status, body)
}

/// `name=value` of the session cookie set by a response.
fn session_cookie(headers: &HeaderMap) -> String {
    let set_cookie = headers.get(header::SET_COOKIE).unwrap().to_str().unwrap();
    set_cookie.split(';').next().unwrap().to_owned()
}

async fn sign_in(app: &Router, username: &str, password: &str) -> String {
    let (status, headers, body) = login(app, username, password).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    session_cookie(&headers)
}

fn retry_after(headers: &HeaderMap) -> u64 {
    headers
        .get(header::RETRY_AFTER)
        .unwrap()
        .to_str()
        .unwrap()
        .parse()
        .unwrap()
}

async fn lockout_state(pool: &PgPool, id: Uuid) -> (i32, i16, Option<f64>) {
    sqlx::query_as(
        "SELECT failed_login_attempts, lockout_tier,
                EXTRACT(EPOCH FROM locked_until - now())::float8
         FROM operators WHERE id = $1",
    )
    .bind(id)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// Pretends the current lockout window has already passed.
async fn expire_lock(pool: &PgPool, id: Uuid) {
    sqlx::query("UPDATE operators SET locked_until = now() - interval '1 second' WHERE id = $1")
        .bind(id)
        .execute(pool)
        .await
        .unwrap();
}

fn bootstrap_request(username: &str, password: &str) -> BootstrapRequest {
    BootstrapRequest {
        username: username.into(),
        display_name: "School Admin".into(),
        password: Password::new(password),
    }
}

#[tokio::test]
async fn nfr_001_bootstrap_creates_first_admin_once_with_cli_audit_entry() {
    let db = TestDb::migrated().await;

    let weak = bootstrap::bootstrap_admin(&db.pool, bootstrap_request("admin.ops", "short")).await;
    assert!(matches!(weak, Err(BootstrapError::WeakPassword(_))));
    let named = bootstrap::bootstrap_admin(
        &db.pool,
        bootstrap_request("admin.ops", "admin.ops-is-my-pass"),
    )
    .await;
    assert!(matches!(named, Err(BootstrapError::WeakPassword(_))));

    let admin =
        bootstrap::bootstrap_admin(&db.pool, bootstrap_request("admin.ops", ADMIN_PASSWORD))
            .await
            .unwrap();
    assert_eq!(admin.role_preset.as_db_str(), "admin");

    let (role, hash): (String, String) =
        sqlx::query_as("SELECT role_preset, password_hash FROM operators WHERE id = $1")
            .bind(admin.id)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert_eq!(role, "admin");
    assert!(hash.starts_with("$argon2id$"));
    assert!(!hash.contains(ADMIN_PASSWORD));

    let audit: (String, Option<Uuid>, String, Option<String>, Value) = sqlx::query_as(
        "SELECT actor_type, actor_operator_id, action, entity_id, after_state FROM audit_log",
    )
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(audit.0, "cli");
    assert_eq!(audit.1, None);
    assert_eq!(audit.2, "operator.bootstrap_admin");
    assert_eq!(audit.3, Some(admin.id.to_string()));
    assert_eq!(audit.4["username"], "admin.ops");
    assert!(!audit.4.to_string().contains("argon2"));

    let again =
        bootstrap::bootstrap_admin(&db.pool, bootstrap_request("second.admin", ADMIN_PASSWORD))
            .await;
    assert!(matches!(again, Err(BootstrapError::AdminExists)));

    // No setup or bootstrap route exists on the web API.
    for uri in ["/api/setup", "/api/admin/bootstrap", "/api/auth/bootstrap"] {
        let (status, _, _) = send(&app(&db.pool), post_json(uri, None, json!({}))).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
    }

    db.cleanup().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nfr_001_concurrent_bootstrap_creates_exactly_one_admin() {
    let db = TestDb::migrated().await;

    let runs = (0..4).map(|i| {
        let pool = db.pool.clone();
        tokio::spawn(async move {
            bootstrap::bootstrap_admin(
                &pool,
                bootstrap_request(&format!("admin{i}"), ADMIN_PASSWORD),
            )
            .await
        })
    });
    let results: Vec<_> = futures_join(runs).await;
    let created = results.iter().filter(|r| r.is_ok()).count();
    let refused = results
        .iter()
        .filter(|r| matches!(r, Err(BootstrapError::AdminExists)))
        .count();
    assert_eq!((created, refused), (1, 3));

    let admins: i64 =
        sqlx::query_scalar("SELECT count(*) FROM operators WHERE role_preset = 'admin'")
            .fetch_one(&db.pool)
            .await
            .unwrap();
    let audits: i64 = sqlx::query_scalar("SELECT count(*) FROM audit_log")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!((admins, audits), (1, 1));

    db.cleanup().await;
}

async fn futures_join<T: Send + 'static>(
    handles: impl Iterator<Item = tokio::task::JoinHandle<T>>,
) -> Vec<T> {
    let mut out = Vec::new();
    for handle in handles.collect::<Vec<_>>() {
        out.push(handle.await.unwrap());
    }
    out
}

/// `DATABASE_URL` for the test's throwaway database.
async fn database_url(pool: &PgPool) -> String {
    let name: String = sqlx::query_scalar("SELECT current_database()")
        .fetch_one(pool)
        .await
        .unwrap();
    let env = facerecog::config::EnvSource::load();
    let base = env
        .get("TEST_DATABASE_URL")
        .or_else(|| env.get("DATABASE_URL"))
        .unwrap();
    let (head, query) = match base.split_once('?') {
        Some((head, query)) => (head.to_owned(), format!("?{query}")),
        None => (base.clone(), String::new()),
    };
    let (server, _) = head.rsplit_once('/').unwrap();
    format!("{server}/{name}{query}")
}

fn run_cli(database_url: &str, password_env: Option<&str>, stdin: &str) -> std::process::Output {
    use std::io::Write;
    let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_facerecog"));
    command
        .args([
            "admin",
            "bootstrap",
            "--username",
            "cli.admin",
            "--display-name",
            "CLI Admin",
        ])
        .env("DATABASE_URL", database_url)
        .env("RUST_LOG", "trace")
        .env_remove(bootstrap::PASSWORD_ENV)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    if let Some(value) = password_env {
        command.env(bootstrap::PASSWORD_ENV, value);
    }
    let mut child = command.spawn().unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(stdin.as_bytes())
        .unwrap();
    child.wait_with_output().unwrap()
}

#[tokio::test]
async fn nfr_001_cli_admin_bootstrap_reads_password_without_echoing_it() {
    let db = TestDb::migrated().await;
    let url = database_url(&db.pool).await;

    let weak = run_cli(&url, None, "weakpass\n");
    let weak_output = format!(
        "{}{}",
        String::from_utf8_lossy(&weak.stdout),
        String::from_utf8_lossy(&weak.stderr)
    );
    assert!(!weak.status.success());
    assert!(
        weak_output.contains("at least 12 characters"),
        "{weak_output}"
    );
    assert!(!weak_output.contains("weakpass"));

    let created = run_cli(&url, Some(ADMIN_PASSWORD), "");
    let created_output = format!(
        "{}{}",
        String::from_utf8_lossy(&created.stdout),
        String::from_utf8_lossy(&created.stderr)
    );
    assert!(created.status.success(), "{created_output}");
    assert!(created_output.contains("Created Admin Operator cli.admin"));
    assert!(!created_output.contains(ADMIN_PASSWORD));

    let again = run_cli(&url, None, &format!("{ADMIN_PASSWORD}\n"));
    let again_output = String::from_utf8_lossy(&again.stderr).into_owned();
    assert!(!again.status.success());
    assert!(again_output.contains("already exists"), "{again_output}");
    assert!(!again_output.contains(ADMIN_PASSWORD));

    let cookie = sign_in(&app(&db.pool), "CLI.Admin", ADMIN_PASSWORD).await;
    assert!(cookie.starts_with("__Host-facerecog_session="));

    db.cleanup().await;
}

#[derive(Clone, Default)]
struct LogCapture(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for LogCapture {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Process-wide TRACE log capture for this test binary. Thread-scoped
/// subscribers miss events while other tests run in parallel, so every test
/// here logs into one buffer, which must never contain a password.
fn global_log_capture() -> &'static LogCapture {
    static CAPTURE: std::sync::OnceLock<LogCapture> = std::sync::OnceLock::new();
    CAPTURE.get_or_init(|| {
        let capture = LogCapture::default();
        let writer = capture.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_ansi(false)
            .with_writer(move || writer.clone())
            .finish();
        tracing::subscriber::set_global_default(subscriber).expect("install log capture");
        capture
    })
}

#[tokio::test]
async fn nfr_001_identical_passwords_get_distinct_argon2id_hashes_and_never_reach_logs() {
    let capture = global_log_capture();
    let db = TestDb::migrated().await;
    let first =
        bootstrap::bootstrap_admin(&db.pool, bootstrap_request("first.admin", STAFF_PASSWORD))
            .await
            .unwrap();
    let second = insert_operator(&db.pool, "second.registrar", "registrar", STAFF_PASSWORD).await;

    let hashes: Vec<String> = sqlx::query_scalar(
        "SELECT password_hash FROM operators WHERE id = ANY($1) ORDER BY username",
    )
    .bind(vec![first.id, second])
    .fetch_all(&db.pool)
    .await
    .unwrap();
    assert_eq!(hashes.len(), 2);
    assert_ne!(hashes[0], hashes[1]);
    for hash in &hashes {
        assert!(hash.starts_with("$argon2id$v=19$"));
        assert!(!hash.contains(STAFF_PASSWORD));
    }

    let app = app(&db.pool);
    sign_in(&app, "first.admin", STAFF_PASSWORD).await;
    sign_in(&app, "second.registrar", STAFF_PASSWORD).await;
    let (status, _, body) = login(&app, "second.registrar", WRONG_PASSWORD).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(body.get("password_hash").is_none());

    let request: facerecog::auth::routes::LoginRequest =
        serde_json::from_value(json!({ "username": "x", "password": STAFF_PASSWORD })).unwrap();
    tracing::debug!(?request, "login request debug output");

    db.cleanup().await;
    let logs = String::from_utf8_lossy(&capture.0.lock().unwrap()).into_owned();
    assert!(logs.contains("operator signed in"), "{logs}");
    assert!(
        logs.contains("INSERT INTO operators"),
        "sqlx statements are captured: {logs}"
    );
    assert!(!logs.contains(STAFF_PASSWORD));
    assert!(!logs.contains(WRONG_PASSWORD));
}

#[tokio::test]
async fn nfr_001_login_sets_hardened_cookie_and_logout_revokes_session() {
    let db = TestDb::migrated().await;
    let id = insert_operator(&db.pool, "registrar.one", "registrar", STAFF_PASSWORD).await;
    let app = app(&db.pool);

    let (status, headers, body) = login(&app, "Registrar.One", STAFF_PASSWORD).await;
    assert_eq!(status, StatusCode::OK);
    let set_cookie = headers.get(header::SET_COOKIE).unwrap().to_str().unwrap();
    for flag in ["HttpOnly", "SameSite=Strict", "Secure", "Path=/"] {
        assert!(set_cookie.contains(flag), "{set_cookie}");
    }
    assert_eq!(body["operator"]["id"], id.to_string());
    assert_eq!(body["operator"]["role_preset"], "registrar");
    assert_eq!(body["session"]["kind"], "dashboard");
    assert!(!body.to_string().contains("argon2"));
    assert!(body["operator"].get("password_hash").is_none());
    assert!(body["operator"].get("pin_hash").is_none());

    // Only the SHA-256 digest of the token is stored.
    let cookie = session_cookie(&headers);
    let token = cookie.split_once('=').unwrap().1;
    let stored: Vec<Vec<u8>> = sqlx::query_scalar("SELECT token_hash FROM sessions")
        .fetch_all(&db.pool)
        .await
        .unwrap();
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].len(), 32);
    assert_ne!(hex(&stored[0]), token);

    let (status, body) = me(&app, &cookie).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["operator"]["username"], "registrar.one");

    let (status, headers, _) = send(
        &app,
        post_json("/api/auth/logout", Some(&cookie), json!({})),
    )
    .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert!(
        headers
            .get(header::SET_COOKIE)
            .unwrap()
            .to_str()
            .unwrap()
            .contains("Max-Age=0")
    );
    assert_eq!(me(&app, &cookie).await.0, StatusCode::UNAUTHORIZED);

    let request = Request::get("/api/auth/me").body(Body::empty()).unwrap();
    let (status, _, body) = send(&app, request).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["error"], "unauthorized");

    db.cleanup().await;
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[tokio::test]
async fn nfr_001_unknown_and_inactive_operators_get_the_same_401() {
    let db = TestDb::migrated().await;
    let id = insert_operator(&db.pool, "inactive.guard", "guard", STAFF_PASSWORD).await;
    sqlx::query("UPDATE operators SET is_active = FALSE WHERE id = $1")
        .bind(id)
        .execute(&db.pool)
        .await
        .unwrap();
    let app = app(&db.pool);

    let (unknown_status, _, unknown) = login(&app, "nobody.here", STAFF_PASSWORD).await;
    let (inactive_status, _, inactive) = login(&app, "inactive.guard", STAFF_PASSWORD).await;
    assert_eq!(unknown_status, StatusCode::UNAUTHORIZED);
    assert_eq!(inactive_status, StatusCode::UNAUTHORIZED);
    assert_eq!(unknown, inactive);
    assert_eq!(unknown["error"], "invalid_credentials");
    assert_eq!(lockout_state(&db.pool, id).await.0, 0);

    db.cleanup().await;
}

#[tokio::test]
async fn nfr_001_dashboard_session_expires_after_30_minutes_idle() {
    let db = TestDb::migrated().await;
    insert_operator(&db.pool, "admin.idle", "admin", ADMIN_PASSWORD).await;
    let app = app(&db.pool);
    let cookie = sign_in(&app, "admin.idle", ADMIN_PASSWORD).await;

    // 29 minutes idle: one minute left. Activity pushes the deadline to 30m.
    sqlx::query(
        "UPDATE sessions SET created_at = now() - interval '29 minutes',
             last_seen_at = now() - interval '29 minutes',
             idle_expires_at = now() + interval '1 minute'",
    )
    .execute(&db.pool)
    .await
    .unwrap();
    assert_eq!(me(&app, &cookie).await.0, StatusCode::OK);
    let idle_left: f64 = sqlx::query_scalar(
        "SELECT EXTRACT(EPOCH FROM idle_expires_at - now())::float8 FROM sessions",
    )
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert!(
        (29.0 * 60.0..=30.0 * 60.0).contains(&idle_left),
        "{idle_left}"
    );

    // 31 minutes idle: rejected with 401.
    sqlx::query(
        "UPDATE sessions SET last_seen_at = now() - interval '31 minutes',
             idle_expires_at = now() - interval '1 minute'",
    )
    .execute(&db.pool)
    .await
    .unwrap();
    let (status, body) = me(&app, &cookie).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(body["error"], "unauthorized");

    // Activity never extends past the absolute deadline.
    let cookie = sign_in(&app, "admin.idle", ADMIN_PASSWORD).await;
    sqlx::query(
        "UPDATE sessions SET absolute_expires_at = now() + interval '5 minutes',
             idle_expires_at = now() + interval '1 minute'
         WHERE revoked_at IS NULL AND idle_expires_at > now()",
    )
    .execute(&db.pool)
    .await
    .unwrap();
    let (status, body) = me(&app, &cookie).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        body["session"]["idle_expires_at"],
        body["session"]["absolute_expires_at"]
    );

    db.cleanup().await;
}

async fn create_kiosk(pool: &PgPool, name: &str) -> Uuid {
    sqlx::query_scalar("INSERT INTO kiosks (name) VALUES ($1) RETURNING id")
        .bind(name)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn kiosk_session_cookie(pool: &PgPool, operator_id: Uuid, kiosk_id: Uuid) -> (String, u64) {
    let mut tx = pool.begin().await.unwrap();
    let new = session::create(&mut tx, operator_id, SessionKind::Kiosk(kiosk_id))
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let cookies = facerecog::auth::CookieSettings::default();
    let set_cookie = cookies.set_cookie(&new.token, new.kind);
    let cookie = set_cookie
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_owned();
    (cookie, new.revoked_kiosk_sessions)
}

#[tokio::test]
async fn nfr_001_kiosk_session_stays_valid_for_16_hours_without_extension() {
    let db = TestDb::migrated().await;
    let guard = insert_operator(&db.pool, "guard.gate", "guard", STAFF_PASSWORD).await;
    let kiosk = create_kiosk(&db.pool, "Front Gate").await;
    let app = app(&db.pool);
    let (cookie, revoked) = kiosk_session_cookie(&db.pool, guard, kiosk).await;
    assert_eq!(revoked, 0);

    let lifetime: f64 = sqlx::query_scalar(
        "SELECT EXTRACT(EPOCH FROM absolute_expires_at - created_at)::float8 FROM sessions",
    )
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(lifetime, 16.0 * 3600.0);

    // 15h59m into a shift, after hours without dashboard-style activity.
    sqlx::query(
        "UPDATE sessions SET created_at = now() - interval '15 hours 59 minutes',
             last_seen_at = now() - interval '3 hours',
             idle_expires_at = now() + interval '1 minute',
             absolute_expires_at = now() + interval '1 minute'",
    )
    .execute(&db.pool)
    .await
    .unwrap();
    let (status, body) = me(&app, &cookie).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["session"]["kind"], "kiosk");
    let idle_left: f64 = sqlx::query_scalar(
        "SELECT EXTRACT(EPOCH FROM idle_expires_at - now())::float8 FROM sessions",
    )
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert!(
        idle_left <= 60.0,
        "kiosk deadline must not move: {idle_left}"
    );

    // Past 16 hours: rejected.
    sqlx::query(
        "UPDATE sessions SET idle_expires_at = now() - interval '1 second',
             absolute_expires_at = now() - interval '1 second'",
    )
    .execute(&db.pool)
    .await
    .unwrap();
    assert_eq!(me(&app, &cookie).await.0, StatusCode::UNAUTHORIZED);

    // A new activation revokes the prior unrevoked session on the Kiosk.
    let (first, _) = kiosk_session_cookie(&db.pool, guard, kiosk).await;
    let (second, revoked) = kiosk_session_cookie(&db.pool, guard, kiosk).await;
    assert_eq!(revoked, 1);
    assert_eq!(me(&app, &first).await.0, StatusCode::UNAUTHORIZED);
    assert_eq!(me(&app, &second).await.0, StatusCode::OK);

    db.cleanup().await;
}

#[tokio::test]
async fn nfr_001_five_failures_lock_out_progressively_and_survive_restart() {
    let db = TestDb::migrated().await;
    let id = insert_operator(&db.pool, "registrar.lock", "registrar", STAFF_PASSWORD).await;
    let app = app(&db.pool);

    for (tier, expected_secs) in [(1, 30.0), (2, 120.0), (3, 300.0), (4, 900.0), (4, 900.0)] {
        for attempt in 1..=4 {
            let (status, _, _) = login(&app, "registrar.lock", WRONG_PASSWORD).await;
            assert_eq!(
                status,
                StatusCode::UNAUTHORIZED,
                "tier {tier} attempt {attempt}"
            );
        }
        let (status, headers, body) = login(&app, "registrar.lock", WRONG_PASSWORD).await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(body["error"], "locked_out");
        let wait = retry_after(&headers) as f64;
        assert!(
            (expected_secs - 2.0..=expected_secs).contains(&wait),
            "{wait}"
        );

        let (failed, stored_tier, remaining) = lockout_state(&db.pool, id).await;
        assert_eq!((failed, stored_tier), (0, tier));
        assert!(remaining.unwrap() > expected_secs - 2.0);

        // Even the right password is refused while locked, and not counted.
        let (status, _, _) = login(&app, "registrar.lock", STAFF_PASSWORD).await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
        expire_lock(&db.pool, id).await;
    }
    assert_eq!(LOCKOUT_SCHEDULE_SECS, [30, 120, 300, 900]);

    // Lock again, then "restart" the server with a fresh pool and router.
    for _ in 0..5 {
        login(&app, "registrar.lock", WRONG_PASSWORD).await;
    }
    let restarted_pool = PgPoolOptions::new()
        .max_connections(2)
        .connect_with((*db.pool.connect_options()).clone())
        .await
        .unwrap();
    let restarted = router(
        AppState::new(restarted_pool.clone()),
        &std::env::temp_dir().join("facerecog-auth-tests-no-spa"),
    );
    let (status, headers, _) = login(&restarted, "registrar.lock", STAFF_PASSWORD).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert!(retry_after(&headers) > 800);

    // After the window passes, a correct password resets everything.
    expire_lock(&restarted_pool, id).await;
    sign_in(&restarted, "registrar.lock", STAFF_PASSWORD).await;
    let (failed, tier, remaining) = lockout_state(&db.pool, id).await;
    assert_eq!((failed, tier, remaining), (0, 0, None));
    let last_login: Option<chrono::DateTime<chrono::Utc>> =
        sqlx::query_scalar("SELECT last_login_at FROM operators WHERE id = $1")
            .bind(id)
            .fetch_one(&db.pool)
            .await
            .unwrap();
    assert!(last_login.is_some());

    restarted_pool.close().await;
    db.cleanup().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nfr_001_concurrent_wrong_passwords_cannot_lose_counts_or_bypass_lockout() {
    let db = TestDb::migrated().await;
    let id = insert_operator(&db.pool, "guard.race", "guard", STAFF_PASSWORD).await;
    let app = app(&db.pool);

    // 20 simultaneous wrong passwords: exactly five are counted (four 401s,
    // then the 429 that sets the lock) and the other fifteen hit the lock.
    let attempts = (0..20).map(|_| {
        let app = app.clone();
        tokio::spawn(async move { login(&app, "guard.race", WRONG_PASSWORD).await.0 })
    });
    let statuses = futures_join(attempts).await;
    let unauthorized = statuses
        .iter()
        .filter(|s| **s == StatusCode::UNAUTHORIZED)
        .count();
    let locked = statuses
        .iter()
        .filter(|s| **s == StatusCode::TOO_MANY_REQUESTS)
        .count();
    assert_eq!((unauthorized, locked), (4, 16), "{statuses:?}");
    let (failed, tier, remaining) = lockout_state(&db.pool, id).await;
    assert_eq!((failed, tier), (0, 1));
    assert!(remaining.unwrap() > 25.0);

    // Simultaneous correct passwords cannot slip past the lock either.
    let attempts = (0..5).map(|_| {
        let app = app.clone();
        tokio::spawn(async move { login(&app, "guard.race", STAFF_PASSWORD).await.0 })
    });
    let statuses = futures_join(attempts).await;
    assert!(
        statuses.iter().all(|s| *s == StatusCode::TOO_MANY_REQUESTS),
        "{statuses:?}"
    );
    assert_eq!(lockout_state(&db.pool, id).await.1, 1);
    let sessions: i64 = sqlx::query_scalar("SELECT count(*) FROM sessions")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(sessions, 0);

    db.cleanup().await;
}

#[tokio::test]
async fn nfr_001_admin_unlock_resets_lockout_with_audit_entry() {
    let db = TestDb::migrated().await;
    let admin = insert_operator(&db.pool, "admin.unlock", "admin", ADMIN_PASSWORD).await;
    insert_operator(&db.pool, "registrar.other", "registrar", STAFF_PASSWORD).await;
    let target = insert_operator(&db.pool, "guard.locked", "guard", STAFF_PASSWORD).await;
    let app = app(&db.pool);

    for _ in 0..5 {
        login(&app, "guard.locked", WRONG_PASSWORD).await;
    }
    assert_eq!(lockout_state(&db.pool, target).await.1, 1);
    let uri = format!("/api/admin/operators/{target}/unlock");
    let reason = json!({ "reason": "Verified identity at the front office" });

    let (status, _, _) = send(&app, post_json(&uri, None, reason.clone())).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let registrar = sign_in(&app, "registrar.other", STAFF_PASSWORD).await;
    let (status, _, body) = send(&app, post_json(&uri, Some(&registrar), reason.clone())).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["error"], "forbidden");

    let admin_cookie = sign_in(&app, "admin.unlock", ADMIN_PASSWORD).await;
    let (status, _, body) = send(
        &app,
        post_json(&uri, Some(&admin_cookie), json!({ "reason": "   " })),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["error"], "validation");
    assert_eq!(lockout_state(&db.pool, target).await.1, 1);

    let missing = format!("/api/admin/operators/{}/unlock", Uuid::new_v4());
    let (status, _, _) = send(
        &app,
        post_json(&missing, Some(&admin_cookie), reason.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);

    let audits_before: i64 = sqlx::query_scalar("SELECT count(*) FROM audit_log")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(audits_before, 0);

    let (status, _, body) = send(&app, post_json(&uri, Some(&admin_cookie), reason)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["lockout"]["lockout_tier"], 0);
    assert_eq!(lockout_state(&db.pool, target).await, (0, 0, None));

    let audit: (
        String,
        Option<Uuid>,
        String,
        String,
        Option<String>,
        Value,
        Value,
    ) = sqlx::query_as(
        "SELECT actor_type, actor_operator_id, action, reason, entity_id, before_state, after_state
         FROM audit_log",
    )
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(audit.0, "operator");
    assert_eq!(audit.1, Some(admin));
    assert_eq!(audit.2, "operator.unlock");
    assert_eq!(audit.3, "Verified identity at the front office");
    assert_eq!(audit.4, Some(target.to_string()));
    assert_eq!(audit.5["lockout_tier"], 1);
    assert!(audit.5["locked_until"].is_string());
    assert_eq!(audit.6["lockout_tier"], 0);
    assert!(audit.6["locked_until"].is_null());

    sign_in(&app, "guard.locked", STAFF_PASSWORD).await;

    db.cleanup().await;
}
