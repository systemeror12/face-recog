//! `Operator` password sign-in (NFR-001).
//!
//! The Argon2id check runs outside any transaction, so slow hashing never
//! holds a row lock or a pooled connection. Lockout bookkeeping then happens
//! in single atomic statements (see [`super::lockout`]), and a successful
//! sign-in resets the counters and creates the session in one transaction,
//! conditional on the `Operator` still being active and unlocked.

use chrono::{DateTime, Utc};
use sqlx::PgPool;
use uuid::Uuid;

use super::lockout::{self, FailureOutcome};
use super::password::{self, HashError, MAX_PASSWORD_CHARS, Password};
use super::rbac::{self, PermissionOverrides, PermissionSet};
use super::session::{self, NewSession, SessionError, SessionKind};
use super::{OperatorSummary, RolePreset};

/// Longest username the schema accepts (`operators_username_length`).
pub const MAX_USERNAME_CHARS: usize = 64;

/// A successful sign-in.
#[derive(Debug)]
pub struct LoginSuccess {
    pub operator: OperatorSummary,
    pub session: NewSession,
    /// Permissions of the new dashboard session (preset plus toggles).
    pub permissions: PermissionSet,
    /// Whether the `Operator` has set a re-authentication PIN.
    pub has_pin: bool,
}

/// Why a sign-in failed.
#[derive(Debug, thiserror::Error)]
pub enum LoginError {
    /// Unknown username, wrong password, or inactive `Operator`. Callers must
    /// not tell these apart.
    #[error("invalid credentials")]
    InvalidCredentials,
    #[error("operator is locked out")]
    LockedOut { retry_after_secs: u64 },
    #[error("sign-in database error: {0}")]
    Database(#[from] sqlx::Error),
    #[error("sign-in hashing error: {0}")]
    Hash(#[from] HashError),
    #[error("sign-in session error: {0}")]
    Session(#[from] SessionError),
}

#[derive(sqlx::FromRow)]
struct Candidate {
    id: Uuid,
    password_hash: String,
    is_active: bool,
    lock_remaining: Option<i64>,
}

#[derive(sqlx::FromRow)]
struct SignedIn {
    id: Uuid,
    username: String,
    display_name: String,
    role_preset: String,
    last_login_at: Option<DateTime<Utc>>,
    permissions: serde_json::Value,
    has_pin: bool,
}

/// Signs `username` in with `password` and opens a dashboard session.
pub async fn login(
    pool: &PgPool,
    username: &str,
    password: Password,
) -> Result<LoginSuccess, LoginError> {
    let username = username.trim();
    if password.expose().chars().count() > MAX_PASSWORD_CHARS {
        // Never feed an oversized value to Argon2.
        return Err(LoginError::InvalidCredentials);
    }
    if username.is_empty() || username.chars().count() > MAX_USERNAME_CHARS {
        password::dummy_verify(password).await?;
        return Err(LoginError::InvalidCredentials);
    }

    let candidate: Option<Candidate> = sqlx::query_as(
        "SELECT id, password_hash, is_active,
                CASE WHEN locked_until > now()
                     THEN GREATEST(1, ceil(EXTRACT(EPOCH FROM locked_until - now())))::bigint
                END AS lock_remaining
         FROM operators WHERE lower(username) = lower($1)",
    )
    .bind(username)
    .fetch_optional(pool)
    .await?;

    let Some(candidate) = candidate else {
        password::dummy_verify(password).await?;
        return Err(LoginError::InvalidCredentials);
    };
    if let Some(secs) = candidate.lock_remaining {
        return Err(LoginError::LockedOut {
            retry_after_secs: secs.unsigned_abs(),
        });
    }

    let verified = password::verify_password_async(password, candidate.password_hash).await?;
    if !candidate.is_active {
        return Err(LoginError::InvalidCredentials);
    }

    if !verified {
        let mut conn = pool.acquire().await?;
        return Err(
            match lockout::record_failure(&mut conn, candidate.id).await? {
                FailureOutcome::Locked { retry_after_secs } => {
                    LoginError::LockedOut { retry_after_secs }
                }
                FailureOutcome::Counted { .. } | FailureOutcome::Missing => {
                    LoginError::InvalidCredentials
                }
            },
        );
    }

    let mut tx = pool.begin().await?;
    let signed_in: Option<SignedIn> = sqlx::query_as(
        "UPDATE operators
         SET failed_login_attempts = 0, lockout_tier = 0, locked_until = NULL,
             last_login_at = now()
         WHERE id = $1 AND is_active
           AND (locked_until IS NULL OR locked_until <= now())
         RETURNING id, username, display_name, role_preset, last_login_at,
                   permissions, pin_hash IS NOT NULL AS has_pin",
    )
    .bind(candidate.id)
    .fetch_optional(&mut *tx)
    .await?;

    let Some(signed_in) = signed_in else {
        // Locked or deactivated by a concurrent request since the read.
        tx.rollback().await?;
        let mut conn = pool.acquire().await?;
        return Err(
            match lockout::lock_remaining(&mut conn, candidate.id).await? {
                Some(retry_after_secs) => LoginError::LockedOut { retry_after_secs },
                None => LoginError::InvalidCredentials,
            },
        );
    };
    let Some(role_preset) = RolePreset::from_db(&signed_in.role_preset) else {
        tracing::error!(operator_id = %signed_in.id, "operator has an unknown role preset");
        return Err(LoginError::InvalidCredentials);
    };

    let session = session::create(&mut tx, signed_in.id, SessionKind::Dashboard).await?;
    let permissions = rbac::for_session(
        rbac::resolve(
            role_preset,
            &PermissionOverrides::from_stored(&signed_in.permissions),
        ),
        session.kind,
    );
    tx.commit().await?;

    tracing::info!(operator_id = %signed_in.id, "operator signed in");
    Ok(LoginSuccess {
        operator: OperatorSummary {
            id: signed_in.id,
            username: signed_in.username,
            display_name: signed_in.display_name,
            role_preset,
            last_login_at: signed_in.last_login_at,
        },
        session,
        permissions,
        has_pin: signed_in.has_pin,
    })
}
