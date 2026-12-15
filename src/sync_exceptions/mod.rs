//! Offline queue replay and Offline Sync Exceptions (FR-008, FR-010, NFR-002,
//! NFR-004, NFR-005, FR-3 D1 to D3).
//!
//! An offline `Kiosk` queues entries in the browser. When the connection
//! returns it sends them to [`replay`], which records each valid entry as an
//! `Attendance Record` and parks every other one with [`park`] in
//! `offline_sync_exceptions`, so no entry is silently dropped. A `Guard` sees
//! the exceptions of their `Kiosk`, and an `Admin` all of them, with [`list`],
//! and settles each with one of [`resolve_retry`], [`resolve_match`], and
//! [`resolve_dismiss`]. [`resolve`] holds what those three share.
//!
//! This module holds what replay and exception resolution share: the queued
//! entry ([`QueuedEntry`], [`QueuedPayload`]) and the two sets of codes.
//!
//! - [`FailureCode`]: why an entry was parked. Stored in
//!   `offline_sync_exceptions.failure_code`.
//! - [`RejectionCode`]: why an entry was refused and stored nowhere. Every
//!   entry carrying an `LRN` ends here (NFR-004).
//!
//! `offline_sync_exceptions.payload` is always a serialized [`QueuedPayload`]
//! whose identifier is typed and not an `LRN`, so a resolution handler can
//! deserialize it, edit it, and pass it to [`replay::apply_in`].

pub mod list;
pub mod park;
pub mod replay;
pub mod resolve;
pub mod resolve_dismiss;
pub mod resolve_match;
pub mod resolve_retry;

use chrono::{DateTime, Datelike, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::app::AppState;
use crate::attendance::manual_checkin::ManualReasonCode;
use crate::attendance::manual_lookup::{IdentifierType, LookupQuery};
use crate::auth::Permission;
use crate::kiosks::KioskMode;
use crate::kiosks::control::RailAction;
use crate::visitors::VisitInput;
use crate::visitors::register_walkin::{NewVisitorInput, Sex};

/// Longest text a queued entry may hold in any one field, in characters.
/// Longer text is malformed, so it never reaches the database. The tighter
/// limits of `Manual Check-In` and `Visitor` fields park the entry instead.
pub const MAX_TEXT_CHARS: usize = 2000;

/// Digits in an `LRN`.
const LRN_DIGITS: usize = 12;

/// `offline_sync_exceptions.entry_kind`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryKind {
    /// A `Manual Check-In` captured in `Auto` or `Check-In` mode.
    ManualCheckIn,
    /// A `Manual Check-In` captured in `Check-Out` mode.
    ManualCheckOut,
    WalkInVisitor,
}

impl EntryKind {
    pub const fn as_db_str(self) -> &'static str {
        match self {
            Self::ManualCheckIn => "manual_check_in",
            Self::ManualCheckOut => "manual_check_out",
            Self::WalkInVisitor => "walk_in_visitor",
        }
    }
}

/// Why an entry was parked (`offline_sync_exceptions.failure_code`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureCode {
    /// No `Person` has the identifier.
    PersonNotFound,
    /// The `Person` is archived or inactive.
    PersonNotActive,
    /// More than one active `Person` has the identifier.
    AmbiguousIdentifier,
    /// The captured time cannot be trusted ([`replay::check_clock`]).
    ClockSkew,
    /// A later check-in or check-out is already recorded.
    OutOfOrder,
    /// A check-out with no open session on its operational day.
    NoActiveCheckIn,
    /// Inside the per-person cooldown after the latest recorded entry.
    DuplicateCheckIn,
    /// A check-in while the `Person` has a session open from another `Kiosk`
    /// on the same operational day. Recording it would mark that session
    /// `missed_checkout`.
    OpenSessionElsewhere,
    /// The pass is on another `Visitor`'s open visit.
    PassNoInUse,
    /// The `Person` matched for a walk-in entry is not a `Visitor`.
    NotAVisitor,
    /// A field is blank, too long, or not valid. `failure_detail` says which.
    InvalidEntry,
}

impl FailureCode {
    pub const ALL: [Self; 11] = [
        Self::PersonNotFound,
        Self::PersonNotActive,
        Self::AmbiguousIdentifier,
        Self::ClockSkew,
        Self::OutOfOrder,
        Self::NoActiveCheckIn,
        Self::DuplicateCheckIn,
        Self::OpenSessionElsewhere,
        Self::PassNoInUse,
        Self::NotAVisitor,
        Self::InvalidEntry,
    ];

