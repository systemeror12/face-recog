//! Server-side role-based access control (NFR-002).
//!
//! Every `Operator` starts from the [`Permission`]s of their [`RolePreset`]
//! and may carry per-`Operator` toggles in `operators.permissions`, a JSON
//! object such as `{"kiosk.activate": false, "reports.export": true}`. A
//! `true` toggle grants a permission the preset lacks, `false` revokes one it
//! has, and a missing key keeps the preset default.
//!
//! Three rules sit on top of that:
//!
//! - `Admin` is the full-privilege preset. It always holds every permission
//!   and ignores toggles, so no toggle can strip an `Admin` of operator
//!   management and leave the install without one.
//! - [`Permission::is_admin_only`] permissions (operator management, security
//!   and system settings, the `Audit Log`, the live dashboard feed) are never
//!   granted to `Registrar` or `Guard`, whatever the toggles say (FR-002).
//! - A `Kiosk` session only carries [`Permission::is_kiosk_scoped`]
//!   permissions, so a signed-in `Kiosk` browser cannot reach dashboard
//!   routes even when an `Admin` activated it.
//!
//! Sessions resolve their permissions from the database on every request
//! (see [`super::session::validate`]), so a toggle change applies to the very
//! next call. Handlers declare what they need with the [`Require`] extractor,
//! for example `Require(session, _): Require<perm::OperatorsManage>`, and get
//! HTTP 401 without a session or HTTP 403 without the permission. Handlers
//! whose check depends on request data call [`AuthSession::require`].

use std::collections::BTreeMap;
use std::fmt;
use std::marker::PhantomData;

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use serde::{Serialize, Serializer};
use serde_json::{Value, json};
use sqlx::{PgConnection, PgPool};
use uuid::Uuid;

use super::RolePreset;
use super::session::{AuthSession, SessionKind};
use crate::app::AppState;
use crate::audit::{self, AuditActor, AuditEntry, AuditError};
use crate::error::AppError;

/// One grantable capability. The stable key (see [`Permission::key`]) is what
/// `operators.permissions` and the API use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Permission {
    /// Manage `Person` records and `Placements`.
    PeopleManage,
    /// Review and correct `Attendance Records`, including archived ones.
    AttendanceManage,
    /// Generate and export `Reports`.
    ReportsExport,
    /// Activate (or take over) a named `Kiosk` from the dashboard.
    KioskActivate,
    /// Exit `Kiosk` fullscreen, switch `Kiosk` mode, and unlock the Guard rail
    /// of an `Unattended` `Kiosk` (after re-authentication).
    KioskControl,
    /// Guard Undo of a just-logged `Attendance Record`.
    KioskUndo,
    /// `Manual Check-In` fallback at a `Kiosk`.
    KioskManualCheckIn,
    /// Walk-in `Visitor` registration at a `Kiosk`.
    KioskVisitorRegister,
    /// Read the `Kiosk` recognition, cooldown, undo, photo, and rollover
    /// settings.
    SettingsKioskView,
    /// Change the `Kiosk` recognition, cooldown, undo, photo, and rollover
    /// settings. Admin only.
    SettingsKioskManage,
    /// Change the `Institution Profile`, including the DepEd DO 003 checklist.
    /// Admin only.
    SettingsInstitutionManage,
    /// Manage `Operator` accounts, permissions, and lockouts. Admin only.
    OperatorsManage,
    /// Read the `Audit Log`. Admin only.
    AuditView,
    /// Subscribe to the live `Admin` dashboard feed and read its snapshot
    /// (today's `Attendance Records`, present headcount, spoof alerts, and
    /// parked offline sync exceptions). Admin only (FR-008).
    RealtimeView,
}

impl Permission {
    /// Every permission, in stable catalog order.
    pub const ALL: [Permission; 14] = [
        Self::PeopleManage,
        Self::AttendanceManage,
        Self::ReportsExport,
        Self::KioskActivate,
        Self::KioskControl,
        Self::KioskUndo,
        Self::KioskManualCheckIn,
        Self::KioskVisitorRegister,
        Self::SettingsKioskView,
        Self::SettingsKioskManage,
        Self::SettingsInstitutionManage,
        Self::OperatorsManage,
        Self::AuditView,
        Self::RealtimeView,
    ];

