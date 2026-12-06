//! `Operator` re-authentication with a password or PIN (NFR-001, NFR-002,
//! FR-1 D2).
//!
//! Re-authentication confirms that an `Operator` is present before a guarded
//! action, such as exiting `Kiosk` fullscreen, switching `Kiosk` mode,
//! unlocking the Guard rail of an `Unattended` `Kiosk`, or changing their own
//! PIN. It never creates a session. Callers embed the credential in the
//! action's own request (see [`ReauthRequest`]), call [`reauthenticate`], check
//! the returned permissions, and record the action.
//!
//! Password and PIN failures count toward the same server-side lockout as
//! sign-in ([`super::lockout`]): five consecutive failures of any mix lock the
//! `Operator` out on the `30s -> 2m -> 5m -> 15m` schedule, and attempts while
//! locked are refused without being checked. A success resets the counter,
//! like a successful sign-in.
//!
//! As in [`super::login`], Argon2id runs outside any transaction, and the
//! counter changes are single atomic statements.

use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use uuid::Uuid;

use super::RolePreset;
use super::lockout::{self, FailureOutcome};
use super::password::{self, HashError, MAX_PASSWORD_CHARS, Password};
use super::pin::{self, Pin};
use super::rbac::{self, Permission, PermissionOverrides, PermissionSet};
use crate::error::AppError;

/// A secret offered for re-authentication. `Debug` never shows it.
#[derive(Debug, Clone)]
pub enum Credential {
    Password(Password),
    /// The `Operator`'s optional 6-digit PIN.
    Pin(Pin),
}

impl Credential {
    pub fn method(&self) -> ReauthMethod {
        match self {
            Self::Password(_) => ReauthMethod::Password,
            Self::Pin(_) => ReauthMethod::Pin,
        }
    }
}

/// How an `Operator` re-authenticated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReauthMethod {
    Password,
    Pin,
}

/// Which `Operator` is re-authenticating.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReauthTarget<'a> {
    /// A known `Operator`, usually the session's own.
    Operator(Uuid),
    /// Whoever owns this username, for example a different `Guard` stepping
    /// up to an `Unattended` `Kiosk`. Matched case-insensitively.
    Username(&'a str),
}

/// Re-authentication fields to embed in a guarded action's JSON body.
///
/// Exactly one of `password` or `pin` must be present. `username` is
/// optional: without it, the caller decides who re-authenticates (usually the
/// session's `Operator`). `Debug` never shows the secret.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ReauthRequest {
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub password: Option<Password>,
    #[serde(default)]
    pub pin: Option<Pin>,
}

impl ReauthRequest {
    /// The single credential offered. HTTP 422 when none or both are given.
    pub fn credential(&self) -> Result<Credential, AppError> {
        match (&self.password, &self.pin) {
            (Some(password), None) => Ok(Credential::Password(password.clone())),
            (None, Some(pin)) => Ok(Credential::Pin(pin.clone())),
            _ => Err(AppError::Validation(
                "Provide exactly one of password or pin.",
            )),
        }
    }

    /// `username` when given, else `fallback` (for example the session's
    /// `Operator`).
    pub fn target(&self, fallback: Uuid) -> ReauthTarget<'_> {
        match self.username.as_deref().map(str::trim) {
            Some(username) if !username.is_empty() => ReauthTarget::Username(username),
            _ => ReauthTarget::Operator(fallback),
        }
    }
}

/// A successful re-authentication.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reauthenticated {
    pub operator_id: Uuid,
    pub username: String,
    pub role_preset: RolePreset,
    /// The `Operator`'s resolved permissions (preset plus toggles). Narrow
    /// them with [`rbac::for_session`] when acting inside a `Kiosk` session.
    pub permissions: PermissionSet,
    pub method: ReauthMethod,
}

