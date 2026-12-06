//! `Admin` settings stored on the `Institution Profile` singleton (FR-001,
//! FR-002, NFR-003, NFR-005, NFR-006).
//!
//! - [`kiosk_settings`]: recognition and anti-spoofing thresholds, stability
//!   lock, cooldown, Guard Undo window, `Kiosk` photo display, day-boundary
//!   rollover, school time zone, and retention windows.
//! - [`compliance`]: the DepEd DO 003 attestation checklist, the
//!   `do003_gate_enforced` toggle, and the reusable Compliance Gate check that
//!   `Kiosk` activation calls.
//! - [`routes`]: the HTTP API.
//!
//! Every mutation takes a non-blank reason, locks the singleton row, and
//! appends an `Audit Log` entry with the before and after values in the same
//! transaction, so a failed audit write rolls the change back.

pub mod compliance;
pub mod kiosk_settings;
pub mod routes;

use serde_json::{Map, Value};

use crate::audit::AuditError;
use crate::error::AppError;

/// `audit_log.entity_type` for settings changes.
pub const AUDIT_ENTITY_TYPE: &str = "institution_profile";
/// `audit_log.entity_id` of the `Institution Profile` singleton.
pub const AUDIT_ENTITY_ID: &str = "1";
/// Longest accepted change reason, in characters.
pub const MAX_REASON_CHARS: usize = 1000;

/// Why a settings change was rejected or failed.
#[derive(Debug, thiserror::Error)]
pub enum SettingsError {
    #[error("settings change reason must not be blank")]
    BlankReason,
    #[error("settings change reason is too long")]
    ReasonTooLong,
    /// A value is out of range or malformed. The message is safe to show.
    #[error("invalid setting: {0}")]
    Invalid(&'static str),
    /// The request would leave every value as it is.
    #[error("no setting changes to save")]
    NoChanges,
    #[error("settings audit failed: {0}")]
    Audit(#[from] AuditError),
    #[error("settings database error: {0}")]
    Database(#[from] sqlx::Error),
}

impl From<SettingsError> for AppError {
    fn from(err: SettingsError) -> Self {
        match err {
            SettingsError::BlankReason => AppError::Validation("A non-empty reason is required."),
            SettingsError::ReasonTooLong => {
                AppError::Validation("Reason must be at most 1000 characters.")
            }
            SettingsError::Invalid(message) => AppError::Validation(message),
            SettingsError::NoChanges => AppError::Validation("No setting changes to save."),
            SettingsError::Audit(err) => AppError::Internal(err.into()),
            SettingsError::Database(err) => AppError::Database(err),
        }
    }
}

/// Rejects a blank or oversized change reason before any SQL runs.
pub fn check_reason(reason: &str) -> Result<(), SettingsError> {
    let trimmed = reason.trim();
    if trimmed.is_empty() {
        Err(SettingsError::BlankReason)
    } else if trimmed.chars().count() > MAX_REASON_CHARS {
        Err(SettingsError::ReasonTooLong)
    } else {
        Ok(())
    }
}

/// Keeps only the top-level keys whose values differ between two JSON
/// objects, so an `Audit Log` entry shows exactly what changed.
pub(crate) fn changed_fields(before: &Value, after: &Value) -> (Value, Value) {
    let empty = Map::new();
    let before = before.as_object().unwrap_or(&empty);
    let after = after.as_object().unwrap_or(&empty);
    let mut old = Map::new();
    let mut new = Map::new();
    for (key, value) in after {
        let previous = before.get(key).unwrap_or(&Value::Null);
        if previous != value {
            old.insert(key.clone(), previous.clone());
            new.insert(key.clone(), value.clone());
        }
    }
    (Value::Object(old), Value::Object(new))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn nfr_005_settings_reason_must_be_present_and_bounded() {
        assert!(check_reason("Tune for morning glare").is_ok());
        for blank in ["", "   ", "\t\n"] {
            assert!(matches!(
                check_reason(blank),
                Err(SettingsError::BlankReason)
            ));
        }
        let long = "x".repeat(MAX_REASON_CHARS + 1);
        assert!(matches!(
            check_reason(&long),
            Err(SettingsError::ReasonTooLong)
        ));
    }

    #[test]
    fn nfr_005_changed_fields_keeps_only_differences() {
        let before = json!({ "a": 1, "b": true, "c": null });
        let after = json!({ "a": 2, "b": true, "c": { "x": 1 } });
        let (old, new) = changed_fields(&before, &after);
        assert_eq!(old, json!({ "a": 1, "c": null }));
        assert_eq!(new, json!({ "a": 2, "c": { "x": 1 } }));
    }
}
