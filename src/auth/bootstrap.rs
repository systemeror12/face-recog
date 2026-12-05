//! One-time creation of the first `Admin` `Operator` from the command line
//! (`facerecog admin bootstrap`, NFR-001, FR-1 D3).
//!
//! There are no default credentials and no web setup route. Bootstrap
//! refuses to run once any `Admin` `Operator` exists. A transaction-scoped
//! advisory lock serializes concurrent runs, so two at once cannot both pass
//! the check. The `Operator` row and its `Audit Log` entry commit together.

use std::io::{BufRead, IsTerminal};

use serde_json::json;
use sqlx::PgPool;

use super::password::{self, HashError, Password, PasswordPolicyError};
use super::{OperatorSummary, RolePreset};
use crate::audit::{self, AuditActor, AuditEntry, AuditError};

/// Environment variable that supplies the password for non-interactive runs.
pub const PASSWORD_ENV: &str = "FACERECOG_BOOTSTRAP_PASSWORD";

/// Longest accepted display name.
pub const MAX_DISPLAY_NAME_CHARS: usize = 128;

/// Advisory lock key held while bootstrapping (ASCII "FRBOOTST").
const BOOTSTRAP_LOCK_KEY: i64 = 0x4652_424F_4F54_5354;

/// Input for [`bootstrap_admin`].
#[derive(Debug)]
pub struct BootstrapRequest {
    pub username: String,
    pub display_name: String,
    pub password: Password,
}

/// Why bootstrap refused or failed.
#[derive(Debug, thiserror::Error)]
pub enum BootstrapError {
    #[error("an Admin Operator already exists; bootstrap only runs once")]
    AdminExists,
    #[error("username must be 3 to 64 characters of letters, digits, '.', '_' or '-'")]
    InvalidUsername,
    #[error("display name must be 1 to {MAX_DISPLAY_NAME_CHARS} characters and not blank")]
    InvalidDisplayName,
    #[error("an Operator with that username already exists")]
    UsernameTaken,
    #[error("{0}")]
    WeakPassword(#[from] PasswordPolicyError),
    #[error(transparent)]
    Hash(#[from] HashError),
    #[error("bootstrap audit failed: {0}")]
    Audit(#[from] AuditError),
    #[error("bootstrap database error: {0}")]
    Database(#[from] sqlx::Error),
}

/// Checks a new `Operator` username: 3 to 64 ASCII letters, digits, `.`,
/// `_`, or `-`.
pub fn validate_username(username: &str) -> bool {
    (3..=64).contains(&username.len())
        && username
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// Creates the first `Admin` `Operator`.
pub async fn bootstrap_admin(
    pool: &PgPool,
    request: BootstrapRequest,
) -> Result<OperatorSummary, BootstrapError> {
    let username = request.username.trim();
    let display_name = request.display_name.trim();
    if !validate_username(username) {
        return Err(BootstrapError::InvalidUsername);
    }
    if display_name.is_empty() || display_name.chars().count() > MAX_DISPLAY_NAME_CHARS {
        return Err(BootstrapError::InvalidDisplayName);
    }
    password::validate_password(&request.password, username)?;

    // Fail fast before spending time on Argon2. Rechecked under the lock.
    if admin_exists(pool).await? {
        return Err(BootstrapError::AdminExists);
    }
    let password_hash = password::hash_password_async(request.password).await?;

    let mut tx = pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(BOOTSTRAP_LOCK_KEY)
        .execute(&mut *tx)
        .await?;
    let exists: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM operators WHERE role_preset = 'admin')")
            .fetch_one(&mut *tx)
            .await?;
    if exists {
        return Err(BootstrapError::AdminExists);
    }

    let inserted = sqlx::query_as::<_, (uuid::Uuid,)>(
        "INSERT INTO operators (username, display_name, role_preset, password_hash)
         VALUES ($1, $2, 'admin', $3)
         RETURNING id",
    )
    .bind(username)
    .bind(display_name)
    .bind(&password_hash)
    .fetch_one(&mut *tx)
    .await;
    let (id,) = match inserted {
        Ok(row) => row,
        Err(sqlx::Error::Database(err)) if err.is_unique_violation() => {
            return Err(BootstrapError::UsernameTaken);
        }
        Err(err) => return Err(err.into()),
    };

    audit::append(
        &mut tx,
        &AuditEntry::new(
            AuditActor::Cli,
            "operator.bootstrap_admin",
            "operator",
            "Initial Admin Operator created with facerecog admin bootstrap",
        )
        .entity_id(id.to_string())
        .after(json!({
            "username": username,
            "display_name": display_name,
            "role_preset": RolePreset::Admin.as_db_str(),
        })),
    )
    .await?;
    tx.commit().await?;

    Ok(OperatorSummary {
        id,
        username: username.to_owned(),
        display_name: display_name.to_owned(),
        role_preset: RolePreset::Admin,
        last_login_at: None,
    })
}

async fn admin_exists(pool: &PgPool) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM operators WHERE role_preset = 'admin')")
        .fetch_one(pool)
        .await
}

/// Reads the bootstrap password without echoing it.
///
/// Sources, in order: the [`PASSWORD_ENV`] process environment variable
/// (never `.env`), one line of piped stdin, or a hidden interactive prompt
/// that asks twice.
pub fn read_password() -> std::io::Result<Password> {
    if let Ok(value) = std::env::var(PASSWORD_ENV) {
        return Ok(Password::new(value));
    }

    let stdin = std::io::stdin();
    if !stdin.is_terminal() {
        let mut line = zeroize::Zeroizing::new(String::new());
        stdin.lock().read_line(&mut line)?;
        let trimmed = line.trim_end_matches(['\r', '\n']);
        return Ok(Password::new(trimmed));
    }

    let first = Password::new(rpassword::prompt_password("New Admin password: ")?);
    let second = Password::new(rpassword::prompt_password("Repeat password: ")?);
    if first.expose() != second.expose() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "passwords do not match",
        ));
    }
    Ok(first)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nfr_001_bootstrap_username_rules() {
        assert!(validate_username("admin.ops"));
        assert!(validate_username("j_dela-cruz2"));
        assert!(!validate_username("ab"));
        assert!(!validate_username("has space"));
        assert!(!validate_username(&"a".repeat(65)));
        assert!(!validate_username("ñame"));
    }

    #[test]
    fn nfr_001_bootstrap_request_debug_redacts_password() {
        let request = BootstrapRequest {
            username: "admin.ops".into(),
            display_name: "School Admin".into(),
            password: Password::new("tamarind-orbit-7-lantern"),
        };
        assert!(!format!("{request:?}").contains("tamarind"));
    }
}
