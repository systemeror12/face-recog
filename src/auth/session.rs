//! PostgreSQL-backed `Operator` cookie sessions (NFR-001).
//!
//! The cookie carries 32 random bytes as hex. The `sessions` table stores
//! only their SHA-256 digest, so a database leak cannot replay a session.
//!
//! - Dashboard sessions (`Admin`, `Registrar`, `Guard` signing into the
//!   dashboard) expire after [`DASHBOARD_IDLE`] without authenticated
//!   activity, and never outlive [`DASHBOARD_ABSOLUTE`].
//! - `Kiosk` sessions stay valid for [`KIOSK_LIFETIME`] from activation and are
//!   not extended. Each `Kiosk` has at most one live session.
//!
//! Every deadline is computed with PostgreSQL `now()`, so all servers share
//! one clock.

use axum::extract::FromRequestParts;
use axum::http::{HeaderMap, HeaderValue, header, request::Parts};
use chrono::{DateTime, Utc};
use sha2::{Digest, Sha256};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use super::rbac::{self, PermissionOverrides, PermissionSet};
use super::{OperatorSummary, RolePreset};
use crate::app::AppState;
use crate::error::AppError;

/// Idle timeout for dashboard sessions.
pub const DASHBOARD_IDLE: std::time::Duration = std::time::Duration::from_secs(30 * 60);
/// Hard cap on a dashboard session, however active.
pub const DASHBOARD_ABSOLUTE: std::time::Duration = std::time::Duration::from_secs(12 * 60 * 60);
/// Lifetime of an activated `Kiosk` session.
pub const KIOSK_LIFETIME: std::time::Duration = std::time::Duration::from_secs(16 * 60 * 60);

/// Cookie name when `Secure` is on. The `__Host-` prefix makes browsers
/// refuse it unless it is `Secure`, `Path=/`, and has no `Domain`.
pub const SECURE_COOKIE_NAME: &str = "__Host-facerecog_session";
/// Cookie name for local plain-HTTP development (`COOKIE_SECURE=false`).
pub const DEV_COOKIE_NAME: &str = "facerecog_session";

const TOKEN_BYTES: usize = 32;

/// Session cookie settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CookieSettings {
    /// Adds `Secure` and the `__Host-` prefix. On by default.
    pub secure: bool,
}

impl Default for CookieSettings {
    fn default() -> Self {
        Self { secure: true }
    }
}

impl CookieSettings {
    pub fn name(self) -> &'static str {
        if self.secure {
            SECURE_COOKIE_NAME
        } else {
            DEV_COOKIE_NAME
        }
    }

    /// `Set-Cookie` value that stores `token`. Dashboard cookies end with the
    /// browser session; `Kiosk` cookies persist for [`KIOSK_LIFETIME`] so a
    /// station reload keeps its session.
    pub fn set_cookie(self, token: &SessionToken, kind: SessionKind) -> HeaderValue {
        let max_age = match kind {
            SessionKind::Dashboard => String::new(),
            SessionKind::Kiosk(_) => format!("; Max-Age={}", KIOSK_LIFETIME.as_secs()),
        };
        self.header(&format!("{}={}{max_age}", self.name(), token.to_hex()))
    }

    /// `Set-Cookie` value that deletes the session cookie.
    pub fn clear_cookie(self) -> HeaderValue {
        self.header(&format!("{}=; Max-Age=0", self.name()))
    }

    fn header(self, head: &str) -> HeaderValue {
        let secure = if self.secure { "; Secure" } else { "" };
        HeaderValue::from_str(&format!(
            "{head}; Path=/; HttpOnly; SameSite=Strict{secure}"
        ))
        .expect("cookie header is ASCII")
    }

    /// Reads this cookie's token from request headers, if well-formed.
    pub fn token_from_headers(self, headers: &HeaderMap) -> Option<SessionToken> {
        let name = self.name();
        headers
            .get_all(header::COOKIE)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .flat_map(|value| value.split(';'))
            .filter_map(|pair| pair.trim().split_once('='))
            .find(|(key, _)| *key == name)
            .and_then(|(_, value)| SessionToken::from_hex(value.trim()))
    }
}

/// A random opaque session token. `Debug` is redacted.
#[derive(Clone, PartialEq, Eq)]
pub struct SessionToken([u8; TOKEN_BYTES]);

