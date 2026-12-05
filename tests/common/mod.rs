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
