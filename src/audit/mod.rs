//! Immutable, append-only `Audit Log` (NFR-005).
//!
//! Callers record sensitive mutations with [`append`] inside their own
//! PostgreSQL transaction, so the `Audit Log` entry commits or rolls back
//! together with the change it describes.
//!
//! The database enforces immutability independently of this module
//! (`migrations/0002_audit_log_immutability.sql`):
//!
//! - The [`APP_DB_ROLE`] role holds only `SELECT` and `INSERT` on `audit_log`,
//!   so `UPDATE`, `DELETE`, and `TRUNCATE` fail with [`SQLSTATE_INSUFFICIENT_PRIVILEGE`].
//! - Statement-level triggers reject `UPDATE`, `DELETE`, and `TRUNCATE` for
//!   every role, including the table owner, with [`SQLSTATE_APPEND_ONLY`].

mod append;

use chrono::{DateTime, Utc};
use serde_json::Value;
use uuid::Uuid;

pub use append::append;

/// PostgreSQL role that holds the application's table privileges. It may
/// only read and append `Audit Log` rows.
pub const APP_DB_ROLE: &str = "facerecog_app";

/// SQLSTATE raised by the `audit_log` immutability triggers
/// (`prohibited_sql_statement_attempted`).
pub const SQLSTATE_APPEND_ONLY: &str = "2F003";

/// SQLSTATE raised when [`APP_DB_ROLE`] lacks a privilege
/// (`insufficient_privilege`).
pub const SQLSTATE_INSUFFICIENT_PRIVILEGE: &str = "42501";

/// Who performed an audited action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuditActor {
    /// A signed-in `Operator`, by `operators.id`.
    Operator(Uuid),
    /// The server itself, for example the day-boundary sweep.
    System,
    /// The `facerecog` command line, for example admin bootstrap.
    Cli,
}

impl AuditActor {
    /// Value stored in `audit_log.actor_type`.
    pub fn as_db_str(self) -> &'static str {
        match self {
            Self::Operator(_) => "operator",
            Self::System => "system",
            Self::Cli => "cli",
        }
    }

    /// Value stored in `audit_log.actor_operator_id`.
    pub fn operator_id(self) -> Option<Uuid> {
        match self {
            Self::Operator(id) => Some(id),
            Self::System | Self::Cli => None,
        }
    }

    /// Rebuilds an actor from its stored columns.
    pub fn from_db(actor_type: &str, operator_id: Option<Uuid>) -> Result<Self, AuditError> {
        match (actor_type, operator_id) {
            ("operator", Some(id)) => Ok(Self::Operator(id)),
            ("system", None) => Ok(Self::System),
            ("cli", None) => Ok(Self::Cli),
            _ => Err(AuditError::InvalidStoredActor {
                actor_type: actor_type.to_owned(),
            }),
        }
    }
}

/// An `Audit Log` entry to append.
///
/// Build one with [`AuditEntry::new`], then add an entity id and the
/// before and after values where they apply.
#[derive(Debug, Clone, PartialEq)]
pub struct AuditEntry {
    pub actor: AuditActor,
    /// What happened, for example `attendance.manual_check_in`.
    pub action: String,
    /// Kind of entity changed, for example `attendance_record`.
    pub entity_type: String,
    /// Key of the changed entity, when there is one.
    pub entity_id: Option<String>,
    /// Mandatory human-readable reason. Never blank.
    pub reason: String,
    pub before_state: Option<Value>,
    pub after_state: Option<Value>,
}

impl AuditEntry {
    pub fn new(
        actor: AuditActor,
        action: impl Into<String>,
        entity_type: impl Into<String>,
        reason: impl Into<String>,
    ) -> Self {
        Self {
            actor,
            action: action.into(),
            entity_type: entity_type.into(),
            entity_id: None,
            reason: reason.into(),
            before_state: None,
            after_state: None,
        }
    }

    pub fn entity_id(mut self, entity_id: impl Into<String>) -> Self {
        self.entity_id = Some(entity_id.into());
        self
    }

    pub fn before(mut self, state: Value) -> Self {
        self.before_state = Some(state);
        self
    }

    pub fn after(mut self, state: Value) -> Self {
        self.after_state = Some(state);
        self
    }
}

/// A stored `Audit Log` row.
#[derive(Debug, Clone, PartialEq)]
pub struct AuditRecord {
    pub id: i64,
    /// UTC time of the caller's transaction (`now()` in PostgreSQL).
    pub occurred_at: DateTime<Utc>,
    pub actor: AuditActor,
    pub action: String,
    pub entity_type: String,
    pub entity_id: Option<String>,
    pub reason: String,
    pub before_state: Option<Value>,
    pub after_state: Option<Value>,
}

/// Errors from [`append`].
#[derive(Debug, thiserror::Error)]
pub enum AuditError {
    /// A required text field was empty or only whitespace. Checked before any
    /// SQL runs.
    #[error("audit {0} must not be blank")]
    BlankField(AuditField),
    /// A stored row had an actor combination this version does not know.
    #[error("audit_log row has an unknown actor type {actor_type:?}")]
    InvalidStoredActor { actor_type: String },
    #[error("audit database error: {0}")]
    Database(#[from] sqlx::Error),
}

/// Text fields of an [`AuditEntry`] that must not be blank.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuditField {
    Action,
    EntityType,
    EntityId,
    Reason,
}

impl std::fmt::Display for AuditField {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Action => "action",
            Self::EntityType => "entity type",
            Self::EntityId => "entity id",
            Self::Reason => "reason",
        })
    }
}
