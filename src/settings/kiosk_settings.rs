//! `Kiosk` recognition, timing, display, rollover, time zone, and retention
//! settings on the `Institution Profile` (FR-002, NFR-003, NFR-005, NFR-006).
//!
//! Any session with `settings.kiosk.view` (`Guard`, `Admin`, and `Kiosk`
//! sessions) reads them with [`load`]. Only an `Admin` changes them, through
//! [`update`], which validates every value, records the acting `Operator`,
//! and appends a `settings.kiosk_update` `Audit Log` entry holding the before
//! and after values of the changed fields.

use std::ops::RangeInclusive;

use chrono::{DateTime, NaiveTime, Timelike, Utc};
use serde::{Deserialize, Serialize, Serializer};
use serde_json::json;
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use super::{AUDIT_ENTITY_ID, AUDIT_ENTITY_TYPE, SettingsError, changed_fields, check_reason};
use crate::audit::{self, AuditActor, AuditEntry};

/// Default `AuraFace` recognition similarity threshold.
pub const DEFAULT_RECOGNITION_SIMILARITY_THRESHOLD: f64 = 0.60;
/// Default `facenox` anti-spoofing threshold.
pub const DEFAULT_ANTI_SPOOF_THRESHOLD: f64 = 0.50;
/// Default school time zone.
pub const DEFAULT_SCHOOL_TIMEZONE: &str = "Asia/Manila";

/// Stability lock duration before recognition runs (about 0.5 to 1 s).
pub const STABILITY_LOCK_MS: RangeInclusive<i32> = 500..=1000;
/// Per-`Person` scan cooldown, up to one hour.
pub const SCAN_COOLDOWN_SECONDS: RangeInclusive<i32> = 1..=3600;
/// Guard Undo window, up to five minutes.
pub const UNDO_WINDOW_SECONDS: RangeInclusive<i32> = 1..=300;
/// `Visitor` biometric retention (NFR-006).
pub const VISITOR_BIOMETRIC_RETENTION_DAYS: RangeInclusive<i32> = 7..=90;
/// `Scan Event` retention (NFR-006).
pub const SCAN_EVENT_RETENTION_DAYS: RangeInclusive<i32> = 30..=365;
/// Longest accepted time zone name, in bytes. IANA names are far shorter.
pub const MAX_TIMEZONE_LEN: usize = 64;

/// Current `Kiosk` settings.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct KioskSettings {
    /// `AuraFace` cosine similarity needed for a match, strictly between 0
    /// and 1.
    pub recognition_similarity_threshold: f64,
    /// `facenox` liveness score needed to pass, strictly between 0 and 1.
    pub anti_spoof_threshold: f64,
    pub stability_lock_ms: i32,
    pub scan_cooldown_seconds: i32,
    pub undo_window_seconds: i32,
    /// Show the matched `Person`'s enrolled photo on the `Kiosk`.
    pub kiosk_photo_display: bool,
    /// Day-boundary rollover in the school time zone, sent as `HH:MM`.
    #[serde(serialize_with = "serialize_hh_mm")]
    pub day_rollover_time: NaiveTime,
    /// IANA time zone name, for example `Asia/Manila`.
    pub school_timezone: String,
    pub visitor_biometric_retention_days: i32,
    pub scan_event_retention_days: i32,
}

impl KioskSettings {
    /// Checks every value against its allowed range.
    pub fn validate(&self) -> Result<(), SettingsError> {
        if !is_unit_threshold(self.recognition_similarity_threshold) {
            return Err(SettingsError::Invalid(
                "Recognition similarity threshold must be greater than 0 and less than 1.",
            ));
        }
        if !is_unit_threshold(self.anti_spoof_threshold) {
            return Err(SettingsError::Invalid(
                "Anti-spoofing threshold must be greater than 0 and less than 1.",
            ));
        }
        if !STABILITY_LOCK_MS.contains(&self.stability_lock_ms) {
            return Err(SettingsError::Invalid(
                "Stability lock must be between 500 and 1000 ms.",
            ));
        }
        if !SCAN_COOLDOWN_SECONDS.contains(&self.scan_cooldown_seconds) {
            return Err(SettingsError::Invalid(
                "Scan cooldown must be between 1 and 3600 seconds.",
            ));
        }
        if !UNDO_WINDOW_SECONDS.contains(&self.undo_window_seconds) {
            return Err(SettingsError::Invalid(
                "Guard Undo window must be between 1 and 300 seconds.",
            ));
        }
        if self.day_rollover_time.second() != 0 || self.day_rollover_time.nanosecond() != 0 {
            return Err(SettingsError::Invalid(
                "Rollover time must be a whole minute (HH:MM).",
            ));
        }
        if !is_plausible_timezone_name(&self.school_timezone) {
            return Err(SettingsError::Invalid(
                "School time zone must be an IANA time zone name such as Asia/Manila.",
            ));
        }
        if !VISITOR_BIOMETRIC_RETENTION_DAYS.contains(&self.visitor_biometric_retention_days) {
            return Err(SettingsError::Invalid(
                "Visitor biometric retention must be between 7 and 90 days.",
            ));
        }
        if !SCAN_EVENT_RETENTION_DAYS.contains(&self.scan_event_retention_days) {
            return Err(SettingsError::Invalid(
                "Scan Event retention must be between 30 and 365 days.",
            ));
        }
        Ok(())
    }
}