impl Reauthenticated {
    /// HTTP 403 unless the re-authenticated `Operator` holds `permission`.
    pub fn require(&self, permission: Permission) -> Result<(), AppError> {
        if self.permissions.contains(permission) {
            Ok(())
        } else {
            tracing::info!(
                operator_id = %self.operator_id,
                permission = permission.key(),
                "re-authenticated operator lacks permission"
            );
            Err(AppError::Forbidden)
        }
    }
}

/// Why re-authentication failed.
#[derive(Debug, thiserror::Error)]
pub enum ReauthError {
    /// Unknown `Operator`, wrong or malformed secret, no PIN set, or inactive
    /// `Operator`. Callers must not tell these apart.
    #[error("re-authentication failed")]
    InvalidCredentials,
    #[error("operator is locked out")]
    LockedOut { retry_after_secs: u64 },
    #[error("re-authentication database error: {0}")]
    Database(#[from] sqlx::Error),
    #[error("re-authentication hashing error: {0}")]
    Hash(#[from] HashError),
}

impl From<ReauthError> for AppError {
    fn from(err: ReauthError) -> Self {
        match err {
            ReauthError::InvalidCredentials => AppError::ReauthFailed,
            ReauthError::LockedOut { retry_after_secs } => AppError::LockedOut { retry_after_secs },
            ReauthError::Database(err) => AppError::Database(err),
            ReauthError::Hash(err) => AppError::Internal(err.into()),
        }
    }
}

#[derive(sqlx::FromRow)]
struct Candidate {
    id: Uuid,
    password_hash: String,
    pin_hash: Option<String>,
    is_active: bool,
    lock_remaining: Option<i64>,
}

#[derive(sqlx::FromRow)]
struct Confirmed {
    username: String,
    role_preset: String,
    permissions: serde_json::Value,
}

/// Verifies `credential` for `target` and resets the shared lockout counter
/// on success. Every wrong, malformed, or unusable secret for an existing
/// `Operator` counts as one failed attempt.
pub async fn reauthenticate(
    pool: &PgPool,
    target: ReauthTarget<'_>,
    credential: Credential,
) -> Result<Reauthenticated, ReauthError> {
    let (by_id, by_username) = match target {
        ReauthTarget::Operator(id) => (Some(id), None),
        ReauthTarget::Username(name) => {
            let name = name.trim();
            if name.is_empty() || name.chars().count() > super::login::MAX_USERNAME_CHARS {
                burn_time(credential).await?;
                return Err(ReauthError::InvalidCredentials);
            }
            (None, Some(name))
        }
    };

    let candidate: Option<Candidate> = sqlx::query_as(
        "SELECT id, password_hash, pin_hash, is_active,
                CASE WHEN locked_until > now()
                     THEN GREATEST(1, ceil(EXTRACT(EPOCH FROM locked_until - now())))::bigint
                END AS lock_remaining
         FROM operators
         WHERE ($1::uuid IS NOT NULL AND id = $1)
            OR ($2::text IS NOT NULL AND lower(username) = lower($2))",
    )
    .bind(by_id)
    .bind(by_username)
    .fetch_optional(pool)
    .await?;

    let Some(candidate) = candidate else {
        burn_time(credential).await?;
        return Err(ReauthError::InvalidCredentials);
    };
    if let Some(secs) = candidate.lock_remaining {
        return Err(ReauthError::LockedOut {
            retry_after_secs: secs.unsigned_abs(),
        });
    }

    let method = credential.method();
    let verified = match credential {
        Credential::Password(password) => {
            if password.expose().chars().count() > MAX_PASSWORD_CHARS {
                // Never feed an oversized value to Argon2. It cannot match.
                false
            } else {
                password::verify_password_async(password, candidate.password_hash).await?
            }
        }
        Credential::Pin(pin) => match candidate.pin_hash {
            Some(hash) if pin::is_well_formed(&pin) => pin::verify_pin_async(pin, hash).await?,
            // No PIN set: spend the same time as a real check, then fail.
            None if pin::is_well_formed(&pin) => {
                pin::dummy_verify_pin(pin).await?;
                false
            }
            _ => false,
        },
    };
    if !candidate.is_active {
        return Err(ReauthError::InvalidCredentials);
    }

    if !verified {
        let mut conn = pool.acquire().await?;
        return Err(
            match lockout::record_failure(&mut conn, candidate.id).await? {
                FailureOutcome::Locked { retry_after_secs } => {
                    ReauthError::LockedOut { retry_after_secs }
                }
                FailureOutcome::Counted { failed_attempts } => {
                    tracing::info!(
                        operator_id = %candidate.id,
                        ?method,
                        failed_attempts,
                        "operator re-authentication failed"
                    );
                    ReauthError::InvalidCredentials
                }
                FailureOutcome::Missing => ReauthError::InvalidCredentials,
            },
        );
    }

    let confirmed: Option<Confirmed> = sqlx::query_as(
        "UPDATE operators
         SET failed_login_attempts = 0, lockout_tier = 0, locked_until = NULL
         WHERE id = $1 AND is_active
           AND (locked_until IS NULL OR locked_until <= now())
         RETURNING username, role_preset, permissions",
    )
    .bind(candidate.id)
    .fetch_optional(pool)
    .await?;

    let Some(confirmed) = confirmed else {
        // Locked or deactivated by a concurrent request since the read.
        let mut conn = pool.acquire().await?;
        return Err(
            match lockout::lock_remaining(&mut conn, candidate.id).await? {
                Some(retry_after_secs) => ReauthError::LockedOut { retry_after_secs },
                None => ReauthError::InvalidCredentials,
            },
        );
    };
    let Some(role_preset) = RolePreset::from_db(&confirmed.role_preset) else {
        tracing::error!(operator_id = %candidate.id, "operator has an unknown role preset");
        return Err(ReauthError::InvalidCredentials);
    };

    tracing::info!(operator_id = %candidate.id, ?method, "operator re-authenticated");
    Ok(Reauthenticated {
        operator_id: candidate.id,
        username: confirmed.username,
        role_preset,
        permissions: rbac::resolve(
            role_preset,
            &PermissionOverrides::from_stored(&confirmed.permissions),
        ),
        method,
    })
}

/// Spends one Argon2id verification so an unknown `Operator` costs the same
/// time as a known one.
async fn burn_time(credential: Credential) -> Result<(), HashError> {
    match credential {
        Credential::Password(password) => password::dummy_verify(password).await,
        Credential::Pin(pin) => pin::dummy_verify_pin(pin).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(json: &str) -> ReauthRequest {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn nfr_002_reauth_request_takes_exactly_one_credential() {
        let by_password = request(r#"{"password": "tamarind-orbit-7-lantern"}"#);
        assert!(matches!(
            by_password.credential(),
            Ok(Credential::Password(_))
        ));
        let by_pin = request(r#"{"username": "guard.two", "pin": "480317"}"#);
        assert!(matches!(by_pin.credential(), Ok(Credential::Pin(_))));
        assert_eq!(
            by_pin.target(Uuid::nil()),
            ReauthTarget::Username("guard.two")
        );
        assert_eq!(
            by_password.target(Uuid::nil()),
            ReauthTarget::Operator(Uuid::nil())
        );

        for invalid in [
            "{}",
            r#"{"password": "tamarind-orbit-7-lantern", "pin": "480317"}"#,
        ] {
            assert!(matches!(
                request(invalid).credential(),
                Err(AppError::Validation(_))
            ));
        }
    }

    #[test]
    fn nfr_001_reauth_request_debug_never_shows_secrets() {
        let body = request(r#"{"password": "tamarind-orbit-7-lantern", "pin": "480317"}"#);
        let debug = format!("{body:?}");
        assert!(!debug.contains("tamarind"));
        assert!(!debug.contains("480317"));
        let debug = format!("{:?}", Credential::Pin(Pin::new("480317")));
        assert!(!debug.contains("480317"));
    }
}
