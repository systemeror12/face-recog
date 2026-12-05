//! `Operator` authentication (NFR-001, FR-1 D3).
//!
//! - [`password`]: password policy, redacted [`Password`] values, Argon2id.
//! - [`bootstrap`]: one-time `facerecog admin bootstrap` for the first `Admin`.
//! - [`login`]: password sign-in with timing-safe unknown-username handling.
//! - [`lockout`]: atomic server-side progressive lockout and `Admin` unlock.
//! - [`session`]: PostgreSQL-backed cookie sessions and request extractors.
//! - [`routes`]: `/api/auth/*` and `/api/admin/operators/{id}/unlock`.

pub mod bootstrap;
pub mod lockout;
pub mod login;
pub mod password;
pub mod routes;
pub mod session;

use chrono::{DateTime, Utc};
use serde::Serialize;
use uuid::Uuid;

pub use password::Password;
pub use session::{AdminSession, AuthSession, CookieSettings, SessionKind};

/// `Operator` role presets (`operators.role_preset`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RolePreset {
    Admin,
    Registrar,
    Guard,
}

impl RolePreset {
    pub fn as_db_str(self) -> &'static str {
        match self {
            Self::Admin => "admin",
            Self::Registrar => "registrar",
            Self::Guard => "guard",
        }
    }

    pub fn from_db(value: &str) -> Option<Self> {
        match value {
            "admin" => Some(Self::Admin),
            "registrar" => Some(Self::Registrar),
            "guard" => Some(Self::Guard),
            _ => None,
        }
    }
}

/// Public view of an `Operator`. Never carries password or PIN hashes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OperatorSummary {
    pub id: Uuid,
    pub username: String,
    pub display_name: String,
    pub role_preset: RolePreset,
    pub last_login_at: Option<DateTime<Utc>>,
}