    pub const fn as_db_str(self) -> &'static str {
        match self {
            Self::PersonNotFound => "person_not_found",
            Self::PersonNotActive => "person_not_active",
            Self::AmbiguousIdentifier => "ambiguous_identifier",
            Self::ClockSkew => "clock_skew",
            Self::OutOfOrder => "out_of_order",
            Self::NoActiveCheckIn => "no_active_check_in",
            Self::DuplicateCheckIn => "duplicate_check_in",
            Self::OpenSessionElsewhere => "open_session_elsewhere",
            Self::PassNoInUse => "pass_no_in_use",
            Self::NotAVisitor => "not_a_visitor",
            Self::InvalidEntry => "invalid_entry",
        }
    }

    pub fn from_db(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|code| code.as_db_str() == value)
    }

    /// Text for the `Kiosk` and the `Audit Log`. Names nobody.
    pub const fn message(self) -> &'static str {
        match self {
            Self::PersonNotFound => "No Person has this identifier.",
            Self::PersonNotActive => "This Person is archived or inactive.",
            Self::AmbiguousIdentifier => "More than one active Person has this identifier.",
            Self::ClockSkew => "The captured time is not plausible.",
            Self::OutOfOrder => "A later check-in or check-out is already recorded.",
            Self::NoActiveCheckIn => "There is no open check-in to check out.",
            Self::DuplicateCheckIn => "This Person was already recorded just before this entry.",
            Self::OpenSessionElsewhere => "This Person is already checked in at another Kiosk.",
            Self::PassNoInUse => "This pass is on another open visit.",
            Self::NotAVisitor => "This Person is not a Visitor.",
            Self::InvalidEntry => "A field of this entry is not valid.",
        }
    }
}

/// Why an entry was refused without being stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RejectionCode {
    /// The entry carries an `LRN`, which is never queued offline (FR-3 D1).
    LrnNotAllowed,
    /// The identifier has no type, so it could be an `LRN` or a name.
    UnsupportedIdentifier,
    /// The entry does not have the documented shape.
    MalformedEntry,
}

impl RejectionCode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::LrnNotAllowed => "lrn_not_allowed",
            Self::UnsupportedIdentifier => "unsupported_identifier",
            Self::MalformedEntry => "malformed_entry",
        }
    }

    pub const fn message(self) -> &'static str {
        match self {
            Self::LrnNotAllowed => {
                "An LRN cannot be used offline. Use a student, employee, or pass number."
            }
            Self::UnsupportedIdentifier => {
                "Offline entries need a student, employee, or pass number, or a typed QR code."
            }
            Self::MalformedEntry => "The queued entry could not be read.",
        }
    }
}

/// A queued `Manual Check-In` or Check-Out. It has no `Debug`, because the
/// identifier and note are personal data.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueuedManual {
    /// The `Kiosk` mode when the entry was captured.
    pub mode: KioskMode,
    /// Optional when `identifier_value` is a typed QR string. Always set
    /// after [`QueuedEntry::parse`].
    #[serde(default)]
    pub identifier_type: Option<IdentifierType>,
    pub identifier_value: String,
    #[serde(default = "offline_capture")]
    pub reason: ManualReasonCode,
    #[serde(default)]
    pub note: Option<String>,
}

const fn offline_capture() -> ManualReasonCode {
    ManualReasonCode::OfflineCapture
}

/// A queued walk-in `Visitor`, without biometrics. It has no `Debug`, because
/// it is personal data.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueuedVisitor {
    /// The `Kiosk` mode when the entry was captured. Only audited, because a
    /// walk-in is always a check-in.
    pub mode: KioskMode,
    pub given_name: String,
    #[serde(default)]
    pub middle_name: Option<String>,
    pub family_name: String,
    #[serde(default)]
    pub name_suffix: Option<String>,
    pub contact_number: String,
    pub is_minor: bool,
    #[serde(default)]
    pub sex: Option<Sex>,
    pub visit_purpose: String,
    pub visit_host: String,
    pub pass_no: String,
}

impl QueuedVisitor {
    pub fn visitor_input(&self) -> NewVisitorInput {
        NewVisitorInput {
            given_name: self.given_name.clone(),
            middle_name: self.middle_name.clone(),
            family_name: self.family_name.clone(),
            name_suffix: self.name_suffix.clone(),
            contact_number: self.contact_number.clone(),
            is_minor: self.is_minor,
            sex: self.sex,
        }
    }

