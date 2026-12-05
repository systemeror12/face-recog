//! `Operator` password values, policy checks, and Argon2id hashing (NFR-001).
//!
//! The policy follows NIST SP 800-63B and OWASP ASVS: a length floor and a
//! DoS-guarding length cap, no composition rules, and a blocklist of common,
//! repetitive, sequential, and context-specific passwords. Hashes are
//! Argon2id PHC strings with a random per-password salt and the OWASP
//! default cost (19 MiB, 2 passes, 1 lane).

use std::sync::OnceLock;

use argon2::Argon2;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};
use serde::Deserialize;
use zeroize::Zeroizing;

/// Minimum password length in Unicode code points.
pub const MIN_PASSWORD_CHARS: usize = 12;
/// Maximum password length in Unicode code points. Caps Argon2 input so a
/// huge body cannot be used to burn CPU.
pub const MAX_PASSWORD_CHARS: usize = 128;

/// A plaintext password held only in memory.
///
/// `Debug` prints `<redacted>`, there is no `Display`, and the buffer is
/// zeroed on drop, so the value never reaches logs or error messages.
#[derive(Clone)]
pub struct Password(Zeroizing<String>);

impl<'de> Deserialize<'de> for Password {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer).map(Self::new)
    }
}

impl Password {
    pub fn new(value: impl Into<String>) -> Self {
        Self(Zeroizing::new(value.into()))
    }

    /// The plaintext. Only pass it to policy checks and Argon2.
    pub fn expose(&self) -> &str {
        &self.0
    }

    fn char_count(&self) -> usize {
        self.0.chars().count()
    }
}

impl std::fmt::Debug for Password {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Password(<redacted>)")
    }
}

/// Why a candidate password was rejected. Messages never echo the password.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PasswordPolicyError {
    #[error("password must be at least {MIN_PASSWORD_CHARS} characters")]
    TooShort,
    #[error("password must be at most {MAX_PASSWORD_CHARS} characters")]
    TooLong,
    #[error("password must not be only whitespace")]
    Blank,
    #[error("password must not contain the username")]
    ContainsUsername,
    #[error("password must not contain the application or school system name")]
    ContainsContextWord,
    #[error("password is too common or easy to guess")]
    Common,
    #[error("password must not be a repeated or sequential pattern")]
    Pattern,
}

/// Context-specific words a password must not contain (NIST SP 800-63B).
const CONTEXT_WORDS: &[&str] = &["facerecog", "seeku"];

/// Common passwords of at least 12 characters, lowercase.
const COMMON_PASSWORDS: &[&str] = &[
    "1q2w3e4r5t6y",
    "1qaz2wsx3edc",
    "1qaz2wsx3edc4rfv",
    "zaq12wsxcde3",
    "qazwsxedcrfv",
    "qwertyuiopasdfghjkl",
    "asdfghjkl;'",
    "correcthorsebatterystaple",
    "iloveyouforever",
    "changemenow!",
    "letmeinplease",
    "trustno1trustno1",
    "administrator",
    "administrator1",
    "1234567890qwerty",
    "qwerty1234567890",
    "123456789abc",
    "abc123456789",
    "123123123123",
    "123qweasdzxc",
    "qweasdzxc123",
];

/// Common base words. A password whose letters, with digits and symbols
/// stripped, spell one of these is rejected (`Password1234!`, `qwerty!!2024`).
const COMMON_BASE_WORDS: &[&str] = &[
    "password",
    "passw",
    "passwd",
    "pass",
    "qwerty",
    "qwertyuiop",
    "qwertyuiopasdfghjkl",
    "asdfgh",
    "asdfghjkl",
    "zxcvbnm",
    "qazwsx",
    "qazwsxedc",
    "qweasdzxc",
    "letmein",
    "welcome",
    "admin",
    "administrator",
    "iloveyou",
    "sunshine",
    "princess",
    "football",
    "baseball",
    "basketball",
    "monkey",
    "dragon",
    "master",
    "superman",
    "batman",
    "starwars",
    "trustno",
    "changeme",
    "secret",
    "login",
    "abc",
    "abcdef",
    "abcdefgh",
    "computer",
    "internet",
    "default",
    "school",
    "teacher",
    "student",
    "guard",
    "registrar",
    "operator",
    "kiosk",
    "attendance",
    "philippines",
    "pilipinas",
    "mahalkita",
    "iloveu",
];