    /// Stable key stored in `operators.permissions` and sent over the API.
    pub const fn key(self) -> &'static str {
        match self {
            Self::PeopleManage => "people.manage",
            Self::AttendanceManage => "attendance.manage",
            Self::ReportsExport => "reports.export",
            Self::KioskActivate => "kiosk.activate",
            Self::KioskControl => "kiosk.control",
            Self::KioskUndo => "kiosk.undo",
            Self::KioskManualCheckIn => "kiosk.manual_check_in",
            Self::KioskVisitorRegister => "kiosk.visitor_register",
            Self::SettingsKioskView => "settings.kiosk.view",
            Self::SettingsKioskManage => "settings.kiosk.manage",
            Self::SettingsInstitutionManage => "settings.institution.manage",
            Self::OperatorsManage => "operators.manage",
            Self::AuditView => "audit.view",
            Self::RealtimeView => "realtime.view",
        }
    }

    /// Looks a permission up by its stable key.
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.key() == key)
    }

    /// Only the `Admin` preset may hold this permission.
    pub const fn is_admin_only(self) -> bool {
        matches!(
            self,
            Self::SettingsKioskManage
                | Self::SettingsInstitutionManage
                | Self::OperatorsManage
                | Self::AuditView
                | Self::RealtimeView
        )
    }

    /// A `Kiosk` session may use this permission. Everything else needs a
    /// dashboard session.
    pub const fn is_kiosk_scoped(self) -> bool {
        matches!(
            self,
            Self::KioskControl
                | Self::KioskUndo
                | Self::KioskManualCheckIn
                | Self::KioskVisitorRegister
                | Self::SettingsKioskView
        )
    }

    const fn bit(self) -> u32 {
        1 << self as u32
    }
}

impl fmt::Display for Permission {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.key())
    }
}

impl Serialize for Permission {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.key())
    }
}

// `PermissionSet` is a `u32` bitset.
const _: () = assert!(Permission::ALL.len() <= 32);

/// A set of [`Permission`]s. Serializes as a sorted list of keys.
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct PermissionSet(u32);

impl PermissionSet {
    pub const fn empty() -> Self {
        Self(0)
    }

    pub fn all() -> Self {
        Permission::ALL.into_iter().collect()
    }

    pub const fn contains(self, permission: Permission) -> bool {
        self.0 & permission.bit() != 0
    }

    pub fn insert(&mut self, permission: Permission) {
        self.0 |= permission.bit();
    }

    pub fn remove(&mut self, permission: Permission) {
        self.0 &= !permission.bit();
    }

    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Members in catalog order.
    pub fn iter(self) -> impl Iterator<Item = Permission> {
        Permission::ALL
            .into_iter()
            .filter(move |p| self.contains(*p))
    }

    /// Keeps only the members `pred` accepts.
    pub fn filter(self, pred: impl Fn(Permission) -> bool) -> Self {
        self.iter().filter(|p| pred(*p)).collect()
    }
}

impl FromIterator<Permission> for PermissionSet {
    fn from_iter<I: IntoIterator<Item = Permission>>(iter: I) -> Self {
        let mut set = Self::empty();
        for permission in iter {
            set.insert(permission);
        }
        set
    }
}

impl fmt::Debug for PermissionSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_set()
            .entries(self.iter().map(Permission::key))
            .finish()
    }
}

impl Serialize for PermissionSet {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut keys: Vec<&str> = self.iter().map(Permission::key).collect();
        keys.sort_unstable();
        serializer.collect_seq(keys)
    }
}

impl RolePreset {
    /// Permissions this preset holds before any per-`Operator` toggle.
    pub fn default_permissions(self) -> PermissionSet {
        use Permission::*;
        match self {
            Self::Admin => PermissionSet::all(),
            Self::Registrar => [PeopleManage, AttendanceManage, ReportsExport]
                .into_iter()
                .collect(),
            Self::Guard => [
                KioskActivate,
                KioskControl,
                KioskUndo,
                KioskManualCheckIn,
                KioskVisitorRegister,
                SettingsKioskView,
            ]
            .into_iter()
            .collect(),
        }
    }

