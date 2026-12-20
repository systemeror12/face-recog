//! Biometric `Consent Records` (RA 10173, `NFR-003`, `FR-005`).
//!
//! - [`withdraw`]: withdrawing a `Consent Record`, which deletes every face
//!   embedding of the `Person` in the same transaction (`FR-2 D2`).
//! - [`find_active`]: the `Person`'s active (not withdrawn)
//!   `biometric_processing` `Consent Record`, which gates embedding storage
//!   in [`crate::recognition::embedding_store`].
//! - [`age_on`] and [`ActiveConsent::authorizes_biometrics`]: the age and
//!   Guardian Consent rule. A `Person` under [`ADULT_AGE`] needs Guardian
//!   Consent.
//!
//! Ages are counted in whole years against the school-local date, that is
//! the current date in `institution_profile.school_timezone` as PostgreSQL
//! computes it. A `Person` born on 29 February turns a year older on
//! 1 March in common years.

pub mod withdraw;

use chrono::{DateTime, Datelike, NaiveDate, Utc};
use sqlx::PgConnection;
use uuid::Uuid;

use crate::audit::AuditError;

pub use withdraw::{ConsentWithdrawal, withdraw_consent, withdraw_consent_in};

/// The only `consent_scope` in v1: biometric processing for face matching.
pub const BIOMETRIC_PROCESSING_SCOPE: &str = "biometric_processing";

/// Age in whole years from which a `Person` may consent without a guardian.
pub const ADULT_AGE: u32 = 18;

/// SQL expression for today's date in the school time zone. Falls back to
/// UTC only if the `Institution Profile` row is missing.
pub(crate) const SCHOOL_TODAY_SQL: &str = "(now() AT TIME ZONE COALESCE(
        (SELECT school_timezone FROM institution_profile WHERE id = 1), 'UTC'))::date";

/// Today's date in the school time zone, the date ages are counted against.
pub async fn school_today(conn: &mut PgConnection) -> Result<NaiveDate, sqlx::Error> {
    sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT {SCHOOL_TODAY_SQL}")))
        .fetch_one(conn)
        .await
}

/// An active (not withdrawn) `biometric_processing` `Consent Record`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveConsent {
    pub id: Uuid,
    pub person_id: Uuid,
    pub granted_at: DateTime<Utc>,
    /// Whether the `Person` was a minor when consent was recorded.
    pub is_minor: bool,
    /// When the guardian consented. The database guarantees it is set,
    /// with a non-blank `guardian_name`, whenever `is_minor` is true.
    pub guardian_consented_at: Option<DateTime<Utc>>,
    /// Whether a non-blank guardian name is on record. The name itself is
    /// personal data and is not loaded.
    pub has_guardian_name: bool,
}

impl ActiveConsent {
    /// Whether this record carries Guardian Consent: a guardian name and a
    /// guardian consent time.
    pub fn has_guardian_consent(&self) -> bool {
        self.has_guardian_name && self.guardian_consented_at.is_some()
    }

    /// Checks that this `Consent Record` authorizes biometric processing
    /// for a `Person` born on `date_of_birth`, as of the school-local date
    /// `today` (`NFR-003`).
    ///
    /// Guardian Consent is required when the `Person` is under
    /// [`ADULT_AGE`] today or was recorded as a minor at consent time. When
    /// the date of birth is unknown, the age cannot be checked, so only a
    /// record with Guardian Consent passes (fail closed).
    pub fn authorizes_biometrics(
        &self,
        date_of_birth: Option<NaiveDate>,
        today: NaiveDate,
    ) -> Result<(), ConsentRefusal> {
        if self.has_guardian_consent() {
            return Ok(());
        }
        match date_of_birth {
            None => Err(ConsentRefusal::DateOfBirthUnknown),
            Some(dob) if self.is_minor || age_on(dob, today) < ADULT_AGE => {
                Err(ConsentRefusal::GuardianConsentRequired)
            }
            Some(_) => Ok(()),
        }
    }
}

/// Why an active `Consent Record` does not authorize biometric processing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ConsentRefusal {
    /// The `Person` is under 18 (or was a minor at consent time) and the
    /// record has no Guardian Consent.
    #[error("the person is a minor and the consent record has no guardian consent")]
    GuardianConsentRequired,
    /// The `Person` has no date of birth, so the minor rule cannot be
    /// checked, and the record has no Guardian Consent.
    #[error("the person's date of birth is unknown and the consent record has no guardian consent")]
    DateOfBirthUnknown,
}

/// Whole years between `date_of_birth` and `today`, or `0` when
/// `date_of_birth` is after `today`.
pub fn age_on(date_of_birth: NaiveDate, today: NaiveDate) -> u32 {
    if date_of_birth > today {
        return 0;
    }
    let mut years = today.year() - date_of_birth.year();
    if (today.month(), today.day()) < (date_of_birth.month(), date_of_birth.day()) {
        years -= 1;
    }
    u32::try_from(years).unwrap_or(0)
}

