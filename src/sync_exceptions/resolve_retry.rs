//! Resolving an Offline Sync Exception by editing the entry and retrying it
//! (FR-010, NFR-004, NFR-005, FR-3 D4).
//!
//! `POST /api/sync-exceptions/{exception_id}/retry`:
//!
//! ```json
//! {
//!   "edit": { "identifier_value": "2026-00142" },
//!   "note": "optional, at most 1000 characters, without an LRN",
//!   "username": "optional", "password": "or pin, on an Unattended Kiosk", "pin": "6 digits"
//! }
//! ```
//!
//! `edit` holds only the fields to change. The others keep their queued value,
//! so never send back a masked one. Without `edit` the entry is retried as it
//! is, for example after the `Person` was enrolled.
//!
//! - A manual entry takes `identifier_type`, `identifier_value` (also a typed
//!   `STUDENT_NO:2026-00142`), `reason`, and `note`, the note of the `Manual
//!   Check-In` itself.
//! - A walk-in entry takes `given_name`, `middle_name`, `family_name`,
//!   `name_suffix`, `contact_number`, `is_minor`, `sex`, `visit_purpose`,
//!   `visit_host`, and `pass_no`.
//!
//! The captured time and mode cannot be edited (FR-3 D3), and an `LRN` is
//! refused like in a replay. See [`super::resolve`] for the response and
//! refusals. The stored entry is left as it was queued.

use axum::extract::{Path, State};
use axum::routing::post;
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Map, Value};
use uuid::Uuid;

use super::park::holds_stored_lrn;
use super::resolve::{Action, Recording, ResolveError, Resolved, Resolver, optional_note};
use super::{QueuedPayload, RejectionCode};
use crate::app::AppState;
use crate::attendance::manual_lookup::LookupQuery;
use crate::auth::{AuthSession, ReauthRequest};
use crate::error::AppError;

/// Path of the retry endpoint.
pub const RETRY_PATH: &str = "/api/sync-exceptions/{exception_id}/retry";
/// `audit_log.action` for an edited and retried exception.
pub const AUDIT_ACTION: &str = "offline_sync.exception_retried";
/// Message for an edit of a field the entry does not have, or may not change.
pub const FIELD_NOT_EDITABLE_MESSAGE: &str = "This entry has no such field to edit.";
/// Message for an edit with a value of the wrong kind.
pub const INVALID_EDIT_MESSAGE: &str = "An edited field has a value that is not valid.";

/// Retry body. See the module docs for the JSON shape. It has no `Debug`,
/// because the edit is personal data.
#[derive(Clone, Deserialize)]
pub struct RetryRequest {
    #[serde(default)]
    pub edit: Map<String, Value>,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(flatten)]
    pub reauth: ReauthRequest,
}

/// Applies `edit` to `payload`, checks the result like a queued entry, and
/// returns it with the names of the fields that changed.
fn apply_edit(
    payload: &QueuedPayload,
    edit: &Map<String, Value>,
) -> Result<(QueuedPayload, Vec<String>), ResolveError> {
    let before = serde_json::to_value(payload).map_err(|err| AppError::Internal(err.into()))?;
    let mut merged = before.clone();
    for (name, value) in edit {
        match merged.get_mut(name) {
            Some(field) if !matches!(name.as_str(), "kind" | "mode") => *field = value.clone(),
            _ => return Err(AppError::Validation(FIELD_NOT_EDITABLE_MESSAGE).into()),
        }
    }
    // A scanned `PASS_NO:V-014` brings its own type, not the queued one.
    if !edit.contains_key("identifier_type")
        && let Some(value) = edit.get("identifier_value").and_then(Value::as_str)
        && matches!(LookupQuery::parse(value), Ok(LookupQuery::Typed { .. }))
    {
        merged["identifier_type"] = Value::Null;
    }
    let mut edited: QueuedPayload =
        serde_json::from_value(merged).map_err(|_| AppError::Validation(INVALID_EDIT_MESSAGE))?;
    edited.normalize().map_err(ResolveError::Rejected)?;

    let after = serde_json::to_value(&edited).map_err(|err| AppError::Internal(err.into()))?;
    let changed = after
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(name, value)| before.get(name.as_str()) != Some(*value))
        .map(|(name, _)| name.clone())
        .collect();
    Ok((edited, changed))
}