/// Checks `password` against the policy for an `Operator` named `username`.
pub fn validate_password(password: &Password, username: &str) -> Result<(), PasswordPolicyError> {
    let raw = password.expose();
    let chars = password.char_count();

    if raw.trim().is_empty() {
        return Err(PasswordPolicyError::Blank);
    }
    if chars < MIN_PASSWORD_CHARS {
        return Err(PasswordPolicyError::TooShort);
    }
    if chars > MAX_PASSWORD_CHARS {
        return Err(PasswordPolicyError::TooLong);
    }

    let lowered = raw.to_lowercase();
    let username = username.trim().to_lowercase();
    if username.chars().count() >= 3 && lowered.contains(&username) {
        return Err(PasswordPolicyError::ContainsUsername);
    }
    if CONTEXT_WORDS.iter().any(|word| lowered.contains(word)) {
        return Err(PasswordPolicyError::ContainsContextWord);
    }

    let compact: String = lowered.chars().filter(|c| !c.is_whitespace()).collect();
    let letters: String = lowered.chars().filter(|c| c.is_alphabetic()).collect();
    if COMMON_PASSWORDS.contains(&compact.as_str()) || COMMON_BASE_WORDS.contains(&letters.as_str())
    {
        return Err(PasswordPolicyError::Common);
    }

    if is_repetitive(&compact) || is_sequential(&compact) {
        return Err(PasswordPolicyError::Pattern);
    }

    Ok(())
}

/// Too few distinct characters, or one short chunk repeated end to end.
fn is_repetitive(value: &str) -> bool {
    let chars: Vec<char> = value.chars().collect();
    let mut distinct = chars.clone();
    distinct.sort_unstable();
    distinct.dedup();
    if distinct.len() < 4 {
        return true;
    }
    let len = chars.len();
    (1..=len / 2).any(|period| {
        len.is_multiple_of(period) && chars.chunks(period).all(|chunk| chunk == &chars[..period])
    })
}

/// Every neighbour steps by the same +1 or -1 (`123456789012`, `lkjihgfedcba`).
/// Digits wrap from 9 to 0 and back.
fn is_sequential(value: &str) -> bool {
    let chars: Vec<char> = value.chars().collect();
    let step = |a: char, b: char| -> Option<i32> {
        match (a, b) {
            ('9', '0') => Some(1),
            ('0', '9') => Some(-1),
            _ => Some(b as i32 - a as i32).filter(|d| d.abs() == 1),
        }
    };
    let Some(first) = chars.windows(2).next().and_then(|w| step(w[0], w[1])) else {
        return false;
    };
    chars.windows(2).all(|w| step(w[0], w[1]) == Some(first))
}

/// Errors from hashing.
#[derive(Debug, thiserror::Error)]
pub enum HashError {
    #[error("password hashing failed")]
    Hash,
    #[error("password hashing task failed")]
    Join,
}

/// Hashes `password` to an Argon2id PHC string with a fresh random salt.
/// CPU-heavy: call from a blocking context or use [`hash_password_async`].
pub fn hash_password(password: &Password) -> Result<String, HashError> {
    Argon2::default()
        .hash_password(password.expose().as_bytes())
        .map(|hash| hash.to_string())
        .map_err(|_| HashError::Hash)
}

/// Verifies `password` against a stored PHC string. Malformed hashes fail
/// closed. CPU-heavy: call from a blocking context or use
/// [`verify_password_async`].
pub fn verify_password(password: &Password, phc: &str) -> bool {
    Argon2::default()
        .verify_password(password.expose().as_bytes(), phc)
        .is_ok()
}

/// [`hash_password`] on the blocking thread pool.
pub async fn hash_password_async(password: Password) -> Result<String, HashError> {
    tokio::task::spawn_blocking(move || hash_password(&password))
        .await
        .map_err(|_| HashError::Join)?
}