/// Loads the `Person`'s active `biometric_processing` `Consent Record`, if
/// any. Pass `for_update` to lock the row until the caller's transaction
/// ends.
pub async fn find_active(
    conn: &mut PgConnection,
    person_id: Uuid,
    for_update: bool,
) -> Result<Option<ActiveConsent>, sqlx::Error> {
    let sql = if for_update {
        ACTIVE_CONSENT_SQL_FOR_UPDATE
    } else {
        ACTIVE_CONSENT_SQL
    };
    let row: Option<ActiveConsentRow> = sqlx::query_as(sql)
        .bind(person_id)
        .bind(BIOMETRIC_PROCESSING_SCOPE)
        .fetch_optional(conn)
        .await?;
    Ok(row.map(ActiveConsentRow::into_consent))
}

const ACTIVE_CONSENT_SQL: &str =
    "SELECT id, person_id, granted_at, is_minor, guardian_consented_at,
            COALESCE(length(btrim(guardian_name)) > 0, FALSE) AS has_guardian_name
     FROM consent_records
     WHERE person_id = $1 AND consent_scope = $2 AND withdrawn_at IS NULL";

const ACTIVE_CONSENT_SQL_FOR_UPDATE: &str =
    "SELECT id, person_id, granted_at, is_minor, guardian_consented_at,
            COALESCE(length(btrim(guardian_name)) > 0, FALSE) AS has_guardian_name
     FROM consent_records
     WHERE person_id = $1 AND consent_scope = $2 AND withdrawn_at IS NULL
     FOR UPDATE";

#[derive(sqlx::FromRow)]
struct ActiveConsentRow {
    id: Uuid,
    person_id: Uuid,
    granted_at: DateTime<Utc>,
    is_minor: bool,
    guardian_consented_at: Option<DateTime<Utc>>,
    has_guardian_name: bool,
}

impl ActiveConsentRow {
    fn into_consent(self) -> ActiveConsent {
        ActiveConsent {
            id: self.id,
            person_id: self.person_id,
            granted_at: self.granted_at,
            is_minor: self.is_minor,
            guardian_consented_at: self.guardian_consented_at,
            has_guardian_name: self.has_guardian_name,
        }
    }
}

/// Errors from withdrawing a `Consent Record`.
#[derive(Debug, thiserror::Error)]
pub enum ConsentError {
    /// The withdrawal reason was empty or only whitespace.
    #[error("consent withdrawal reason must not be blank")]
    BlankReason,
    #[error("person {0} not found")]
    PersonNotFound(Uuid),
    /// The `Person` has no active `biometric_processing` `Consent Record`.
    #[error("person {0} has no active consent record")]
    NoActiveConsent(Uuid),
    #[error(transparent)]
    Audit(#[from] AuditError),
    #[error("consent database error: {0}")]
    Database(#[from] sqlx::Error),
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    fn consent(is_minor: bool, guardian: bool) -> ActiveConsent {
        ActiveConsent {
            id: Uuid::nil(),
            person_id: Uuid::nil(),
            granted_at: DateTime::<Utc>::UNIX_EPOCH,
            is_minor,
            guardian_consented_at: guardian.then_some(DateTime::<Utc>::UNIX_EPOCH),
            has_guardian_name: guardian,
        }
    }

    #[test]
    fn nfr_003_age_counts_whole_years_up_to_the_birthday() {
        let dob = date(2008, 12, 9);
        assert_eq!(age_on(dob, date(2026, 12, 8)), 17);
        assert_eq!(age_on(dob, date(2026, 12, 9)), 18);
        assert_eq!(age_on(dob, date(2026, 12, 10)), 18);
        assert_eq!(age_on(dob, date(2000, 1, 1)), 0);
    }

    #[test]
    fn nfr_003_leap_day_birthday_turns_older_on_march_first() {
        let dob = date(2008, 2, 29);
        assert_eq!(age_on(dob, date(2026, 2, 28)), 17);
        assert_eq!(age_on(dob, date(2026, 3, 1)), 18);
        assert_eq!(age_on(dob, date(2028, 2, 29)), 20);
    }

    #[test]
    fn nfr_003_minor_without_guardian_consent_is_refused() {
        let today = date(2026, 12, 8);
        let minor = Some(date(2012, 6, 1));
        assert_eq!(
            consent(false, false).authorizes_biometrics(minor, today),
            Err(ConsentRefusal::GuardianConsentRequired)
        );
        assert_eq!(
            consent(true, true).authorizes_biometrics(minor, today),
            Ok(())
        );
    }

    #[test]
    fn nfr_003_adult_needs_no_guardian_unless_recorded_as_minor() {
        let today = date(2026, 12, 8);
        let adult = Some(date(1990, 1, 1));
        assert_eq!(
            consent(false, false).authorizes_biometrics(adult, today),
            Ok(())
        );
        // A record flagged as a minor's must carry Guardian Consent even if
        // the date of birth now says adult.
        assert_eq!(
            consent(true, false).authorizes_biometrics(adult, today),
            Err(ConsentRefusal::GuardianConsentRequired)
        );
    }

    #[test]
    fn nfr_003_unknown_date_of_birth_fails_closed_without_guardian() {
        let today = date(2026, 12, 8);
        assert_eq!(
            consent(false, false).authorizes_biometrics(None, today),
            Err(ConsentRefusal::DateOfBirthUnknown)
        );
        assert_eq!(
            consent(false, true).authorizes_biometrics(None, today),
            Ok(())
        );
    }
}