    pub fn visit_input(&self) -> VisitInput {
        VisitInput {
            visit_purpose: self.visit_purpose.clone(),
            visit_host: self.visit_host.clone(),
            pass_no: self.pass_no.clone(),
        }
    }
}

/// What was queued, tagged by `kind`. Also the JSON stored in
/// `offline_sync_exceptions.payload`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum QueuedPayload {
    ManualCheckIn(QueuedManual),
    WalkInVisitor(QueuedVisitor),
}

impl QueuedPayload {
    pub fn entry_kind(&self) -> EntryKind {
        match self {
            Self::ManualCheckIn(manual) if manual.mode == KioskMode::CheckOut => {
                EntryKind::ManualCheckOut
            }
            Self::ManualCheckIn(_) => EntryKind::ManualCheckIn,
            Self::WalkInVisitor(_) => EntryKind::WalkInVisitor,
        }
    }

    /// What the `Kiosk` session's `Operator` needs to replay it (NFR-002).
    pub fn permission(&self) -> Permission {
        match self {
            Self::ManualCheckIn(_) => RailAction::ManualCheckIn.permission(),
            Self::WalkInVisitor(_) => RailAction::VisitorRegister.permission(),
        }
    }

    /// Every text field, for checks that cover the whole entry.
    fn texts(&self) -> Vec<&str> {
        match self {
            Self::ManualCheckIn(manual) => [Some(&manual.identifier_value), manual.note.as_ref()]
                .into_iter()
                .flatten()
                .map(String::as_str)
                .collect(),
            Self::WalkInVisitor(visitor) => [
                Some(&visitor.given_name),
                visitor.middle_name.as_ref(),
                Some(&visitor.family_name),
                visitor.name_suffix.as_ref(),
                Some(&visitor.contact_number),
                Some(&visitor.visit_purpose),
                Some(&visitor.visit_host),
                Some(&visitor.pass_no),
            ]
            .into_iter()
            .flatten()
            .map(String::as_str)
            .collect(),
        }
    }

    /// Refuses an entry that must not be stored, and gives a manual
    /// identifier its type. Run it on any payload from a client, including an
    /// edited one, before parking or applying it.
    pub fn normalize(&mut self) -> Result<(), RejectionCode> {
        // PostgreSQL cannot store a NUL character.
        if self
            .texts()
            .iter()
            .any(|text| text.contains('\0') || text.chars().count() > MAX_TEXT_CHARS)
        {
            return Err(RejectionCode::MalformedEntry);
        }
        if self.texts().into_iter().any(names_lrn) {
            return Err(RejectionCode::LrnNotAllowed);
        }
        match self {
            Self::ManualCheckIn(manual) => manual.normalize_identifier(),
            Self::WalkInVisitor(visitor) if is_typed_lrn(&visitor.pass_no) => {
                Err(RejectionCode::LrnNotAllowed)
            }
            Self::WalkInVisitor(_) => Ok(()),
        }
    }

    /// Text in the entry that could be an `LRN` typed as something else: the
    /// whole identifier, and any 12-digit number. [`park`] compares it with
    /// the stored `LRN`s.
    fn lrn_candidates(&self) -> Vec<String> {
        let mut candidates: Vec<String> = self
            .texts()
            .into_iter()
            .flat_map(|text| text.split(|c: char| !c.is_ascii_digit()))
            .filter(|digits| digits.len() == LRN_DIGITS)
            .map(str::to_owned)
            .collect();
        if let Self::ManualCheckIn(manual) = self {
            let value = &manual.identifier_value;
            candidates.push(value.clone());
            // `0000-0000-0142` is the same number.
            candidates.push(value.chars().filter(char::is_ascii_digit).collect());
        }
        candidates
    }
}

