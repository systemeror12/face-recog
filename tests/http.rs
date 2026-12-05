//! HTTP tests for the health probes and SPA static serving.

mod common;

use std::path::Path;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use common::TestDb;
use facerecog::{AppState, router};
use http_body_util::BodyExt;
use sqlx::postgres::PgPoolOptions;
use tower::ServiceExt;

async fn get(app: &Router, uri: &str) -> (StatusCode, Option<String>, String) {
    let response = app
        .clone()
        .oneshot(Request::get(uri).body(Body::empty()).unwrap())
        .await
        .unwrap();
    let status = response.status();
    let content_type = response
        .headers()
        .get(header::CONTENT_TYPE)
        .map(|value| value.to_str().unwrap().to_owned());
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    (
        status,
        content_type,
        String::from_utf8(bytes.to_vec()).unwrap(),
    )
}

/// A pool that never reaches a server, for tests that skip the database.
fn unreachable_pool() -> sqlx::PgPool {
    PgPoolOptions::new()
        .acquire_timeout(Duration::from_millis(500))
        .connect_lazy("postgres://facerecog@127.0.0.1:1/unreachable")
        .unwrap()
}

fn write_spa(dir: &Path) {
    std::fs::create_dir_all(dir.join("assets")).unwrap();
    std::fs::write(
        dir.join("index.html"),
        "<!doctype html><title>FaceRecog</title><div id=\"root\"></div>",
    )
    .unwrap();
    std::fs::write(dir.join("assets/app.js"), "console.log('facerecog');").unwrap();
}

#[tokio::test]
async fn nfr_007_health_and_healthz_report_ok_with_database() {
    let db = TestDb::migrated().await;
    let dist = tempfile::tempdir().unwrap();
    let app = router(AppState::new(db.pool.clone()), dist.path());

    for uri in ["/health", "/healthz"] {
        let (status, content_type, body) = get(&app, uri).await;
        assert_eq!(status, StatusCode::OK, "{uri}");
        assert_eq!(content_type.as_deref(), Some("application/json"));
        let json: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(json["status"], "ok");
        assert_eq!(json["database"], "ok");
        assert_eq!(json["version"], env!("CARGO_PKG_VERSION"));
    }

    db.cleanup().await;
}

#[tokio::test]
async fn nfr_007_health_reports_unavailable_without_database() {
    let dist = tempfile::tempdir().unwrap();
    let app = router(AppState::new(unreachable_pool()), dist.path());

    let (status, _, body) = get(&app, "/health").await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    let json: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(json["status"], "degraded");
    assert_eq!(json["database"], "unavailable");
}

#[tokio::test]
async fn nfr_007_serves_built_spa_assets_and_client_routes() {
    let dist = tempfile::tempdir().unwrap();
    write_spa(dist.path());
    let app = router(AppState::new(unreachable_pool()), dist.path());

    let (status, content_type, body) = get(&app, "/").await;
    assert_eq!(status, StatusCode::OK);
    assert!(content_type.unwrap().starts_with("text/html"));
    assert!(body.contains("<div id=\"root\">"));

    let (status, content_type, body) = get(&app, "/assets/app.js").await;
    assert_eq!(status, StatusCode::OK);
    assert!(content_type.unwrap().contains("javascript"));
    assert!(body.contains("facerecog"));

    // Client-side routes fall back to index.html so the SPA router handles them.
    let (status, _, body) = get(&app, "/kiosks/front-gate").await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains("<div id=\"root\">"));
}

#[tokio::test]
async fn nfr_007_unknown_api_paths_return_json_404_not_the_spa() {
    let dist = tempfile::tempdir().unwrap();
    write_spa(dist.path());
    let app = router(AppState::new(unreachable_pool()), dist.path());

    for uri in ["/api", "/api/does-not-exist"] {
        let (status, content_type, body) = get(&app, uri).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{uri}");
        assert_eq!(content_type.as_deref(), Some("application/json"));
        let json: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(json["error"], "not_found");
    }
}
