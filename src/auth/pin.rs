//! Optional 6-digit `Operator` PIN for re-authentication (NFR-001, NFR-002,
//! FR-1 D2).
//!
//! An `Operator` may set a PIN as a quicker alternative to their password at
//! a `Kiosk`. It is stored only as a salted Argon2id PHC string in
//! `operators.pin_hash`, with the same cost as passwords, and PIN failures
//! share the password lockout counter (see [`super::reauth`]).
//!
//! Setting or clearing a PIN requires the current password, never the old
//! PIN, and appends an `Audit Log` entry in the same transaction. The entry
//! records only whether a PIN exists, never the PIN or its hash.

use serde::Deserialize;
use serde_json::json;
use sqlx::PgPool;
use uuid::Uuid;
use zeroize::Zeroizing;

use super::password::{self, HashError, Password};
use super::reauth::{self, Credential, ReauthError, ReauthTarget};
use crate::audit::{self, AuditActor, AuditEntry, AuditError};
use crate::error::AppError;

/// Number of digits in a PIN.
pub const PIN_DIGITS: usize = 6;

/// A plaintext PIN held only in memory.
///
/// Like [`Password`], `Debug` prints `<redacted>`, there is no `Display`, and
/// the buffer is zeroed on drop. Deserializing does not validate, so a
/// malformed PIN offered for re-authentication counts as a failed attempt
/// instead of a parse error.
#[derive(Clone)]
pub struct Pin(Zeroizing<String>);

impl<'de> Deserialize<'de> for Pin {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(Self::new)
    }
}

impl Pin {
    pub fn new(value: impl Into<String>) -> Self {
        Self(Zeroizing::new(value.into()))
    }

    /// The plaintext. Only pass it to policy checks and Argon2.
    pub fn expose(&self) -> &str {
        &self.0
    }

    fn as_password(&self) -> Password {
        Password::new(self.expose())
    }
}

impl std::fmt::Debug for Pin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Pin(<redacted>)")
    }
}

/// Why a new PIN was rejected. Messages never echo the PIN.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PinPolicyError {
    #[error("PIN must be exactly {PIN_DIGITS} digits")]
    Format,
    #[error("PIN is too easy to guess")]
    Weak,
}

impl PinPolicyError {
    /// Static client message for [`AppError::Validation`].
    pub fn client_message(self) -> &'static str {
        match self {
            Self::Format => "PIN must be exactly 6 digits.",
            Self::Weak => "PIN is too easy to guess. Avoid repeated or sequential digits.",
        }
    }
}

/// Common 6-digit PINs not caught by the repeat and sequence rules.
const COMMON_PINS: &[&str] = &[
    "123123", "121212", "112233", "123321", "102030", "101010", "111222", "000111", "159753",
    "147258", "258369", "696969", "131313", "202020", "212121", "232323", "007007", "100200",
];

/// Exactly [`PIN_DIGITS`] ASCII digits.
pub fn is_well_formed(pin: &Pin) -> bool {
    let raw = pin.expose();
    raw.len() == PIN_DIGITS && raw.bytes().all(|b| b.is_ascii_digit())
}

/// Checks a PIN an `Operator` wants to set.
pub fn validate_pin(pin: &Pin) -> Result<(), PinPolicyError> {
    if !is_well_formed(pin) {
        return Err(PinPolicyError::Format);
    }
    let digits: Vec<i8> = pin.expose().bytes().map(|b| (b - b'0') as i8).collect();
    let mut distinct = digits.clone();
    distinct.sort_unstable();
    distinct.dedup();
    let steps: Vec<i8> = digits
        .windows(2)
        .map(|w| (w[1] - w[0]).rem_euclid(10))
        .collect();
    let sequential = steps.iter().all(|s| *s == 1) || steps.iter().all(|s| *s == 9);
    let repeated_half = digits[..3] == digits[3..];
    if distinct.len() <= 2 || sequential || repeated_half || COMMON_PINS.contains(&pin.expose()) {
        return Err(PinPolicyError::Weak);
    }
    Ok(())
}

/// Hashes `pin` to an Argon2id PHC string with a fresh random salt, on the
/// blocking thread pool.
pub async fn hash_pin_async(pin: Pin) -> Result<String, HashError> {
    password::hash_password_async(pin.as_password()).await
}

/// Verifies `pin` against a stored PHC string, on the blocking thread pool.
/// Malformed hashes fail closed.
pub async fn verify_pin_async(pin: Pin, phc: String) -> Result<bool, HashError> {
    password::verify_password_async(pin.as_password(), phc).await
}

/// Spends one Argon2id verification against a throwaway hash.
pub async fn dummy_verify_pin(pin: Pin) -> Result<(), HashError> {
    password::dummy_verify(pin.as_password()).await
}

