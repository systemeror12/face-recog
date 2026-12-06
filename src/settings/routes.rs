//! HTTP routes for `Kiosk` settings and the DepEd DO 003 checklist (FR-001,
//! FR-002, NFR-002, NFR-005, NFR-006).
//!
//! - `GET /api/settings/kiosk`: current [`KioskSettingsView`]. Needs
//!   `settings.kiosk.view` (`Guard`, `Admin`, and `Kiosk` sessions).
//! - `PATCH /api/settings/kiosk`: `{changes, reason}` with a partial
//!   [`KioskSettingsPatch`]. Needs `settings.kiosk.manage` (`Admin` in a
//!   dashboard session). Audited.
//! - `GET /api/settings/compliance/do003`: the checklist and gate toggle.
//!   Needs `settings.institution.manage` (`Admin`).
//! - `PATCH /api/settings/compliance/do003`: `{gate_enforced?, items?,
//!   reason}` (see [`Do003Patch`]). Needs `settings.institution.manage`.
//!   Audited.
//!
//! Invalid values and blank reasons answer HTTP 422 `validation`. A missing
//! session answers 401 and a missing permission 403.

use std::collections::BTreeMap;

use axum::extract::State;
use axum::routing::get;
use axum::{Json, Router};
use serde::Deserialize;

use super::compliance::{self, AttestationInput, Do003Compliance, Do003Patch};
use super::kiosk_settings::{self, KioskSettingsPatch, KioskSettingsView};
use crate::app::AppState;
use crate::auth::{Require, perm};
use crate::error::AppError;

/// Path of the `Kiosk` settings resource.
pub const KIOSK_SETTINGS_PATH: &str = "/api/settings/kiosk";

/// Routes mounted under the application router.
pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            KIOSK_SETTINGS_PATH,
            get(get_kiosk_settings).patch(update_kiosk_settings),
        )
        .route(
            compliance::CHECKLIST_PATH,
            get(get_do003).patch(update_do003),
        )
}

async fn get_kiosk_settings(
    State(state): State<AppState>,
    _viewer: Require<perm::SettingsKioskView>,
) -> Result<Json<KioskSettingsView>, AppError> {
    let mut conn = state.pool.acquire().await?;
    Ok(Json(kiosk_settings::load(&mut conn).await?))
}

/// `Kiosk` settings update body.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateKioskSettingsRequest {
    pub changes: KioskSettingsPatch,
    pub reason: String,
}

async fn update_kiosk_settings(
    State(state): State<AppState>,
    Require(admin, _): Require<perm::SettingsKioskManage>,
    Json(body): Json<UpdateKioskSettingsRequest>,
) -> Result<Json<KioskSettingsView>, AppError> {
    let updated =
        kiosk_settings::update(&state.pool, admin.operator.id, &body.changes, &body.reason).await?;
    Ok(Json(updated))
}

async fn get_do003(
    State(state): State<AppState>,
    _admin: Require<perm::SettingsInstitutionManage>,
) -> Result<Json<Do003Compliance>, AppError> {
    let mut conn = state.pool.acquire().await?;
    Ok(Json(compliance::load(&mut conn).await?))
}

/// DO 003 checklist update body.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateDo003Request {
    #[serde(default)]
    pub gate_enforced: Option<bool>,
    #[serde(default)]
    pub items: BTreeMap<String, Option<AttestationInput>>,
    pub reason: String,
}

async fn update_do003(
    State(state): State<AppState>,
    Require(admin, _): Require<perm::SettingsInstitutionManage>,
    Json(body): Json<UpdateDo003Request>,
) -> Result<Json<Do003Compliance>, AppError> {
    let patch = Do003Patch {
        gate_enforced: body.gate_enforced,
        items: body.items,
    };
    let updated = compliance::update(&state.pool, admin.operator.id, &patch, &body.reason).await?;
    Ok(Json(updated))
}