impl QueuedManual {
    /// Reads `<TYPE>:<VALUE>` into the two identifier fields and refuses an
    /// `LRN` or an identifier without a type.
    fn normalize_identifier(&mut self) -> Result<(), RejectionCode> {
        if self.identifier_type == Some(IdentifierType::Lrn) || is_typed_lrn(&self.identifier_value)
        {
            return Err(RejectionCode::LrnNotAllowed);
        }
        let scanned = match LookupQuery::parse(&self.identifier_value) {
            Ok(LookupQuery::Typed {
                identifier_type,
                value,
            }) => Some((identifier_type, value)),
            Ok(LookupQuery::Text(_)) | Err(_) => None,
        };
        match (self.identifier_type, scanned) {
            (None, None) => return Err(RejectionCode::UnsupportedIdentifier),
            (None, Some((scanned_type, value))) => {
                self.identifier_type = Some(scanned_type);
                self.identifier_value = value;
            }
            (Some(given), Some((scanned_type, value))) if given == scanned_type => {
                self.identifier_value = value;
            }
            // A value with another type's prefix matches nobody and parks.
            (Some(_), _) => self.identifier_value = self.identifier_value.trim().to_owned(),
        }
        Ok(())
    }
}

/// Whether an identifier has `LRN` before a colon, such as `LRN:…` or
/// `STUDENT_NO:LRN:…`.
fn is_typed_lrn(identifier: &str) -> bool {
    let mut parts: Vec<&str> = identifier.split(':').collect();
    parts.pop();
    parts
        .into_iter()
        .any(|part| part.trim().eq_ignore_ascii_case("LRN"))
}

/// Whether the word `LRN` is followed by a number, such as `LRN 1234` in a
/// note.
fn names_lrn(text: &str) -> bool {
    let text = text.to_ascii_lowercase();
    text.match_indices("lrn").any(|(at, word)| {
        let starts_word = !text[..at].ends_with(char::is_alphanumeric);
        let next = text[at + word.len()..]
            .chars()
            .find(|c| c.is_alphanumeric());
        starts_word && next.is_some_and(char::is_numeric)
    })
}

/// Whether free text names an `LRN` or holds a number as long as one.
fn holds_lrn_like(text: &str) -> bool {
    names_lrn(text)
        || text
            .split(|c: char| !c.is_ascii_digit())
            .any(|digits| digits.len() == LRN_DIGITS)
}

/// One entry of an offline queue. It has no `Debug`, like its payload.
#[derive(Clone, PartialEq, Eq, Deserialize)]
pub struct QueuedEntry {
    /// UUID the `Kiosk` generated when it queued the entry. With the `Kiosk`
    /// id it is the idempotency key.
    pub client_entry_id: Uuid,
    /// The `Kiosk` time when the `Guard` captured the entry.
    pub queued_at: DateTime<Utc>,
    /// The `Operator` the `Kiosk` says captured the entry. It is the
    /// browser's word, so it is recorded next to the authenticated
    /// `Operator`, never instead of them.
    #[serde(default)]
    pub queued_by_operator_id: Option<Uuid>,
    #[serde(flatten)]
    pub payload: QueuedPayload,
}

impl QueuedEntry {
    /// Reads and normalizes one entry of a batch.
    pub fn parse(raw: &Value) -> Result<Self, RejectionCode> {
        let mut entry = Self::deserialize(raw).map_err(|_| RejectionCode::MalformedEntry)?;
        // Any year a broken clock shows, within what PostgreSQL can store.
        if !(1970..=9999).contains(&entry.queued_at.year()) {
            return Err(RejectionCode::MalformedEntry);
        }
        entry.payload.normalize()?;
        Ok(entry)
    }
}

