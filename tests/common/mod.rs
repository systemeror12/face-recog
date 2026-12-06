//! Shared helpers for integration tests that need a real PostgreSQL +
//! `pgvector` server.
//!
//! Each test gets its own throwaway database on the server named by
//! `TEST_DATABASE_URL` (falling back to `DATABASE_URL`), read from the process
//! environment or `.env`. The database is dropped by [`TestDb::cleanup`].

#![allow(dead_code)]

use std::str::FromStr;

use facerecog::config::EnvSource;
use sqlx::postgres::{PgConnectOptions, PgPool, PgPoolOptions};
use sqlx::{AssertSqlSafe, Connection, PgConnection};

pub struct TestDb {
    pub pool: PgPool,
    admin: PgConnectOptions,
    name: String,
}

fn base_options() -> PgConnectOptions {
    let env = EnvSource::load();
    let url = env
        .get("TEST_DATABASE_URL")
        .or_else(|| env.get("DATABASE_URL"))
        .expect("set TEST_DATABASE_URL (or DATABASE_URL) to a PostgreSQL + pgvector server");
    PgConnectOptions::from_str(&url).expect("TEST_DATABASE_URL must be a valid PostgreSQL URL")
}

impl TestDb {
    /// Creates an empty database with no migrations applied.
    pub async fn empty() -> Self {
        let admin = base_options();
        let name = format!("facerecog_it_{}", uuid::Uuid::new_v4().simple());

        let mut conn = PgConnection::connect_with(&admin)
            .await
            .expect("connect to test PostgreSQL server");
        // The name is a generated UUID, so interpolating it is injection-safe.
        sqlx::raw_sql(AssertSqlSafe(format!(r#"CREATE DATABASE "{name}""#)))
            .execute(&mut conn)
            .await
            .expect("create throwaway test database");
        conn.close().await.ok();

        let pool = PgPoolOptions::new()
            .max_connections(4)
            .connect_with(admin.clone().database(&name))
            .await
            .expect("connect to throwaway test database");

        Self { pool, admin, name }
    }

    /// Creates a database with every migration applied.
    pub async fn migrated() -> Self {
        let db = Self::empty().await;
        facerecog::db::migrate(&db.pool)
            .await
            .expect("migrations apply cleanly");
        db
    }

    /// Closes the pool and drops the throwaway database.
    pub async fn cleanup(self) {
        self.pool.close().await;
        let mut conn = PgConnection::connect_with(&self.admin)
            .await
            .expect("reconnect to drop test database");
        sqlx::raw_sql(AssertSqlSafe(format!(
            r#"DROP DATABASE IF EXISTS "{}" WITH (FORCE)"#,
            self.name
        )))
        .execute(&mut conn)
        .await
        .expect("drop throwaway test database");
        conn.close().await.ok();
    }
}

/// Text literal for a pgvector value of `dims` dimensions, all set to `fill`.
pub fn vector_literal(dims: usize, fill: f32) -> String {
    let parts: Vec<String> = std::iter::repeat_n(fill.to_string(), dims).collect();
    format!("[{}]", parts.join(","))
}

/// Helpers for `Operator` auth, RBAC, and re-authentication tests.
pub mod operators {
    use axum::Router;
    use axum::body::Body;
    use axum::http::{HeaderMap, Method, Request, StatusCode, header};
    use facerecog::auth::password::{self, Password};
    use facerecog::auth::session::{self, SessionKind};
    use facerecog::auth::{CookieSettings, pin};
    use facerecog::{AppState, router};
    use http_body_util::BodyExt;
    use serde_json::{Value, json};
    use sqlx::PgPool;
    use tower::ServiceExt;
    use uuid::Uuid;

    pub fn app(pool: &PgPool) -> Router {
        let dist = std::env::temp_dir().join("facerecog-rbac-tests-no-spa");
        router(AppState::new(pool.clone()), &dist)
    }

    pub async fn insert_operator(
        pool: &PgPool,
        username: &str,
        role: &str,
        password: &str,
    ) -> Uuid {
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

    /// Stores an Argon2id hash of `value` as the `Operator`'s PIN directly.
    pub async fn store_pin(pool: &PgPool, id: Uuid, value: &str) {
        let hash = pin::hash_pin_async(pin::Pin::new(value)).await.unwrap();
        sqlx::query("UPDATE operators SET pin_hash = $2 WHERE id = $1")
            .bind(id)
            .bind(hash)
            .execute(pool)
            .await
            .unwrap();
    }

    pub async fn send(app: &Router, request: Request<Body>) -> (StatusCode, HeaderMap, Value) {
        let response = app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let headers = response.headers().clone();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        (status, headers, body)
    }

    pub fn request(
        method: Method,
        uri: &str,
        cookie: Option<&str>,
        body: Option<Value>,
    ) -> Request<Body> {
        let mut builder = Request::builder().method(method).uri(uri);
        if let Some(cookie) = cookie {
            builder = builder.header(header::COOKIE, cookie);
        }
        match body {
            Some(body) => builder
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
            None => builder.body(Body::empty()).unwrap(),
        }
    }

    pub async fn login(
        app: &Router,
        username: &str,
        password: &str,
    ) -> (StatusCode, HeaderMap, Value) {
        send(
            app,
            request(
                Method::POST,
                "/api/auth/login",
                None,
                Some(json!({ "username": username, "password": password })),
            ),
        )
        .await
    }

    /// Signs in and returns the `name=value` session cookie and the body.
    pub async fn sign_in(app: &Router, username: &str, password: &str) -> (String, Value) {
        let (status, headers, body) = login(app, username, password).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let set_cookie = headers.get(header::SET_COOKIE).unwrap().to_str().unwrap();
        (set_cookie.split(';').next().unwrap().to_owned(), body)
    }

    pub async fn me(app: &Router, cookie: &str) -> (StatusCode, Value) {
        let (status, _, body) = send(
            app,
            request(Method::GET, "/api/auth/me", Some(cookie), None),
        )
        .await;
        (status, body)
    }

    /// Sorted permission keys in a session response body.
    pub fn permission_keys(body: &Value) -> Vec<String> {
        body["permissions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_owned())
            .collect()
    }

    pub async fn create_kiosk(pool: &PgPool, name: &str) -> Uuid {
        sqlx::query_scalar("INSERT INTO kiosks (name) VALUES ($1) RETURNING id")
            .bind(name)
            .fetch_one(pool)
            .await
            .unwrap()
    }

    pub async fn kiosk_session_cookie(pool: &PgPool, operator_id: Uuid, kiosk_id: Uuid) -> String {
        let mut tx = pool.begin().await.unwrap();
        let new = session::create(&mut tx, operator_id, SessionKind::Kiosk(kiosk_id))
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let set_cookie = CookieSettings::default().set_cookie(&new.token, new.kind);
        set_cookie
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_owned()
    }

    /// `(failed_login_attempts, lockout_tier, seconds until unlock)`.
    pub async fn lockout_state(pool: &PgPool, id: Uuid) -> (i32, i16, Option<f64>) {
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
    pub async fn expire_lock(pool: &PgPool, id: Uuid) {
        sqlx::query(
            "UPDATE operators SET locked_until = now() - interval '1 second' WHERE id = $1",
        )
        .bind(id)
        .execute(pool)
        .await
        .unwrap();
    }

    /// `(action, actor_operator_id, entity_id, reason, before_state, after_state)`
    /// of every `Audit Log` row, oldest first.
    pub async fn audit_rows(
        pool: &PgPool,
    ) -> Vec<(String, Option<Uuid>, Option<String>, String, Value, Value)> {
        sqlx::query_as(
            "SELECT action, actor_operator_id, entity_id, reason, before_state, after_state
             FROM audit_log ORDER BY occurred_at, id",
        )
        .fetch_all(pool)
        .await
        .unwrap()
    }
}
