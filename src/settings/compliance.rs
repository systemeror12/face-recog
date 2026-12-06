//! DepEd DO 003 attestation checklist and Compliance Gate (FR-001, FR-002,
//! NFR-005, FR-1 D1).
//!
//! The `Institution Profile` holds four `Admin`-attested items in
//! `do003_checklist`, each with an attestation date and a reference (no
//! document upload), plus the `do003_gate_enforced` toggle. The toggle stays
//! off by default because CHED and mixed deployments may not need the gate.
//!
//! `Kiosk` activation calls [`check_gate`] (or [`gate_status`] when it needs
//! the details) inside its own transaction. When the gate is enforced and an
//! item is incomplete, [`check_gate`] returns [`AppError::ComplianceGate`],
//! which answers HTTP 409 with the incomplete items and [`CHECKLIST_PATH`].
//!
//! Stored layout of `do003_checklist`:
//!
//! ```json
//! { "pia_completed": { "date": "2026-11-30", "reference": "PIA-2026-01",
//!                      "attested_by_operator_id": "<uuid>",
//!                      "attested_at": "2026-12-01T02:00:00Z" } }
//! ```
//!
//! A missing or malformed item counts as incomplete.

use std::collections::BTreeMap;

use chrono::{DateTime, NaiveDate, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use super::{AUDIT_ENTITY_ID, AUDIT_ENTITY_TYPE, SettingsError, changed_fields, check_reason};
use crate::audit::{self, AuditActor, AuditEntry};
use crate::error::AppError;

/// API path of the checklist that a blocked activation links to.
pub const CHECKLIST_PATH: &str = "/api/settings/compliance/do003";
/// `error` code of a blocked activation.
pub const GATE_BLOCKED_ERROR: &str = "compliance_gate_blocked";
/// `message` of a blocked activation.
pub const GATE_BLOCKED_MESSAGE: &str =
    "Complete the DepEd DO 003 checklist before activating a Kiosk.";
/// Longest accepted attestation reference, in characters.
pub const MAX_REFERENCE_CHARS: usize = 200;

/// One DepEd DO 003 checklist item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ComplianceItem {
    /// Privacy Impact Assessment completed.
    PiaCompleted,
    /// Face recognition use logged in the DepEd AI Registry.
    AiRegistryLogged,
    /// RA 10173 privacy notice and non-biometric opt-out active.
    PrivacyNoticeOptOutActive,
    /// Human oversight of recognition decisions attested.
    HumanOversightAttested,
}

impl ComplianceItem {
    /// Every item, in checklist order.
    pub const ALL: [ComplianceItem; 4] = [
        Self::PiaCompleted,
        Self::AiRegistryLogged,
        Self::PrivacyNoticeOptOutActive,
        Self::HumanOversightAttested,
    ];

    /// Stable key stored in `do003_checklist` and sent over the API.
    pub const fn key(self) -> &'static str {
        match self {
            Self::PiaCompleted => "pia_completed",
            Self::AiRegistryLogged => "ai_registry_logged",
            Self::PrivacyNoticeOptOutActive => "privacy_notice_opt_out_active",
            Self::HumanOversightAttested => "human_oversight_attested",
        }
    }

    /// Short label shown next to the item.
    pub const fn label(self) -> &'static str {
        match self {
            Self::PiaCompleted => "Privacy Impact Assessment completed",
            Self::AiRegistryLogged => "DepEd AI Registry logged",
            Self::PrivacyNoticeOptOutActive => {
                "RA 10173 privacy notice and non-biometric opt-out active"
            }
            Self::HumanOversightAttested => "Human oversight attested",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|item| item.key() == key)
    }
}

/// An `Admin`'s attestation of one checklist item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attestation {
    /// Date the item was completed, as attested.
    pub date: NaiveDate,
    /// Reference such as a memo or registry number. Never blank.
    pub reference: String,
    pub attested_by_operator_id: Uuid,
    pub attested_at: DateTime<Utc>,
}

/// The four checklist items. A missing item is incomplete.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ComplianceChecklist(BTreeMap<ComplianceItem, Attestation>);

