//! FaceRecog: self-hosted campus attendance monitoring.
//!
//! A single `axum` + `sqlx` monolith backed by PostgreSQL + `pgvector` that
//! serves the built React SPA (ADR 0001, ADR 0002).

pub mod app;
pub mod attendance;
pub mod audit;
pub mod auth;
pub mod config;
pub mod consent;
pub mod db;
pub mod error;
pub mod kiosks;
pub mod realtime;
pub mod recognition;
pub mod scan_events;
pub mod scheduler;
pub mod settings;
pub mod sync_exceptions;
pub mod visitors;

pub use app::{AppState, router};
pub use config::Config;
pub use error::{AppError, AppResult};
