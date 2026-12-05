//! Appending `Audit Log` entries inside a caller's transaction (NFR-005).

use chrono::{DateTime, Utc};
use serde_json::Value;
use sqlx::{Postgres, Transaction};
use uuid::Uuid;

use super::{AuditActor, AuditEntry, AuditError, AuditField, AuditRecord};

/// Appends `entry` to the `Audit Log` inside the caller's transaction.
///
/// Text fields are trimmed. A blank action, entity type, entity id (when
/// given), or reason is rejected with [`AuditError::BlankField`] before any
/// SQL runs. The row becomes visible only when the caller commits, and
/// disappears if the caller rolls back.
pub async fn append(
    tx: &mut Transaction<'_, Postgres>,
    entry: &AuditEntry,
) -> Result<AuditRecord, AuditError> {
    let action = required(&entry.action, AuditField::Action)?;
    let entity_type = required(&entry.entity_type, AuditField::EntityType)?;
    let entity_id = entry
        .entity_id
        .as_deref()
        .map(|id| required(id, AuditField::EntityId))
        .transpose()?;
    let reason = required(&entry.reason, AuditField::Reason)?;

    let row: StoredRow = sqlx::query_as(
        "INSERT INTO audit_log
             (actor_type, actor_operator_id, action, entity_type, entity_id,
              reason, before_state, after_state)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
         RETURNING id, occurred_at, actor_type, actor_operator_id, action,
                   entity_type, entity_id, reason, before_state, after_state",
    )
    .bind(entry.actor.as_db_str())
    .bind(entry.actor.operator_id())
    .bind(action)
    .bind(entity_type)
    .bind(entity_id)
    .bind(reason)
    .bind(entry.before_state.as_ref())
    .bind(entry.after_state.as_ref())
    .fetch_one(&mut **tx)
    .await?;

    row.into_record()
}

/// Trims `value` and rejects it when nothing is left.
fn required(value: &str, field: AuditField) -> Result<&str, AuditError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        Err(AuditError::BlankField(field))
    } else {
        Ok(trimmed)
    }
}

#[derive(sqlx::FromRow)]
struct StoredRow {
    id: i64,
    occurred_at: DateTime<Utc>,
    actor_type: String,
    actor_operator_id: Option<Uuid>,
    action: String,
    entity_type: String,
    entity_id: Option<String>,
    reason: String,
    before_state: Option<Value>,
    after_state: Option<Value>,
}

impl StoredRow {
    fn into_record(self) -> Result<AuditRecord, AuditError> {
        Ok(AuditRecord {
            id: self.id,
            occurred_at: self.occurred_at,
            actor: AuditActor::from_db(&self.actor_type, self.actor_operator_id)?,
            action: self.action,
            entity_type: self.entity_type,
            entity_id: self.entity_id,
            reason: self.reason,
            before_state: self.before_state,
            after_state: self.after_state,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nfr_005_required_trims_surrounding_whitespace() {
        assert_eq!(
            required("  late arrival  ", AuditField::Reason).unwrap(),
            "late arrival"
        );
    }

    #[test]
    fn nfr_005_required_rejects_empty_and_whitespace_only() {
        for blank in ["", " ", "\t\n", "\u{3000}"] {
            assert!(matches!(
                required(blank, AuditField::Reason),
                Err(AuditError::BlankField(AuditField::Reason))
            ));
        }
    }

    #[test]
    fn nfr_005_actor_round_trips_through_db_columns() {
        let id = Uuid::nil();
        for actor in [
            AuditActor::Operator(id),
            AuditActor::System,
            AuditActor::Cli,
        ] {
            let restored = AuditActor::from_db(actor.as_db_str(), actor.operator_id()).unwrap();
            assert_eq!(restored, actor);
        }
        assert!(AuditActor::from_db("operator", None).is_err());
        assert!(AuditActor::from_db("system", Some(id)).is_err());
        assert!(AuditActor::from_db("robot", None).is_err());
    }
}