/// [`KioskSettings`] with when and by whom they last changed.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct KioskSettingsView {
    #[serde(flatten)]
    pub settings: KioskSettings,
    pub updated_at: DateTime<Utc>,
    pub updated_by_operator_id: Option<Uuid>,
}

/// A partial change: every field left out (or `null`) keeps its value.
/// Unknown fields are rejected so a typo never silently does nothing.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KioskSettingsPatch {
    pub recognition_similarity_threshold: Option<f64>,
    pub anti_spoof_threshold: Option<f64>,
    pub stability_lock_ms: Option<i32>,
    pub scan_cooldown_seconds: Option<i32>,
    pub undo_window_seconds: Option<i32>,
    pub kiosk_photo_display: Option<bool>,
    /// `HH:MM`, 24-hour clock.
    pub day_rollover_time: Option<String>,
    pub school_timezone: Option<String>,
    pub visitor_biometric_retention_days: Option<i32>,
    pub scan_event_retention_days: Option<i32>,
}

impl KioskSettingsPatch {
    pub fn is_empty(&self) -> bool {
        self == &Self::default()
    }

    /// The settings that result from applying this patch to `current`, with
    /// every value range-checked. Whether a new time zone exists is checked
    /// against PostgreSQL separately (see [`is_known_timezone`]).
    pub fn apply(&self, current: &KioskSettings) -> Result<KioskSettings, SettingsError> {
        let mut next = current.clone();
        if let Some(value) = self.recognition_similarity_threshold {
            next.recognition_similarity_threshold = value;
        }
        if let Some(value) = self.anti_spoof_threshold {
            next.anti_spoof_threshold = value;
        }
        if let Some(value) = self.stability_lock_ms {
            next.stability_lock_ms = value;
        }
        if let Some(value) = self.scan_cooldown_seconds {
            next.scan_cooldown_seconds = value;
        }
        if let Some(value) = self.undo_window_seconds {
            next.undo_window_seconds = value;
        }
        if let Some(value) = self.kiosk_photo_display {
            next.kiosk_photo_display = value;
        }
        if let Some(value) = &self.day_rollover_time {
            next.day_rollover_time = parse_hh_mm(value).ok_or(SettingsError::Invalid(
                "Rollover time must be HH:MM on a 24-hour clock.",
            ))?;
        }
        if let Some(value) = &self.school_timezone {
            next.school_timezone = value.clone();
        }
        if let Some(value) = self.visitor_biometric_retention_days {
            next.visitor_biometric_retention_days = value;
        }
        if let Some(value) = self.scan_event_retention_days {
            next.scan_event_retention_days = value;
        }
        next.validate()?;
        Ok(next)
    }
}

#[derive(sqlx::FromRow)]
struct Row {
    recognition_similarity_threshold: f64,
    anti_spoof_threshold: f64,
    stability_lock_ms: i32,
    scan_cooldown_seconds: i32,
    undo_window_seconds: i32,
    kiosk_photo_display: bool,
    day_rollover_time: NaiveTime,
    school_timezone: String,
    visitor_biometric_retention_days: i32,
    scan_event_retention_days: i32,
    updated_at: DateTime<Utc>,
    updated_by_operator_id: Option<Uuid>,
}

impl From<Row> for KioskSettingsView {
    fn from(row: Row) -> Self {
        Self {
            settings: KioskSettings {
                recognition_similarity_threshold: row.recognition_similarity_threshold,
                anti_spoof_threshold: row.anti_spoof_threshold,
                stability_lock_ms: row.stability_lock_ms,
                scan_cooldown_seconds: row.scan_cooldown_seconds,
                undo_window_seconds: row.undo_window_seconds,
                kiosk_photo_display: row.kiosk_photo_display,
                day_rollover_time: row.day_rollover_time,
                school_timezone: row.school_timezone,
                visitor_biometric_retention_days: row.visitor_biometric_retention_days,
                scan_event_retention_days: row.scan_event_retention_days,
            },
            updated_at: row.updated_at,
            updated_by_operator_id: row.updated_by_operator_id,
        }
    }
}