impl ComplianceChecklist {
    /// Reads the stored checklist. Unknown keys, malformed items, and blank
    /// references are dropped, so they count as incomplete.
    pub fn from_stored(value: &Value) -> Self {
        let mut items = BTreeMap::new();
        if let Some(object) = value.as_object() {
            for (key, stored) in object {
                let Some(item) = ComplianceItem::from_key(key) else {
                    continue;
                };
                match serde_json::from_value::<Attestation>(stored.clone()) {
                    Ok(attestation) if !attestation.reference.trim().is_empty() => {
                        items.insert(item, attestation);
                    }
                    _ => tracing::warn!(item = key, "ignoring malformed DO 003 attestation"),
                }
            }
        }
        Self(items)
    }

    /// JSON object stored in `do003_checklist`.
    pub fn to_value(&self) -> Value {
        Value::Object(
            self.0
                .iter()
                .map(|(item, attestation)| (item.key().to_owned(), json!(attestation)))
                .collect(),
        )
    }

    pub fn get(&self, item: ComplianceItem) -> Option<&Attestation> {
        self.0.get(&item)
    }

    /// Items without an attestation, in checklist order.
    pub fn incomplete_items(&self) -> Vec<ComplianceItem> {
        ComplianceItem::ALL
            .into_iter()
            .filter(|item| !self.0.contains_key(item))
            .collect()
    }

    pub fn is_complete(&self) -> bool {
        self.incomplete_items().is_empty()
    }
}

/// Whether `Kiosk` activation may proceed under the DO 003 Compliance Gate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ComplianceGateStatus {
    /// `do003_gate_enforced` on the `Institution Profile`.
    pub enforced: bool,
    /// Items still missing, whether or not the gate is enforced.
    pub incomplete_items: Vec<ComplianceItem>,
}

impl ComplianceGateStatus {
    /// True when the gate is off or every item is attested.
    pub fn passes(&self) -> bool {
        !self.enforced || self.incomplete_items.is_empty()
    }

    /// `Err` with the incomplete items when the gate blocks activation.
    pub fn check(&self) -> Result<(), ComplianceGateBlocked> {
        if self.passes() {
            Ok(())
        } else {
            Err(ComplianceGateBlocked {
                incomplete_items: self.incomplete_items.clone(),
            })
        }
    }
}

/// The DO 003 Compliance Gate blocked `Kiosk` activation. Converts into
/// [`AppError::ComplianceGate`] (HTTP 409).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("DepEd DO 003 Compliance Gate blocked: {} item(s) incomplete", incomplete_items.len())]
pub struct ComplianceGateBlocked {
    pub incomplete_items: Vec<ComplianceItem>,
}

impl ComplianceGateBlocked {
    /// JSON error body: the standard `error` and `message`, the incomplete
    /// items with labels, and the checklist path.
    pub fn response_body(&self) -> Value {
        json!({
            "error": GATE_BLOCKED_ERROR,
            "message": GATE_BLOCKED_MESSAGE,
            "incomplete_items": self
                .incomplete_items
                .iter()
                .map(|item| json!({ "item": item, "label": item.label() }))
                .collect::<Vec<_>>(),
            "checklist_path": CHECKLIST_PATH,
        })
    }
}

/// Reads the gate state with a `FOR SHARE` lock on the `Institution
/// Profile`, so inside the caller's transaction the checklist cannot change
/// until the activation commits.
pub async fn gate_status(conn: &mut PgConnection) -> Result<ComplianceGateStatus, sqlx::Error> {
    let (enforced, stored): (bool, Value) = sqlx::query_as(
        "SELECT do003_gate_enforced, do003_checklist
         FROM institution_profile WHERE id = 1 FOR SHARE",
    )
    .fetch_one(&mut *conn)
    .await?;
    Ok(ComplianceGateStatus {
        enforced,
        incomplete_items: ComplianceChecklist::from_stored(&stored).incomplete_items(),
    })
}

/// HTTP 409 [`AppError::ComplianceGate`] when the enforced gate has
/// incomplete items. Call it inside the `Kiosk` activation transaction.
pub async fn check_gate(conn: &mut PgConnection) -> Result<(), AppError> {
    gate_status(conn).await?.check()?;
    Ok(())
}