pub(super) fn routes() -> Router<AppState> {
    Router::new().route(RETRY_PATH, post(retry_handler))
}

async fn retry_handler(
    State(state): State<AppState>,
    session: AuthSession,
    Path(exception_id): Path<Uuid>,
    Json(body): Json<RetryRequest>,
) -> Result<Json<Resolved>, ResolveError> {
    let note = optional_note(body.note.as_deref())?;
    let mut resolver = Resolver::begin(&state, &session, exception_id, &body.reauth).await?;
    let (payload, edited_fields) = apply_edit(&resolver.payload()?, &body.edit)?;
    if holds_stored_lrn(resolver.tx(), &payload).await? {
        return Err(ResolveError::Rejected(RejectionCode::LrnNotAllowed));
    }
    let recording = Recording {
        action: Action::Retry,
        person_id: None,
        payload,
        edited_fields,
        note,
    };
    Ok(Json(resolver.record(recording).await?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn manual() -> QueuedPayload {
        serde_json::from_value(json!({
            "kind": "manual_check_in", "mode": "check_in",
            "identifier_type": "STUDENT_NO", "identifier_value": "2026-0O142",
        }))
        .unwrap()
    }

    fn edit(fields: Value) -> Result<(Value, Vec<String>), ResolveError> {
        apply_edit(&manual(), fields.as_object().unwrap())
            .map(|(payload, changed)| (serde_json::to_value(payload).unwrap(), changed))
    }

    #[test]
    fn fr_010_an_edit_changes_only_its_own_fields() {
        let (payload, changed) = edit(json!({ "identifier_value": " 2026-00142 " })).unwrap();
        assert_eq!(payload["identifier_type"], "STUDENT_NO");
        assert_eq!(payload["identifier_value"], "2026-00142");
        assert_eq!(payload["mode"], "check_in");
        assert_eq!(changed, ["identifier_value"]);

        // A typed QR value replaces the queued type.
        let (payload, mut changed) = edit(json!({ "identifier_value": "PASS_NO:V-014" })).unwrap();
        assert_eq!(payload["identifier_type"], "PASS_NO");
        assert_eq!(payload["identifier_value"], "V-014");
        changed.sort_unstable();
        assert_eq!(changed, ["identifier_type", "identifier_value"]);

        assert!(edit(json!({})).unwrap().1.is_empty());
    }

    #[test]
    fn fr_010_captured_time_mode_kind_and_foreign_fields_cannot_be_edited() {
        for name in ["mode", "kind", "queued_at", "pass_no", "client_entry_id"] {
            assert!(
                matches!(
                    edit(json!({ name: "check_out" })),
                    Err(ResolveError::App(AppError::Validation(
                        FIELD_NOT_EDITABLE_MESSAGE
                    )))
                ),
                "{name}"
            );
        }
        for fields in [
            json!({ "identifier_value": 7 }),
            json!({ "identifier_value": null }),
            json!({ "reason": "because" }),
        ] {
            assert!(matches!(
                edit(fields),
                Err(ResolveError::App(AppError::Validation(
                    INVALID_EDIT_MESSAGE
                )))
            ));
        }
    }

    #[test]
    fn nfr_004_an_edit_cannot_bring_in_an_lrn() {
        for fields in [
            json!({ "identifier_type": "LRN", "identifier_value": "000000000142" }),
            json!({ "identifier_value": "LRN:000000000142" }),
            json!({ "note": "LRN 000000000142" }),
        ] {
            assert!(matches!(
                edit(fields),
                Err(ResolveError::Rejected(RejectionCode::LrnNotAllowed))
            ));
        }
        assert!(matches!(
            edit(json!({ "identifier_type": null, "identifier_value": "Ana Santos" })),
            Err(ResolveError::Rejected(RejectionCode::UnsupportedIdentifier))
        ));
    }
}