/// Column list shared by every query that returns a [`Row`].
macro_rules! columns {
    () => {
        "recognition_similarity_threshold, anti_spoof_threshold,
         stability_lock_ms, scan_cooldown_seconds, undo_window_seconds,
         kiosk_photo_display, day_rollover_time, school_timezone,
         visitor_biometric_retention_days, scan_event_retention_days,
         updated_at, updated_by_operator_id"
    };
}

/// Reads the current `Kiosk` settings.
pub async fn load(conn: &mut PgConnection) -> Result<KioskSettingsView, sqlx::Error> {
    let row: Row = sqlx::query_as(concat!(
        "SELECT ",
        columns!(),
        " FROM institution_profile WHERE id = 1"
    ))
    .fetch_one(&mut *conn)
    .await?;
    Ok(row.into())
}

/// Whether PostgreSQL knows `name` as a time zone (`pg_timezone_names`).
/// Abbreviations such as `PST` are not in that view and are rejected.
pub async fn is_known_timezone(conn: &mut PgConnection, name: &str) -> Result<bool, sqlx::Error> {
    if !is_plausible_timezone_name(name) {
        return Ok(false);
    }
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM pg_timezone_names WHERE name = $1)")
        .bind(name)
        .fetch_one(&mut *conn)
        .await
}

/// Applies `patch` on behalf of the `Admin` `actor_id` and appends a
/// `settings.kiosk_update` `Audit Log` entry in the same transaction. The
/// caller must already have checked `settings.kiosk.manage`.
pub async fn update(
    pool: &PgPool,
    actor_id: Uuid,
    patch: &KioskSettingsPatch,
    reason: &str,
) -> Result<KioskSettingsView, SettingsError> {
    check_reason(reason)?;
    if patch.is_empty() {
        return Err(SettingsError::NoChanges);
    }

    let mut tx = pool.begin().await?;
    let row: Row = sqlx::query_as(concat!(
        "SELECT ",
        columns!(),
        " FROM institution_profile WHERE id = 1 FOR UPDATE"
    ))
    .fetch_one(&mut *tx)
    .await?;
    let before = KioskSettingsView::from(row).settings;
    let after = patch.apply(&before)?;
    if after == before {
        return Err(SettingsError::NoChanges);
    }
    if after.school_timezone != before.school_timezone
        && !is_known_timezone(&mut tx, &after.school_timezone).await?
    {
        return Err(SettingsError::Invalid(
            "School time zone must be an IANA time zone name such as Asia/Manila.",
        ));
    }

    let row: Row = sqlx::query_as(concat!(
        "UPDATE institution_profile SET
             recognition_similarity_threshold = $1,
             anti_spoof_threshold = $2,
             stability_lock_ms = $3,
             scan_cooldown_seconds = $4,
             undo_window_seconds = $5,
             kiosk_photo_display = $6,
             day_rollover_time = $7,
             school_timezone = $8,
             visitor_biometric_retention_days = $9,
             scan_event_retention_days = $10,
             updated_by_operator_id = $11
         WHERE id = 1
         RETURNING ",
        columns!()
    ))
    .bind(after.recognition_similarity_threshold)
    .bind(after.anti_spoof_threshold)
    .bind(after.stability_lock_ms)
    .bind(after.scan_cooldown_seconds)
    .bind(after.undo_window_seconds)
    .bind(after.kiosk_photo_display)
    .bind(after.day_rollover_time)
    .bind(&after.school_timezone)
    .bind(after.visitor_biometric_retention_days)
    .bind(after.scan_event_retention_days)
    .bind(actor_id)
    .fetch_one(&mut *tx)
    .await?;
    let updated = KioskSettingsView::from(row);

    let (old, new) = changed_fields(&json!(before), &json!(updated.settings));
    audit::append(
        &mut tx,
        &AuditEntry::new(
            AuditActor::Operator(actor_id),
            "settings.kiosk_update",
            AUDIT_ENTITY_TYPE,
            reason,
        )
        .entity_id(AUDIT_ENTITY_ID)
        .before(old)
        .after(new),
    )
    .await?;
    tx.commit().await?;

    tracing::info!(%actor_id, "kiosk settings updated");
    Ok(updated)
}

fn is_unit_threshold(value: f64) -> bool {
    value.is_finite() && value > 0.0 && value < 1.0
}

/// Cheap shape check before asking PostgreSQL: non-empty, bounded, and made
/// of the characters IANA names use.
fn is_plausible_timezone_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_TIMEZONE_LEN
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'_' | b'-' | b'+'))
}

