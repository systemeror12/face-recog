//! Withdrawing a biometric `Consent Record` (`FR-005`, `NFR-003`, `FR-2 D2`).
//!
//! One transaction locks the `Person`, marks the active `Consent Record`
//! withdrawn with its reason, deletes every `face_embeddings` row of that
//! `Person`, and appends a `consent.withdraw` `Audit Log` entry. Either all
//! of it commits or none of it does, so a withdrawn `Person` can never match
//! biometrically again.

use chrono::{DateTime, Utc};
use serde_json::json;
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

use super::{ConsentError, find_active};
use crate::audit::{self, AuditActor, AuditEntry};

/// `Audit Log` action written for every withdrawal.
pub const WITHDRAW_AUDIT_ACTION: &str = "consent.withdraw";

/// `Audit Log` entity type for `Consent Records`.
pub const CONSENT_RECORD_ENTITY: &str = "consent_record";

/// The outcome of a committed withdrawal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsentWithdrawal {
    pub consent_record_id: Uuid,
    pub person_id: Uuid,
    pub withdrawn_at: DateTime<Utc>,
    /// How many `face_embeddings` rows were deleted.
    pub embeddings_deleted: u64,
    /// The `Audit Log` row id of the `consent.withdraw` entry.
    pub audit_log_id: i64,
}

/// Withdraws the `Person`'s active `biometric_processing` `Consent Record`
/// in its own transaction. See [`withdraw_consent_in`].
pub async fn withdraw_consent(
    pool: &PgPool,
    person_id: Uuid,
    actor: AuditActor,
    reason: &str,
) -> Result<ConsentWithdrawal, ConsentError> {
    let mut tx = pool.begin().await?;
    let withdrawal = withdraw_consent_in(&mut tx, person_id, actor, reason).await?;
    tx.commit().await?;
    Ok(withdrawal)
}

/// Withdraws the `Person`'s active `biometric_processing` `Consent Record`
/// inside the caller's transaction.
///
/// It locks the `people` row first, the same lock
/// [`crate::recognition::embedding_store::store_embedding_in`] takes, so an
/// embedding cannot be stored for this `Person` while the withdrawal is in
/// flight. Then it sets `withdrawn_at` and `withdrawal_reason`, deletes all
/// of the `Person`'s embeddings, and appends the `Audit Log` entry with
/// `actor`. The `Audit Log` values hold ids, times, and counts only, never
/// names or embeddings.
///
/// Fails with [`ConsentError::BlankReason`] before any SQL runs, and with
/// [`ConsentError::PersonNotFound`] or [`ConsentError::NoActiveConsent`]
/// without changing anything. The caller should roll back on any error.
pub async fn withdraw_consent_in(
    tx: &mut Transaction<'_, Postgres>,
    person_id: Uuid,
    actor: AuditActor,
    reason: &str,
) -> Result<ConsentWithdrawal, ConsentError> {
    let reason = reason.trim();
    if reason.is_empty() {
        return Err(ConsentError::BlankReason);
    }

    let person: Option<Uuid> = sqlx::query_scalar("SELECT id FROM people WHERE id = $1 FOR UPDATE")
        .bind(person_id)
        .fetch_optional(&mut **tx)
        .await?;
    if person.is_none() {
        return Err(ConsentError::PersonNotFound(person_id));
    }

    let consent = find_active(tx, person_id, true)
        .await?
        .ok_or(ConsentError::NoActiveConsent(person_id))?;

    // GREATEST keeps the `withdrawn_at >= granted_at` constraint satisfied
    // even if `granted_at` was recorded slightly in the future.
    let withdrawn_at: DateTime<Utc> = sqlx::query_scalar(
        "UPDATE consent_records
         SET withdrawn_at = GREATEST(now(), granted_at), withdrawal_reason = $2
         WHERE id = $1
         RETURNING withdrawn_at",
    )
    .bind(consent.id)
    .bind(reason)
    .fetch_one(&mut **tx)
    .await?;

    let embeddings_deleted = sqlx::query("DELETE FROM face_embeddings WHERE person_id = $1")
        .bind(person_id)
        .execute(&mut **tx)
        .await?
        .rows_affected();

    let entry = AuditEntry::new(actor, WITHDRAW_AUDIT_ACTION, CONSENT_RECORD_ENTITY, reason)
        .entity_id(consent.id.to_string())
        .before(json!({
            "person_id": person_id,
            "granted_at": consent.granted_at,
            "withdrawn_at": null,
            "embedding_count": embeddings_deleted,
        }))
        .after(json!({
            "person_id": person_id,
            "granted_at": consent.granted_at,
            "withdrawn_at": withdrawn_at,
            "embedding_count": 0,
            "embeddings_deleted": embeddings_deleted,
        }));
    let record = audit::append(tx, &entry).await?;

    Ok(ConsentWithdrawal {
        consent_record_id: consent.id,
        person_id,
        withdrawn_at,
        embeddings_deleted,
        audit_log_id: record.id,
    })
}