/// The checklist as shown to an `Admin`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ComplianceStatus {
    pub gate_enforced: bool,
    /// Every item is attested.
    pub complete: bool,
    /// `Kiosk` activation would pass the gate right now.
    pub gate_passes: bool,
    pub items: Vec<ComplianceItemView>,
    pub incomplete_items: Vec<ComplianceItem>,
    pub updated_at: DateTime<Utc>,
    pub updated_by_operator_id: Option<Uuid>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ComplianceItemView {
    pub item: ComplianceItem,
    pub label: &'static str,
    pub complete: bool,
    pub attestation: Option<Attestation>,
}

impl ComplianceStatus {
    fn new(
        gate_enforced: bool,
        checklist: &ComplianceChecklist,
        updated_at: DateTime<Utc>,
        updated_by_operator_id: Option<Uuid>,
    ) -> Self {
        let status = ComplianceGateStatus {
            enforced: gate_enforced,
            incomplete_items: checklist.incomplete_items(),
        };
        Self {
            gate_enforced,
            complete: checklist.is_complete(),
            gate_passes: status.passes(),
            items: ComplianceItem::ALL
                .into_iter()
                .map(|item| {
                    let attestation = checklist.get(item).cloned();
                    ComplianceItemView {
                        item,
                        label: item.label(),
                        complete: attestation.is_some(),
                        attestation,
                    }
                })
                .collect(),
            incomplete_items: status.incomplete_items,
            updated_at,
            updated_by_operator_id,
        }
    }
}

#[derive(sqlx::FromRow)]
struct Row {
    do003_gate_enforced: bool,
    do003_checklist: Value,
    updated_at: DateTime<Utc>,
    updated_by_operator_id: Option<Uuid>,
}

/// Reads the checklist and gate toggle.
pub async fn load(conn: &mut PgConnection) -> Result<ComplianceStatus, sqlx::Error> {
    let row: Row = sqlx::query_as(
        "SELECT do003_gate_enforced, do003_checklist, updated_at, updated_by_operator_id
         FROM institution_profile WHERE id = 1",
    )
    .fetch_one(&mut *conn)
    .await?;
    Ok(ComplianceStatus::new(
        row.do003_gate_enforced,
        &ComplianceChecklist::from_stored(&row.do003_checklist),
        row.updated_at,
        row.updated_by_operator_id,
    ))
}

/// An attestation as sent by an `Admin`. Only a date and a reference; there
/// is no document upload.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AttestationInput {
    /// `YYYY-MM-DD`, not after today in the school time zone.
    pub date: String,
    pub reference: String,
}

/// A partial checklist change. Each `items` entry sets an attestation, or
/// clears it with `null`. Items left out keep their value.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompliancePatch {
    #[serde(default)]
    pub gate_enforced: Option<bool>,
    #[serde(default)]
    pub items: BTreeMap<String, Option<AttestationInput>>,
}

impl CompliancePatch {
    pub fn is_empty(&self) -> bool {
        self.gate_enforced.is_none() && self.items.is_empty()
    }

    /// The checklist after this patch. A re-sent attestation with the same
    /// date and reference keeps its original attester and time.
    fn apply(
        &self,
        current: &ComplianceChecklist,
        actor_id: Uuid,
        today: NaiveDate,
        now: DateTime<Utc>,
    ) -> Result<ComplianceChecklist, SettingsError> {
        let mut next = current.clone();
        for (key, input) in &self.items {
            let item = ComplianceItem::from_key(key)
                .ok_or(SettingsError::Invalid("Unknown DO 003 checklist item."))?;
            let Some(input) = input else {
                next.0.remove(&item);
                continue;
            };
            let date = parse_date(&input.date).ok_or(SettingsError::Invalid(
                "Attestation date must be a valid YYYY-MM-DD date.",
            ))?;
            if date > today {
                return Err(SettingsError::Invalid(
                    "Attestation date cannot be in the future.",
                ));
            }
            let reference = input.reference.trim();
            if reference.is_empty() {
                return Err(SettingsError::Invalid(
                    "Each attestation needs a non-empty reference.",
                ));
            }
            if reference.chars().count() > MAX_REFERENCE_CHARS {
                return Err(SettingsError::Invalid(
                    "Attestation reference must be at most 200 characters.",
                ));
            }
            let unchanged = current
                .get(item)
                .is_some_and(|old| old.date == date && old.reference == reference);
            if !unchanged {
                next.0.insert(
                    item,
                    Attestation {
                        date,
                        reference: reference.to_owned(),
                        attested_by_operator_id: actor_id,
                        attested_at: now,
                    },
                );
            }
        }
        Ok(next)
    }
}