    /// Whether a toggle may grant `permission` to this preset.
    pub fn may_hold(self, permission: Permission) -> bool {
        self == Self::Admin || !permission.is_admin_only()
    }
}

/// Per-`Operator` permission toggles (`operators.permissions`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PermissionOverrides(BTreeMap<Permission, bool>);

/// Why a toggle update was rejected. Messages are safe to show to clients.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PermissionUpdateError {
    #[error("unknown permission")]
    UnknownPermission,
    #[error("Admin permissions are fixed and cannot be toggled")]
    AdminPermissionsFixed,
    #[error("permission {0} can only be held by an Admin")]
    AdminOnly(Permission),
}

impl PermissionUpdateError {
    /// Static client message for [`AppError::Validation`].
    pub fn client_message(self) -> &'static str {
        match self {
            Self::UnknownPermission => "Unknown permission key.",
            Self::AdminPermissionsFixed => "Admin permissions are fixed and cannot be toggled.",
            Self::AdminOnly(_) => "That permission can only be held by an Admin.",
        }
    }
}

impl From<PermissionUpdateError> for AppError {
    fn from(err: PermissionUpdateError) -> Self {
        AppError::Validation(err.client_message())
    }
}

impl PermissionOverrides {
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets `permission` to `granted`, replacing any earlier toggle.
    pub fn set(&mut self, permission: Permission, granted: bool) -> &mut Self {
        self.0.insert(permission, granted);
        self
    }

    pub fn get(&self, permission: Permission) -> Option<bool> {
        self.0.get(&permission).copied()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = (Permission, bool)> + '_ {
        self.0.iter().map(|(p, granted)| (*p, *granted))
    }

    /// Reads stored toggles. Unknown keys and non-boolean values are skipped,
    /// so an older server never fails on a newer catalog.
    pub fn from_stored(value: &Value) -> Self {
        let mut overrides = Self::new();
        if let Some(object) = value.as_object() {
            for (key, granted) in object {
                match (Permission::from_key(key), granted.as_bool()) {
                    (Some(permission), Some(granted)) => {
                        overrides.set(permission, granted);
                    }
                    _ => {
                        tracing::debug!("ignoring unknown or malformed operator permission toggle")
                    }
                }
            }
        }
        overrides
    }

    /// Parses toggles sent by an `Admin`, rejecting unknown keys.
    pub fn from_request(toggles: &BTreeMap<String, bool>) -> Result<Self, PermissionUpdateError> {
        let mut overrides = Self::new();
        for (key, granted) in toggles {
            let permission =
                Permission::from_key(key).ok_or(PermissionUpdateError::UnknownPermission)?;
            overrides.set(permission, *granted);
        }
        Ok(overrides)
    }

    /// Checks that these toggles are allowed on an `Operator` with `preset`.
    pub fn validate_for(&self, preset: RolePreset) -> Result<(), PermissionUpdateError> {
        if preset == RolePreset::Admin {
            return if self.is_empty() {
                Ok(())
            } else {
                Err(PermissionUpdateError::AdminPermissionsFixed)
            };
        }
        match self
            .iter()
            .find(|(p, granted)| *granted && !preset.may_hold(*p))
        {
            Some((permission, _)) => Err(PermissionUpdateError::AdminOnly(permission)),
            None => Ok(()),
        }
    }

    /// JSON object stored in `operators.permissions`.
    pub fn to_value(&self) -> Value {
        Value::Object(
            self.iter()
                .map(|(p, granted)| (p.key().to_owned(), Value::Bool(granted)))
                .collect(),
        )
    }
}

impl Serialize for PermissionOverrides {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_map(self.iter().map(|(p, granted)| (p.key(), granted)))
    }
}

/// Permissions an `Operator` holds: the preset defaults with toggles applied,
/// minus anything the preset may never hold. `Admin` ignores toggles.
pub fn resolve(preset: RolePreset, overrides: &PermissionOverrides) -> PermissionSet {
    if preset == RolePreset::Admin {
        return PermissionSet::all();
    }
    let mut set = preset.default_permissions();
    for (permission, granted) in overrides.iter() {
        if granted {
            set.insert(permission);
        } else {
            set.remove(permission);
        }
    }
    set.filter(|p| preset.may_hold(p))
}