impl SessionToken {
    /// Draws a fresh token from the operating system's CSPRNG.
    pub fn generate() -> Result<Self, getrandom::Error> {
        let mut bytes = [0u8; TOKEN_BYTES];
        getrandom::fill(&mut bytes)?;
        Ok(Self(bytes))
    }

    pub fn to_hex(&self) -> String {
        self.0.iter().map(|b| format!("{b:02x}")).collect()
    }

    pub fn from_hex(value: &str) -> Option<Self> {
        if value.len() != TOKEN_BYTES * 2 || !value.is_ascii() {
            return None;
        }
        let mut bytes = [0u8; TOKEN_BYTES];
        for (i, byte) in bytes.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&value[i * 2..i * 2 + 2], 16).ok()?;
        }
        Some(Self(bytes))
    }

    /// SHA-256 digest stored in `sessions.token_hash`.
    pub fn digest(&self) -> Vec<u8> {
        Sha256::digest(self.0).to_vec()
    }
}

impl std::fmt::Debug for SessionToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SessionToken(<redacted>)")
    }
}

/// What a session authorizes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionKind {
    Dashboard,
    /// An activated `Kiosk`, by `kiosks.id`.
    Kiosk(Uuid),
}

impl SessionKind {
    pub fn as_db_str(self) -> &'static str {
        match self {
            Self::Dashboard => "dashboard",
            Self::Kiosk(_) => "kiosk",
        }
    }

    fn kiosk_id(self) -> Option<Uuid> {
        match self {
            Self::Dashboard => None,
            Self::Kiosk(id) => Some(id),
        }
    }
}

/// A session just created, with the token to hand to the browser.
#[derive(Debug)]
pub struct NewSession {
    pub id: Uuid,
    pub token: SessionToken,
    pub kind: SessionKind,
    pub idle_expires_at: DateTime<Utc>,
    pub absolute_expires_at: DateTime<Utc>,
    /// Prior live sessions on the same `Kiosk` revoked by this one.
    pub revoked_kiosk_sessions: u64,
}

/// Errors from creating a session.
#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    #[error("could not generate a session token")]
    Random,
    #[error("kiosk not found or inactive")]
    KioskUnavailable,
    #[error("session database error: {0}")]
    Database(#[from] sqlx::Error),
}

impl From<SessionError> for AppError {
    fn from(err: SessionError) -> Self {
        match err {
            SessionError::Database(err) => AppError::Database(err),
            SessionError::KioskUnavailable => AppError::NotFound,
            SessionError::Random => AppError::Internal(anyhow::anyhow!("session token RNG failed")),
        }
    }
}

/// Creates a session for `operator_id` inside the caller's transaction.
///
/// For a `Kiosk` session, the `Kiosk` row is locked first and any unrevoked
/// session on it is revoked, so concurrent activations of one `Kiosk` queue up
/// instead of tripping `sessions_one_live_per_kiosk`. Takeover confirmation
/// and its `Audit Log` entry belong to `Kiosk` activation.
pub async fn create(
    conn: &mut PgConnection,
    operator_id: Uuid,
    kind: SessionKind,
) -> Result<NewSession, SessionError> {
    let token = SessionToken::generate().map_err(|_| SessionError::Random)?;

    let mut revoked_kiosk_sessions = 0;
    if let SessionKind::Kiosk(kiosk_id) = kind {
        let locked: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM kiosks WHERE id = $1 AND is_active FOR UPDATE")
                .bind(kiosk_id)
                .fetch_optional(&mut *conn)
                .await?;
        if locked.is_none() {
            return Err(SessionError::KioskUnavailable);
        }
        revoked_kiosk_sessions = sqlx::query(
            "UPDATE sessions SET revoked_at = now()
             WHERE kiosk_id = $1 AND revoked_at IS NULL",
        )
        .bind(kiosk_id)
        .execute(&mut *conn)
        .await?
        .rows_affected();
    }

    let (idle, absolute) = match kind {
        SessionKind::Dashboard => (DASHBOARD_IDLE, DASHBOARD_ABSOLUTE),
        SessionKind::Kiosk(_) => (KIOSK_LIFETIME, KIOSK_LIFETIME),
    };

    let (id, idle_expires_at, absolute_expires_at): (Uuid, DateTime<Utc>, DateTime<Utc>) =
        sqlx::query_as(
            "INSERT INTO sessions
                 (token_hash, operator_id, session_kind, kiosk_id,
                  idle_expires_at, absolute_expires_at)
             VALUES ($1, $2, $3, $4,
                     now() + make_interval(secs => $5),
                     now() + make_interval(secs => $6))
             RETURNING id, idle_expires_at, absolute_expires_at",
        )
        .bind(token.digest())
        .bind(operator_id)
        .bind(kind.as_db_str())
        .bind(kind.kiosk_id())
        .bind(idle.as_secs_f64())
        .bind(absolute.as_secs_f64())
        .fetch_one(&mut *conn)
        .await?;

    Ok(NewSession {
        id,
        token,
        kind,
        idle_expires_at,
        absolute_expires_at,
        revoked_kiosk_sessions,
    })
}