/// [`verify_password`] on the blocking thread pool.
pub async fn verify_password_async(password: Password, phc: String) -> Result<bool, HashError> {
    tokio::task::spawn_blocking(move || verify_password(&password, &phc))
        .await
        .map_err(|_| HashError::Join)
}

/// Runs a full Argon2id verification against a throwaway hash, so a sign-in
/// for an unknown username costs the same time as a real one.
pub async fn dummy_verify(password: Password) -> Result<(), HashError> {
    tokio::task::spawn_blocking(move || {
        static DUMMY_HASH: OnceLock<Option<String>> = OnceLock::new();
        let hash = DUMMY_HASH.get_or_init(|| {
            let mut seed = [0u8; 32];
            getrandom::fill(&mut seed).ok()?;
            let throwaway =
                Password::new(seed.iter().map(|b| format!("{b:02x}")).collect::<String>());
            hash_password(&throwaway).ok()
        });
        if let Some(hash) = hash {
            let _ = verify_password(&password, hash);
        }
    })
    .await
    .map_err(|_| HashError::Join)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(value: &str, username: &str) -> Result<(), PasswordPolicyError> {
        validate_password(&Password::new(value), username)
    }

    #[test]
    fn nfr_001_accepts_long_passphrases_without_composition_rules() {
        assert_eq!(check("correct mango ladder sky", "jdelacruz"), Ok(()));
        assert_eq!(check("tamarind-orbit-7-lantern", "jdelacruz"), Ok(()));
        assert_eq!(check("ñandú café pájaro", "jdelacruz"), Ok(()));
    }

    #[test]
    fn nfr_001_enforces_length_floor_and_cap_in_code_points() {
        assert_eq!(
            check("short-pass1", "op"),
            Err(PasswordPolicyError::TooShort)
        );
        assert_eq!(
            check(&"x7k".repeat(43), "op"),
            Err(PasswordPolicyError::TooLong)
        );
        // Twelve multi-byte characters meet the floor.
        assert_eq!(check("ñáéíóúüçàèìò", "op"), Ok(()));
    }

    #[test]
    fn nfr_001_rejects_whitespace_username_context_and_common_passwords() {
        assert_eq!(
            check("              ", "op"),
            Err(PasswordPolicyError::Blank)
        );
        assert_eq!(
            check("my-JDelaCruz-pass", "jdelacruz"),
            Err(PasswordPolicyError::ContainsUsername)
        );
        assert_eq!(
            check("facerecog-rocks-2026", "op"),
            Err(PasswordPolicyError::ContainsContextWord)
        );
        for common in [
            "Password1234!",
            "qwerty!!2024##",
            "1qaz2wsx3edc",
            "Welcome2026!!",
        ] {
            assert_eq!(
                check(common, "op"),
                Err(PasswordPolicyError::Common),
                "{common}"
            );
        }
    }

    #[test]
    fn nfr_001_rejects_repeated_and_sequential_patterns() {
        for pattern in [
            "aaaaaaaaaaaa",
            "abababababab",
            "xyz1xyz1xyz1",
            "123456789012",
            "lkjihgfedcba",
        ] {
            assert_eq!(
                check(pattern, "op"),
                Err(PasswordPolicyError::Pattern),
                "{pattern}"
            );
        }
    }

    #[test]
    fn nfr_001_debug_and_errors_never_show_the_password() {
        let password = Password::new("tamarind-orbit-7-lantern");
        assert!(!format!("{password:?}").contains("tamarind"));
        let err = check("tamarind", "op").unwrap_err();
        assert!(!err.to_string().contains("tamarind"));
    }

    #[test]
    fn nfr_001_hashes_are_salted_argon2id_and_verify() {
        let password = Password::new("tamarind-orbit-7-lantern");
        let first = hash_password(&password).unwrap();
        let second = hash_password(&password).unwrap();
        assert!(first.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"));
        assert_ne!(first, second);
        assert!(!first.contains("tamarind"));
        assert!(verify_password(&password, &first));
        assert!(!verify_password(
            &Password::new("tamarind-orbit-7-lanterns"),
            &first
        ));
        assert!(!verify_password(&password, "not-a-phc-string"));
    }
}