/// Narrows an `Operator`'s permissions to what a session of `kind` may use.
pub fn for_session(permissions: PermissionSet, kind: SessionKind) -> PermissionSet {
    match kind {
        SessionKind::Dashboard => permissions,
        SessionKind::Kiosk(_) => permissions.filter(Permission::is_kiosk_scoped),
    }
}

/// An `Operator`'s stored toggles and the permissions they resolve to, as
/// shown to an `Admin`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OperatorPermissions {
    pub operator_id: Uuid,
    pub role_preset: RolePreset,
    /// Stored per-`Operator` toggles.
    pub overrides: PermissionOverrides,
    /// Effective permissions in a dashboard session.
    pub permissions: PermissionSet,
}

impl OperatorPermissions {
    fn from_row(operator_id: Uuid, role_preset: &str, stored: &Value) -> Option<Self> {
        let role_preset = RolePreset::from_db(role_preset)?;
        let overrides = PermissionOverrides::from_stored(stored);
        Some(Self {
            operator_id,
            role_preset,
            permissions: resolve(role_preset, &overrides),
            overrides,
        })
    }

    fn audit_state(&self) -> Value {
        json!({ "overrides": self.overrides, "permissions": self.permissions })
    }
}

/// Reads the toggles and effective permissions of `operator_id`.
pub async fn load(
    conn: &mut PgConnection,
    operator_id: Uuid,
) -> Result<Option<OperatorPermissions>, sqlx::Error> {
    let row: Option<(String, Value)> =
        sqlx::query_as("SELECT role_preset, permissions FROM operators WHERE id = $1")
            .bind(operator_id)
            .fetch_optional(&mut *conn)
            .await?;
    Ok(row
        .and_then(|(preset, stored)| OperatorPermissions::from_row(operator_id, &preset, &stored)))
}

