//! `Operator` authentication and authorization (NFR-001, NFR-002, FR-1 D2,
//! FR-1 D3).
//!
//! - [`password`]: password policy, redacted [`Password`] values, Argon2id.
//! - [`bootstrap`]: one-time `facerecog admin bootstrap` for the first `Admin`.
//! - [`login`]: password sign-in with timing-safe unknown-username handling.
//! - [`lockout`]: atomic server-side progressive lockout and `Admin` unlock.
//! - [`operators`]: the `Admin` list of `Operators` with lockout state.
//! - [`session`]: PostgreSQL-backed cookie sessions and request extractors.
//! - [`rbac`]: role presets, per-`Operator` toggles, and the [`Require`]
//!   permission extractor (NFR-002).
//! - [`pin`]: optional 6-digit Argon2id re-authentication PIN (FR-1 D2).
//! - [`reauth`]: password or PIN re-authentication sharing the lockout
//!   counter (NFR-002, FR-1 D2).
//! - [`routes`]: `/api/auth/*`, `/api/admin/operators`, and
//!   `/api/admin/operators/{id}/*`.

pub mod bootstrap;
pub mod lockout;
pub mod login;
pub mod operators;
pub mod password;
pub mod pin;
pub mod rbac;
pub mod reauth;
pub mod routes;
pub mod session;

use chrono::{DateTime, Utc};
use serde::Serialize;
use uuid::Uuid;

pub use password::Password;
pub use pin::Pin;
pub use rbac::{Permission, PermissionOverrides, PermissionSet, Require, perm};
pub use reauth::{Credential, ReauthRequest, ReauthTarget, Reauthenticated};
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