/// A validated session and its `Operator`.
#[derive(Debug, Clone)]
pub struct AuthSession {
    pub session_id: Uuid,
    pub kind: SessionKind,
    pub idle_expires_at: DateTime<Utc>,
    pub absolute_expires_at: DateTime<Utc>,
    pub operator: OperatorSummary,
    /// What this session may do: the `Operator`'s preset plus toggles, read
    /// fresh on every request and narrowed for `Kiosk` sessions (see
    /// [`rbac::for_session`]).
    pub permissions: PermissionSet,
    /// Whether the `Operator` has set a re-authentication PIN.
    pub has_pin: bool,
}

#[derive(sqlx::FromRow)]
struct ValidatedRow {
    session_id: Uuid,
    session_kind: String,
    kiosk_id: Option<Uuid>,
    idle_expires_at: DateTime<Utc>,
    absolute_expires_at: DateTime<Utc>,
    operator_id: Uuid,
    username: String,
    display_name: String,
    role_preset: String,
    last_login_at: Option<DateTime<Utc>>,
    permissions: serde_json::Value,
    has_pin: bool,
}

/// Validates `token` and records activity in one atomic statement.
///
/// Returns `None` when the session is unknown, revoked, idle-expired,
/// absolutely expired, or its `Operator` is inactive. A valid dashboard
/// session has its idle deadline pushed to `now() + 30m`, capped at its
/// absolute deadline. `Kiosk` deadlines never move.
///
/// Permissions are resolved from the `Operator` row in the same statement,
/// so a toggle change applies to the very next request.
pub async fn validate(
    pool: &PgPool,
    token: &SessionToken,
) -> Result<Option<AuthSession>, sqlx::Error> {
    let row: Option<ValidatedRow> = sqlx::query_as(
        "UPDATE sessions AS s
         SET last_seen_at = now(),
             idle_expires_at = CASE
                 WHEN s.session_kind = 'dashboard'
                 THEN LEAST(now() + make_interval(secs => $2), s.absolute_expires_at)
                 ELSE s.idle_expires_at
             END
         FROM operators AS o
         WHERE s.token_hash = $1
           AND o.id = s.operator_id
           AND o.is_active
           AND s.revoked_at IS NULL
           AND s.idle_expires_at > now()
           AND s.absolute_expires_at > now()
         RETURNING s.id AS session_id, s.session_kind, s.kiosk_id,
                   s.idle_expires_at, s.absolute_expires_at,
                   o.id AS operator_id, o.username, o.display_name,
                   o.role_preset, o.last_login_at, o.permissions,
                   o.pin_hash IS NOT NULL AS has_pin",
    )
    .bind(token.digest())
    .bind(DASHBOARD_IDLE.as_secs_f64())
    .fetch_optional(pool)
    .await?;

    let Some(row) = row else {
        return Ok(None);
    };
    let kind = match (row.session_kind.as_str(), row.kiosk_id) {
        ("kiosk", Some(id)) => SessionKind::Kiosk(id),
        _ => SessionKind::Dashboard,
    };
    let Some(role_preset) = RolePreset::from_db(&row.role_preset) else {
        tracing::error!(operator_id = %row.operator_id, "operator has an unknown role preset");
        return Ok(None);
    };
    let permissions = rbac::for_session(
        rbac::resolve(
            role_preset,
            &PermissionOverrides::from_stored(&row.permissions),
        ),
        kind,
    );
    Ok(Some(AuthSession {
        session_id: row.session_id,
        kind,
        permissions,
        has_pin: row.has_pin,
        idle_expires_at: row.idle_expires_at,
        absolute_expires_at: row.absolute_expires_at,
        operator: OperatorSummary {
            id: row.operator_id,
            username: row.username,
            display_name: row.display_name,
            role_preset,
            last_login_at: row.last_login_at,
        },
    }))
}