/// Errors from [`set_overrides`].
#[derive(Debug, thiserror::Error)]
pub enum PermissionChangeError {
    #[error("permission change reason must not be blank")]
    BlankReason,
    #[error("operator not found")]
    NotFound,
    #[error("permission change rejected: {0}")]
    Invalid(#[from] PermissionUpdateError),
    #[error("permission change audit failed: {0}")]
    Audit(#[from] AuditError),
    #[error("permission change database error: {0}")]
    Database(#[from] sqlx::Error),
}

impl From<PermissionChangeError> for AppError {
    fn from(err: PermissionChangeError) -> Self {
        match err {
            PermissionChangeError::BlankReason => {
                AppError::Validation("A non-empty reason is required.")
            }
            PermissionChangeError::NotFound => AppError::NotFound,
            PermissionChangeError::Invalid(err) => err.into(),
            PermissionChangeError::Audit(err) => AppError::Internal(err.into()),
            PermissionChangeError::Database(err) => AppError::Database(err),
        }
    }
}

/// Replaces every toggle of `target_id` with `overrides` on behalf of
/// `actor_id`, and appends an `operator.permissions_update` `Audit Log` entry
/// with the before and after toggles and effective permissions in the same
/// transaction. The target's next request sees the change.
pub async fn set_overrides(
    pool: &PgPool,
    actor_id: Uuid,
    target_id: Uuid,
    overrides: &PermissionOverrides,
    reason: &str,
) -> Result<OperatorPermissions, PermissionChangeError> {
    if reason.trim().is_empty() {
        return Err(PermissionChangeError::BlankReason);
    }

    let mut tx = pool.begin().await?;
    let row: Option<(String, Value)> =
        sqlx::query_as("SELECT role_preset, permissions FROM operators WHERE id = $1 FOR UPDATE")
            .bind(target_id)
            .fetch_optional(&mut *tx)
            .await?;
    let before = row
        .and_then(|(preset, stored)| OperatorPermissions::from_row(target_id, &preset, &stored))
        .ok_or(PermissionChangeError::NotFound)?;
    overrides.validate_for(before.role_preset)?;

    sqlx::query("UPDATE operators SET permissions = $2 WHERE id = $1")
        .bind(target_id)
        .bind(overrides.to_value())
        .execute(&mut *tx)
        .await?;
    let after = OperatorPermissions {
        operator_id: target_id,
        role_preset: before.role_preset,
        overrides: overrides.clone(),
        permissions: resolve(before.role_preset, overrides),
    };

    audit::append(
        &mut tx,
        &AuditEntry::new(
            AuditActor::Operator(actor_id),
            "operator.permissions_update",
            "operator",
            reason,
        )
        .entity_id(target_id.to_string())
        .before(before.audit_state())
        .after(after.audit_state()),
    )
    .await?;
    tx.commit().await?;

    tracing::info!(%actor_id, %target_id, "operator permissions updated");
    Ok(after)
}

impl AuthSession {
    /// Whether this session may use `permission`.
    pub fn can(&self, permission: Permission) -> bool {
        self.permissions.contains(permission)
    }

    /// HTTP 403 unless this session may use `permission`.
    pub fn require(&self, permission: Permission) -> Result<(), AppError> {
        if self.can(permission) {
            Ok(())
        } else {
            tracing::info!(
                operator_id = %self.operator.id,
                permission = permission.key(),
                "permission denied"
            );
            Err(AppError::Forbidden)
        }
    }
}

/// Type-level name of a [`Permission`], for use with [`Require`].
pub trait RequiredPermission: Send + Sync + 'static {
    const PERMISSION: Permission;
}

/// Marker types for [`Require`], one per [`Permission`].
pub mod perm {
    use super::{Permission, RequiredPermission};

    macro_rules! markers {
        ($($name:ident),* $(,)?) => {$(
            #[doc = concat!("Requires [`Permission::", stringify!($name), "`].")]
            #[derive(Debug, Clone, Copy)]
            pub struct $name;
            impl RequiredPermission for $name {
                const PERMISSION: Permission = Permission::$name;
            }
        )*};
    }

    markers!(
        PeopleManage,
        AttendanceManage,
        ReportsExport,
        KioskActivate,
        KioskControl,
        KioskUndo,
        KioskManualCheckIn,
        KioskVisitorRegister,
        SettingsKioskView,
        SettingsKioskManage,
        SettingsInstitutionManage,
        OperatorsManage,
        AuditView,
        RealtimeView,
    );
}

/// Extractor that validates the session cookie and requires `P`'s permission.
///
/// Rejects with HTTP 401 when there is no live session and HTTP 403 when the
/// session lacks the permission. Use it as a handler argument:
/// `Require(session, _): Require<perm::SettingsKioskManage>`.
#[derive(Debug, Clone)]
pub struct Require<P: RequiredPermission>(pub AuthSession, pub PhantomData<P>);

impl<P: RequiredPermission> Require<P> {
    pub fn into_session(self) -> AuthSession {
        self.0
    }
}

impl<P: RequiredPermission> std::ops::Deref for Require<P> {
    type Target = AuthSession;

    fn deref(&self) -> &AuthSession {
        &self.0
    }
}

impl<P: RequiredPermission> FromRequestParts<AppState> for Require<P> {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let session = AuthSession::from_request_parts(parts, state).await?;
        session.require(P::PERMISSION)?;
        Ok(Self(session, PhantomData))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use uuid::Uuid;

    #[test]
    fn nfr_002_catalog_keys_are_unique_and_round_trip() {
        let mut keys: Vec<&str> = Permission::ALL.iter().map(|p| p.key()).collect();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), Permission::ALL.len());
        for permission in Permission::ALL {
            assert_eq!(Permission::from_key(permission.key()), Some(permission));
        }
        assert_eq!(Permission::from_key("kiosk.unknown"), None);
    }

    #[test]
    fn nfr_002_presets_match_the_glossary_roles() {
        let admin = RolePreset::Admin.default_permissions();
        assert_eq!(admin, PermissionSet::all());

        let registrar = RolePreset::Registrar.default_permissions();
        assert!(registrar.contains(Permission::PeopleManage));
        assert!(registrar.contains(Permission::ReportsExport));
        assert!(!registrar.contains(Permission::KioskActivate));
        assert!(!registrar.contains(Permission::SettingsKioskManage));
        assert!(!registrar.contains(Permission::OperatorsManage));

        let guard = RolePreset::Guard.default_permissions();
        assert!(guard.contains(Permission::KioskActivate));
        assert!(guard.contains(Permission::KioskManualCheckIn));
        assert!(guard.contains(Permission::SettingsKioskView));
        assert!(!guard.contains(Permission::SettingsKioskManage));
        assert!(!guard.contains(Permission::PeopleManage));

        for preset in [RolePreset::Registrar, RolePreset::Guard] {
            assert!(
                preset
                    .default_permissions()
                    .iter()
                    .all(|p| !p.is_admin_only())
            );
        }
    }