/// Errors from [`set_pin`] and [`clear_pin`].
#[derive(Debug, thiserror::Error)]
pub enum PinChangeError {
    #[error("PIN rejected: {0}")]
    Policy(#[from] PinPolicyError),
    #[error("password re-authentication failed: {0}")]
    Reauth(#[from] ReauthError),
    #[error("PIN hashing failed: {0}")]
    Hash(#[from] HashError),
    #[error("PIN audit failed: {0}")]
    Audit(#[from] AuditError),
    #[error("PIN database error: {0}")]
    Database(#[from] sqlx::Error),
}

impl From<PinChangeError> for AppError {
    fn from(err: PinChangeError) -> Self {
        match err {
            PinChangeError::Policy(err) => AppError::Validation(err.client_message()),
            PinChangeError::Reauth(err) => err.into(),
            PinChangeError::Hash(err) => AppError::Internal(err.into()),
            PinChangeError::Audit(err) => AppError::Internal(err.into()),
            PinChangeError::Database(err) => AppError::Database(err),
        }
    }
}

/// Sets or replaces the PIN of `operator_id`, after re-authenticating with
/// their current `password`. A wrong password counts toward lockout.
pub async fn set_pin(
    pool: &PgPool,
    operator_id: Uuid,
    current_password: Password,
    new_pin: Pin,
) -> Result<(), PinChangeError> {
    validate_pin(&new_pin)?;
    reauth::reauthenticate(
        pool,
        ReauthTarget::Operator(operator_id),
        Credential::Password(current_password),
    )
    .await?;
    let hash = hash_pin_async(new_pin).await?;
    store(pool, operator_id, Some(hash)).await?;
    Ok(())
}

/// Removes the PIN of `operator_id`, after re-authenticating with their
/// current `password`. Returns whether a PIN was removed.
pub async fn clear_pin(
    pool: &PgPool,
    operator_id: Uuid,
    current_password: Password,
) -> Result<bool, PinChangeError> {
    reauth::reauthenticate(
        pool,
        ReauthTarget::Operator(operator_id),
        Credential::Password(current_password),
    )
    .await?;
    store(pool, operator_id, None).await
}

/// Writes `pin_hash` and its `Audit Log` entry in one transaction. Returns
/// whether anything changed; clearing an absent PIN is not audited.
async fn store(
    pool: &PgPool,
    operator_id: Uuid,
    pin_hash: Option<String>,
) -> Result<bool, PinChangeError> {
    let mut tx = pool.begin().await?;
    let had_pin: Option<bool> = sqlx::query_scalar(
        "SELECT pin_hash IS NOT NULL FROM operators WHERE id = $1 AND is_active FOR UPDATE",
    )
    .bind(operator_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(had_pin) = had_pin else {
        // Deactivated or removed since re-authentication.
        return Err(ReauthError::InvalidCredentials.into());
    };
    let setting = pin_hash.is_some();
    if !had_pin && !setting {
        return Ok(false);
    }

    sqlx::query("UPDATE operators SET pin_hash = $2 WHERE id = $1")
        .bind(operator_id)
        .bind(pin_hash)
        .execute(&mut *tx)
        .await?;
    let (action, reason) = match (had_pin, setting) {
        (false, true) => (
            "operator.pin_set",
            "Operator set their re-authentication PIN",
        ),
        (true, true) => (
            "operator.pin_change",
            "Operator changed their re-authentication PIN",
        ),
        _ => (
            "operator.pin_clear",
            "Operator cleared their re-authentication PIN",
        ),
    };
    audit::append(
        &mut tx,
        &AuditEntry::new(
            AuditActor::Operator(operator_id),
            action,
            "operator",
            reason,
        )
        .entity_id(operator_id.to_string())
        .before(json!({ "has_pin": had_pin }))
        .after(json!({ "has_pin": setting })),
    )
    .await?;
    tx.commit().await?;

    tracing::info!(%operator_id, action, "operator PIN updated");
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(value: &str) -> Result<(), PinPolicyError> {
        validate_pin(&Pin::new(value))
    }

    #[test]
    fn nfr_001_pin_must_be_six_ascii_digits() {
        assert_eq!(check("480317"), Ok(()));
        assert_eq!(check("905172"), Ok(()));
        for malformed in ["48031", "4803171", "48031a", " 480317", "４８０３１７", ""] {
            assert_eq!(
                check(malformed),
                Err(PinPolicyError::Format),
                "{malformed:?}"
            );
        }
    }

    #[test]
    fn nfr_001_pin_rejects_repeated_sequential_and_common_values() {
        for weak in [
            "000000", "111111", "121212", "112211", "123456", "654321", "890123", "210987",
            "123123", "480480", "159753",
        ] {
            assert_eq!(check(weak), Err(PinPolicyError::Weak), "{weak}");
        }
    }

    #[test]
    fn nfr_001_pin_debug_and_errors_never_show_the_pin() {
        let pin = Pin::new("480317");
        assert!(!format!("{pin:?}").contains("480317"));
        assert!(!PinPolicyError::Weak.to_string().contains("480317"));
    }

    #[tokio::test]
    async fn nfr_001_pin_hashes_are_salted_argon2id_and_verify() {
        let first = hash_pin_async(Pin::new("480317")).await.unwrap();
        let second = hash_pin_async(Pin::new("480317")).await.unwrap();
        assert!(first.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"));
        assert_ne!(first, second);
        assert!(!first.contains("480317"));
        assert!(
            verify_pin_async(Pin::new("480317"), first.clone())
                .await
                .unwrap()
        );
        assert!(!verify_pin_async(Pin::new("480318"), first).await.unwrap());
        assert!(
            !verify_pin_async(Pin::new("480317"), "junk".into())
                .await
                .unwrap()
        );
    }
}