/// Flat JSON snapshot for the `Audit Log`: the toggle plus one key per item.
fn audit_state(gate_enforced: bool, checklist: &ComplianceChecklist) -> Value {
    let mut state = Map::new();
    state.insert("gate_enforced".to_owned(), Value::Bool(gate_enforced));
    for item in ComplianceItem::ALL {
        state.insert(item.key().to_owned(), json!(checklist.get(item)));
    }
    Value::Object(state)
}

/// Applies `patch` on behalf of the `Admin` `actor_id` and appends a
/// `settings.do003_update` `Audit Log` entry in the same transaction. The
/// caller must already have checked `settings.institution.manage`.
pub async fn update(
    pool: &PgPool,
    actor_id: Uuid,
    patch: &CompliancePatch,
    reason: &str,
) -> Result<ComplianceStatus, SettingsError> {
    check_reason(reason)?;
    if patch.is_empty() {
        return Err(SettingsError::NoChanges);
    }

    let mut tx = pool.begin().await?;
    let (gate_before, stored, today, now): (bool, Value, NaiveDate, DateTime<Utc>) =
        sqlx::query_as(
            "SELECT do003_gate_enforced, do003_checklist,
                    (now() AT TIME ZONE school_timezone)::date, now()
             FROM institution_profile WHERE id = 1 FOR UPDATE",
        )
        .fetch_one(&mut *tx)
        .await?;
    let before = ComplianceChecklist::from_stored(&stored);
    let after = patch.apply(&before, actor_id, today, now)?;
    let gate_after = patch.gate_enforced.unwrap_or(gate_before);
    if gate_after == gate_before && after == before {
        return Err(SettingsError::NoChanges);
    }

    let (updated_at, updated_by): (DateTime<Utc>, Option<Uuid>) = sqlx::query_as(
        "UPDATE institution_profile
         SET do003_gate_enforced = $1, do003_checklist = $2, updated_by_operator_id = $3
         WHERE id = 1
         RETURNING updated_at, updated_by_operator_id",
    )
    .bind(gate_after)
    .bind(after.to_value())
    .bind(actor_id)
    .fetch_one(&mut *tx)
    .await?;

    let (old, new) = changed_fields(
        &audit_state(gate_before, &before),
        &audit_state(gate_after, &after),
    );
    audit::append(
        &mut tx,
        &AuditEntry::new(
            AuditActor::Operator(actor_id),
            "settings.do003_update",
            AUDIT_ENTITY_TYPE,
            reason,
        )
        .entity_id(AUDIT_ENTITY_ID)
        .before(old)
        .after(new),
    )
    .await?;
    tx.commit().await?;

    tracing::info!(%actor_id, gate_enforced = gate_after, "DO 003 checklist updated");
    Ok(ComplianceStatus::new(
        gate_after, &after, updated_at, updated_by,
    ))
}