    #[test]
    fn nfr_002_toggles_grant_and_revoke_but_never_admin_only_permissions() {
        let mut overrides = PermissionOverrides::new();
        overrides
            .set(Permission::KioskActivate, false)
            .set(Permission::ReportsExport, true)
            .set(Permission::OperatorsManage, true);
        let guard = resolve(RolePreset::Guard, &overrides);
        assert!(!guard.contains(Permission::KioskActivate));
        assert!(guard.contains(Permission::KioskUndo));
        assert!(guard.contains(Permission::ReportsExport));
        assert!(!guard.contains(Permission::OperatorsManage));

        // Admin ignores toggles and keeps every permission.
        let mut revoke = PermissionOverrides::new();
        revoke.set(Permission::OperatorsManage, false);
        assert_eq!(resolve(RolePreset::Admin, &revoke), PermissionSet::all());
    }

    #[test]
    fn nfr_002_update_validation_rejects_admin_targets_and_admin_only_grants() {
        let mut grant = PermissionOverrides::new();
        grant.set(Permission::SettingsKioskManage, true);
        assert_eq!(
            grant.validate_for(RolePreset::Guard),
            Err(PermissionUpdateError::AdminOnly(
                Permission::SettingsKioskManage
            ))
        );
        assert_eq!(
            grant.validate_for(RolePreset::Admin),
            Err(PermissionUpdateError::AdminPermissionsFixed)
        );
        assert_eq!(
            PermissionOverrides::new().validate_for(RolePreset::Admin),
            Ok(())
        );

        let mut revoke = PermissionOverrides::new();
        revoke
            .set(Permission::SettingsKioskManage, false)
            .set(Permission::KioskUndo, false);
        assert_eq!(revoke.validate_for(RolePreset::Guard), Ok(()));

        let unknown = BTreeMap::from([("kiosk.fly".to_owned(), true)]);
        assert_eq!(
            PermissionOverrides::from_request(&unknown),
            Err(PermissionUpdateError::UnknownPermission)
        );
    }

    #[test]
    fn nfr_002_stored_toggles_round_trip_and_skip_unknown_keys() {
        let stored = json!({
            "kiosk.activate": false,
            "reports.export": true,
            "future.permission": true,
            "kiosk.undo": "yes"
        });
        let overrides = PermissionOverrides::from_stored(&stored);
        assert_eq!(overrides.get(Permission::KioskActivate), Some(false));
        assert_eq!(overrides.get(Permission::ReportsExport), Some(true));
        assert_eq!(overrides.get(Permission::KioskUndo), None);
        assert_eq!(
            overrides.to_value(),
            json!({ "kiosk.activate": false, "reports.export": true })
        );
        assert_eq!(
            PermissionOverrides::from_stored(&json!([])),
            PermissionOverrides::new()
        );
    }

    #[test]
    fn nfr_002_kiosk_sessions_only_carry_kiosk_scoped_permissions() {
        let admin = PermissionSet::all();
        let kiosk = for_session(admin, SessionKind::Kiosk(Uuid::nil()));
        assert!(kiosk.contains(Permission::KioskControl));
        assert!(kiosk.contains(Permission::SettingsKioskView));
        assert!(!kiosk.contains(Permission::KioskActivate));
        assert!(!kiosk.contains(Permission::SettingsKioskManage));
        assert!(!kiosk.contains(Permission::OperatorsManage));
        assert_eq!(for_session(admin, SessionKind::Dashboard), admin);
    }

    #[test]
    fn nfr_002_permission_set_serializes_as_sorted_keys() {
        let set: PermissionSet = [Permission::ReportsExport, Permission::KioskUndo]
            .into_iter()
            .collect();
        assert_eq!(
            serde_json::to_value(set).unwrap(),
            json!(["kiosk.undo", "reports.export"])
        );
        assert_eq!(format!("{set:?}"), r#"{"reports.export", "kiosk.undo"}"#);
    }
}