/// Routes mounted under the application router.
pub fn routes() -> axum::Router<AppState> {
    replay::routes()
        .merge(list::routes())
        .merge(resolve_retry::routes())
        .merge(resolve_match::routes())
        .merge(resolve_dismiss::routes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn manual(extra: Value) -> Value {
        let mut entry = json!({
            "client_entry_id": Uuid::from_u128(1),
            "kind": "manual_check_in",
            "queued_at": "2026-03-10T00:00:00Z",
            "mode": "auto",
        });
        entry
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        entry
    }

    fn visitor(extra: Value) -> Value {
        let mut entry = manual(json!({
            "kind": "walk_in_visitor", "given_name": "Cara", "family_name": "Reyes",
            "contact_number": "09171234567", "is_minor": false,
            "visit_purpose": "Enrollment inquiry", "visit_host": "Registrar office",
            "pass_no": "V-014",
        }));
        entry
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        entry
    }

    fn rejection(raw: Value) -> Option<RejectionCode> {
        QueuedEntry::parse(&raw).err()
    }

    #[test]
    fn nfr_004_an_lrn_is_rejected_however_it_is_written() {
        for raw in [
            manual(json!({ "identifier_type": "LRN", "identifier_value": "000000000142" })),
            manual(json!({ "identifier_value": "LRN:000000000142" })),
            manual(json!({ "identifier_value": " lrn : 000000000142\r\n" })),
            manual(json!({ "identifier_value": "LRN:" })),
            manual(json!({ "identifier_type": "STUDENT_NO", "identifier_value": "LRN:ABC" })),
            manual(json!({ "identifier_value": "STUDENT_NO:LRN:000000000142" })),
            manual(json!({
                "identifier_value": "STUDENT_NO:2026-00142", "note": "has LRN # 000000000142",
            })),
            visitor(json!({ "pass_no": "LRN:000000000142" })),
            visitor(json!({ "visit_purpose": "Fix LRN 000000000142" })),
        ] {
            assert_eq!(
                rejection(raw.clone()),
                Some(RejectionCode::LrnNotAllowed),
                "{raw}"
            );
        }
        for note in ["No LRN yet", "Forgot LRN: new transferee", "Ulrn 4"] {
            let raw = manual(json!({ "identifier_value": "PASS_NO:V-014", "note": note }));
            assert_eq!(rejection(raw), None, "{note}");
        }
    }

    #[test]
    fn fr_010_identifiers_are_stored_typed_without_the_qr_prefix() {
        for raw in [
            manual(json!({ "identifier_value": "student_no: 2026-00142\r\n" })),
            manual(json!({
                "identifier_type": "STUDENT_NO", "identifier_value": " 2026-00142 ",
            })),
            manual(json!({
                "identifier_type": "STUDENT_NO", "identifier_value": "STUDENT_NO:2026-00142",
            })),
        ] {
            let Ok(entry) = QueuedEntry::parse(&raw) else {
                panic!("{raw} was rejected");
            };
            let stored = serde_json::to_value(&entry.payload).unwrap();
            assert_eq!(
                stored,
                json!({
                    "kind": "manual_check_in", "mode": "auto",
                    "identifier_type": "STUDENT_NO", "identifier_value": "2026-00142",
                    "reason": "offline_capture", "note": null,
                })
            );
            assert!(serde_json::from_value::<QueuedPayload>(stored).unwrap() == entry.payload);
        }
    }

    #[test]
    fn fr_010_untyped_and_unreadable_entries_are_rejected() {
        for value in ["2026-00142", "Ana Santos", "", "BADGE:7"] {
            let raw = manual(json!({ "identifier_value": value }));
            assert_eq!(
                rejection(raw),
                Some(RejectionCode::UnsupportedIdentifier),
                "{value}"
            );
        }
        let long = "x".repeat(MAX_TEXT_CHARS + 1);
        for raw in [
            json!("text"),
            manual(json!({})),
            manual(json!({ "kind": "face_scan" })),
            manual(json!({ "identifier_value": "PASS_NO:V\u{0}14" })),
            manual(json!({ "identifier_value": "PASS_NO:V-014", "note": long })),
            manual(json!({
                "identifier_value": "PASS_NO:V-014", "queued_at": "0001-01-01T00:00:00Z",
            })),
        ] {
            assert_eq!(rejection(raw), Some(RejectionCode::MalformedEntry));
        }
    }

    #[test]
    fn fr_010_entry_kind_follows_the_captured_mode() {
        let kind = |raw: Value| {
            QueuedEntry::parse(&raw)
                .ok()
                .unwrap()
                .payload
                .entry_kind()
                .as_db_str()
        };
        for (mode, expected) in [
            ("auto", "manual_check_in"),
            ("check_in", "manual_check_in"),
            ("check_out", "manual_check_out"),
        ] {
            let raw = manual(json!({ "identifier_value": "PASS_NO:V-014", "mode": mode }));
            assert_eq!(kind(raw), expected);
        }
        assert_eq!(
            kind(visitor(json!({ "mode": "check_out" }))),
            "walk_in_visitor"
        );
    }

    #[test]
    fn fr_010_codes_round_trip_through_their_stored_values() {
        for code in FailureCode::ALL {
            assert_eq!(FailureCode::from_db(code.as_db_str()), Some(code));
            assert_eq!(json!(code), json!(code.as_db_str()));
        }
        for code in [
            RejectionCode::LrnNotAllowed,
            RejectionCode::UnsupportedIdentifier,
            RejectionCode::MalformedEntry,
        ] {
            assert_eq!(json!(code), json!(code.as_str()));
            // A rejection is never stored, so it is not a failure code.
            assert_eq!(FailureCode::from_db(code.as_str()), None);
        }
    }
}