/// Revokes the session for `token`. Returns whether a live session ended.
pub async fn revoke(pool: &PgPool, token: &SessionToken) -> Result<bool, sqlx::Error> {
    let result = sqlx::query(
        "UPDATE sessions SET revoked_at = now()
         WHERE token_hash = $1 AND revoked_at IS NULL",
    )
    .bind(token.digest())
    .execute(pool)
    .await?;
    Ok(result.rows_affected() > 0)
}

/// Validates the session cookie once per request. Later extractors in the
/// same request (for example [`rbac::Require`] next to [`AuthSession`]) reuse
/// the cached result instead of touching the database again.
impl FromRequestParts<AppState> for AuthSession {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        if let Some(session) = parts.extensions.get::<AuthSession>() {
            return Ok(session.clone());
        }
        let token = state
            .cookies
            .token_from_headers(&parts.headers)
            .ok_or(AppError::Unauthorized)?;
        let session = validate(&state.pool, &token)
            .await?
            .ok_or(AppError::Unauthorized)?;
        parts.extensions.insert(session.clone());
        Ok(session)
    }
}

/// An authenticated dashboard session whose `Operator` holds the `Admin` role
/// preset. Prefer [`rbac::Require`] with a specific permission for new routes;
/// this stays for routes that are about the `Admin` preset itself.
#[derive(Debug, Clone)]
pub struct AdminSession(pub AuthSession);

impl FromRequestParts<AppState> for AdminSession {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let session = AuthSession::from_request_parts(parts, state).await?;
        if session.kind != SessionKind::Dashboard
            || session.operator.role_preset != RolePreset::Admin
        {
            return Err(AppError::Forbidden);
        }
        Ok(Self(session))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nfr_001_token_hex_round_trips_and_digest_is_32_bytes() {
        let token = SessionToken::generate().unwrap();
        let hex = token.to_hex();
        assert_eq!(hex.len(), 64);
        assert_eq!(SessionToken::from_hex(&hex), Some(token.clone()));
        assert_eq!(token.digest().len(), 32);
        assert_ne!(SessionToken::generate().unwrap(), token);
        assert!(!format!("{token:?}").contains(&hex));
        assert_eq!(SessionToken::from_hex("zz"), None);
        assert_eq!(SessionToken::from_hex(&"g".repeat(64)), None);
    }

    #[test]
    fn nfr_001_cookie_flags_are_hardened_by_default() {
        let token = SessionToken::generate().unwrap();
        let cookies = CookieSettings::default();
        let value = cookies.set_cookie(&token, SessionKind::Dashboard);
        let value = value.to_str().unwrap();
        assert!(value.starts_with("__Host-facerecog_session="));
        for flag in ["HttpOnly", "SameSite=Strict", "Secure", "Path=/"] {
            assert!(value.contains(flag), "{value}");
        }
        assert!(!value.contains("Max-Age"));

        let kiosk = cookies.set_cookie(&token, SessionKind::Kiosk(Uuid::nil()));
        assert!(kiosk.to_str().unwrap().contains("Max-Age=57600"));

        let dev = CookieSettings { secure: false }.set_cookie(&token, SessionKind::Dashboard);
        let dev = dev.to_str().unwrap();
        assert!(dev.starts_with("facerecog_session=") && !dev.contains("Secure"));
    }

    #[test]
    fn nfr_001_reads_token_from_cookie_header() {
        let token = SessionToken::generate().unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(
            header::COOKIE,
            HeaderValue::from_str(&format!(
                "theme=dark; __Host-facerecog_session={}",
                token.to_hex()
            ))
            .unwrap(),
        );
        assert_eq!(
            CookieSettings::default().token_from_headers(&headers),
            Some(token)
        );
        assert_eq!(
            CookieSettings { secure: false }.token_from_headers(&headers),
            None
        );
    }
}