/// Parses a strict `HH:MM` 24-hour time.
pub fn parse_hh_mm(value: &str) -> Option<NaiveTime> {
    let bytes = value.as_bytes();
    if bytes.len() != 5 || bytes[2] != b':' {
        return None;
    }
    let digits = |pair: &[u8]| -> Option<u32> {
        pair.iter().try_fold(0u32, |acc, b| {
            b.is_ascii_digit().then(|| acc * 10 + u32::from(b - b'0'))
        })
    };
    NaiveTime::from_hms_opt(digits(&bytes[0..2])?, digits(&bytes[3..5])?, 0)
}

fn serialize_hh_mm<S: Serializer>(time: &NaiveTime, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&format!("{:02}:{:02}", time.hour(), time.minute()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn defaults() -> KioskSettings {
        KioskSettings {
            recognition_similarity_threshold: DEFAULT_RECOGNITION_SIMILARITY_THRESHOLD,
            anti_spoof_threshold: DEFAULT_ANTI_SPOOF_THRESHOLD,
            stability_lock_ms: 750,
            scan_cooldown_seconds: 60,
            undo_window_seconds: 30,
            kiosk_photo_display: true,
            day_rollover_time: NaiveTime::from_hms_opt(4, 0, 0).unwrap(),
            school_timezone: DEFAULT_SCHOOL_TIMEZONE.to_owned(),
            visitor_biometric_retention_days: 30,
            scan_event_retention_days: 90,
        }
    }

    fn patch(json: &str) -> KioskSettingsPatch {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn fr_002_defaults_are_valid_and_serialize_rollover_as_hh_mm() {
        let settings = defaults();
        settings.validate().unwrap();
        let value = serde_json::to_value(&settings).unwrap();
        assert_eq!(value["day_rollover_time"], "04:00");
        assert_eq!(value["recognition_similarity_threshold"], 0.6);
        assert_eq!(value["school_timezone"], "Asia/Manila");
    }

    #[test]
    fn fr_002_patch_applies_only_given_fields() {
        let next = patch(r#"{"scan_cooldown_seconds": 45, "day_rollover_time": "03:30"}"#)
            .apply(&defaults())
            .unwrap();
        assert_eq!(next.scan_cooldown_seconds, 45);
        assert_eq!(
            next.day_rollover_time,
            NaiveTime::from_hms_opt(3, 30, 0).unwrap()
        );
        assert_eq!(next.undo_window_seconds, 30);
        assert!(patch("{}").is_empty());
        assert!(serde_json::from_str::<KioskSettingsPatch>(r#"{"cooldown": 5}"#).is_err());
    }

    #[test]
    fn nfr_006_patch_rejects_out_of_range_values() {
        for invalid in [
            r#"{"recognition_similarity_threshold": 0}"#,
            r#"{"recognition_similarity_threshold": 1}"#,
            r#"{"recognition_similarity_threshold": -0.2}"#,
            r#"{"recognition_similarity_threshold": 1e40}"#,
            r#"{"anti_spoof_threshold": 1.5}"#,
            r#"{"stability_lock_ms": 499}"#,
            r#"{"stability_lock_ms": 1001}"#,
            r#"{"scan_cooldown_seconds": 0}"#,
            r#"{"scan_cooldown_seconds": 3601}"#,
            r#"{"undo_window_seconds": 0}"#,
            r#"{"undo_window_seconds": 301}"#,
            r#"{"visitor_biometric_retention_days": 6}"#,
            r#"{"visitor_biometric_retention_days": 91}"#,
            r#"{"scan_event_retention_days": 29}"#,
            r#"{"scan_event_retention_days": 366}"#,
            r#"{"day_rollover_time": "24:00"}"#,
            r#"{"day_rollover_time": "4:00"}"#,
            r#"{"day_rollover_time": "04:00:00"}"#,
            r#"{"school_timezone": ""}"#,
            r#"{"school_timezone": "Asia/Manila; DROP"}"#,
        ] {
            assert!(
                matches!(
                    patch(invalid).apply(&defaults()),
                    Err(SettingsError::Invalid(_))
                ),
                "{invalid} should be rejected"
            );
        }
        for valid in [
            r#"{"recognition_similarity_threshold": 0.01}"#,
            r#"{"recognition_similarity_threshold": 0.99}"#,
            r#"{"stability_lock_ms": 500}"#,
            r#"{"stability_lock_ms": 1000}"#,
            r#"{"visitor_biometric_retention_days": 7}"#,
            r#"{"visitor_biometric_retention_days": 90}"#,
            r#"{"scan_event_retention_days": 30}"#,
            r#"{"scan_event_retention_days": 365}"#,
            r#"{"day_rollover_time": "23:59"}"#,
            r#"{"day_rollover_time": "00:00"}"#,
            r#"{"school_timezone": "Etc/GMT+8"}"#,
        ] {
            assert!(
                patch(valid).apply(&defaults()).is_ok(),
                "{valid} should be accepted"
            );
        }
    }
}