/// Parses a strict `YYYY-MM-DD` date.
fn parse_date(value: &str) -> Option<NaiveDate> {
    let bytes = value.as_bytes();
    let shape_ok = bytes.len() == 10
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes
            .iter()
            .enumerate()
            .all(|(i, b)| i == 4 || i == 7 || b.is_ascii_digit());
    if !shape_ok {
        return None;
    }
    NaiveDate::from_ymd_opt(
        value[0..4].parse().ok()?,
        value[5..7].parse().ok()?,
        value[8..10].parse().ok()?,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-12-01T02:00:00Z")
            .unwrap()
            .with_timezone(&Utc)
    }

    fn today() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 12, 1).unwrap()
    }

    fn patch(json: &str) -> CompliancePatch {
        serde_json::from_str(json).unwrap()
    }

    fn full_checklist() -> ComplianceChecklist {
        let all = r#"{"items": {
            "pia_completed": {"date": "2026-11-02", "reference": "PIA-2026-01"},
            "ai_registry_logged": {"date": "2026-11-03", "reference": "REG-0042"},
            "privacy_notice_opt_out_active": {"date": "2026-11-04", "reference": "Memo 12"},
            "human_oversight_attested": {"date": "2026-11-05", "reference": "Memo 13"}
        }}"#;
        patch(all)
            .apply(&ComplianceChecklist::default(), Uuid::nil(), today(), now())
            .unwrap()
    }

    #[test]
    fn fr_001_gate_passes_when_off_or_complete_and_blocks_otherwise() {
        let empty = ComplianceChecklist::default();
        assert_eq!(empty.incomplete_items(), ComplianceItem::ALL.to_vec());

        let off = ComplianceGateStatus {
            enforced: false,
            incomplete_items: empty.incomplete_items(),
        };
        assert!(off.passes());
        assert!(off.check().is_ok());

        let blocked = ComplianceGateStatus {
            enforced: true,
            incomplete_items: vec![ComplianceItem::AiRegistryLogged],
        };
        let err = blocked.check().unwrap_err();
        assert_eq!(err.incomplete_items, vec![ComplianceItem::AiRegistryLogged]);
        let body = err.response_body();
        assert_eq!(body["error"], "compliance_gate_blocked");
        assert_eq!(body["incomplete_items"][0]["item"], "ai_registry_logged");
        assert_eq!(body["checklist_path"], CHECKLIST_PATH);

        let complete = ComplianceGateStatus {
            enforced: true,
            incomplete_items: full_checklist().incomplete_items(),
        };
        assert!(complete.passes());
    }

    #[test]
    fn fr_001_checklist_round_trips_and_drops_malformed_items() {
        let checklist = full_checklist();
        assert!(checklist.is_complete());
        assert_eq!(
            ComplianceChecklist::from_stored(&checklist.to_value()),
            checklist
        );

        let mut stored = checklist.to_value();
        stored["pia_completed"]["reference"] = json!("   ");
        stored["ai_registry_logged"] = json!("yes");
        stored["unknown_item"] = json!({});
        let partial = ComplianceChecklist::from_stored(&stored);
        assert_eq!(
            partial.incomplete_items(),
            vec![
                ComplianceItem::PiaCompleted,
                ComplianceItem::AiRegistryLogged
            ]
        );
        assert!(
            ComplianceChecklist::from_stored(&json!([]))
                .incomplete_items()
                .len()
                == 4
        );
    }

    #[test]
    fn fr_001_patch_validates_attestations() {
        let empty = ComplianceChecklist::default();
        for invalid in [
            r#"{"items": {"unknown": {"date": "2026-11-01", "reference": "x"}}}"#,
            r#"{"items": {"pia_completed": {"date": "2026-02-30", "reference": "x"}}}"#,
            r#"{"items": {"pia_completed": {"date": "2026-1-01", "reference": "x"}}}"#,
            r#"{"items": {"pia_completed": {"date": "2026-12-02", "reference": "x"}}}"#,
            r#"{"items": {"pia_completed": {"date": "2026-11-01", "reference": "  "}}}"#,
        ] {
            assert!(
                matches!(
                    patch(invalid).apply(&empty, Uuid::nil(), today(), now()),
                    Err(SettingsError::Invalid(_))
                ),
                "{invalid} should be rejected"
            );
        }
        // No document upload field exists.
        assert!(
            serde_json::from_str::<CompliancePatch>(
                r#"{"items": {"pia_completed": {"date": "2026-11-01", "reference": "x", "document": "a.pdf"}}}"#
            )
            .is_err()
        );
    }

    #[test]
    fn fr_001_patch_clears_items_and_keeps_unchanged_attesters() {
        let checklist = full_checklist();
        let other = Uuid::from_u128(7);
        let next = patch(
            r#"{"items": {
                "pia_completed": null,
                "ai_registry_logged": {"date": "2026-11-03", "reference": " REG-0042 "}
            }}"#,
        )
        .apply(&checklist, other, today(), now())
        .unwrap();
        assert!(next.get(ComplianceItem::PiaCompleted).is_none());
        assert_eq!(
            next.get(ComplianceItem::AiRegistryLogged)
                .unwrap()
                .attested_by_operator_id,
            Uuid::nil()
        );
    }
}
