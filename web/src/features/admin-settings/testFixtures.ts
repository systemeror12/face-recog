import type { ComplianceItemView, ComplianceStatus } from "./complianceApi.ts";
import type { KioskSettingsView } from "./kioskSettingsApi.ts";
import type { OperatorListItem } from "./operatorsApi.ts";

/** Fictional admin-settings data for tests. No real people or devices. */
export function kioskSettingsFixture(overrides: Partial<KioskSettingsView> = {}): KioskSettingsView {
  return {
    recognition_similarity_threshold: 0.6,
    anti_spoof_threshold: 0.5,
    stability_lock_ms: 750,
    scan_cooldown_seconds: 60,
    undo_window_seconds: 30,
    kiosk_photo_display: true,
    day_rollover_time: "04:00",
    school_timezone: "Asia/Manila",
    visitor_biometric_retention_days: 30,
    scan_event_retention_days: 90,
    updated_at: "2026-12-01T00:00:00Z",
    updated_by_operator_id: null,
    ...overrides,
  };
}

const ITEM_LABELS: Array<[ComplianceItemView["item"], string]> = [
  ["pia_completed", "Privacy Impact Assessment completed"],
  ["ai_registry_logged", "DepEd AI Registry logged"],
  ["privacy_notice_opt_out_active", "RA 10173 privacy notice and non-biometric opt-out active"],
  ["human_oversight_attested", "Human oversight attested"],
];

/** A checklist with the first `attested` items done. */
export function complianceFixture(attested = 2, gateEnforced = true): ComplianceStatus {
  const items = ITEM_LABELS.map(([item, label], index): ComplianceItemView => {
    const done = index < attested;
    return {
      item,
      label,
      complete: done,
      attestation: done
        ? {
            date: "2026-11-18",
            reference: `REF-${index + 1}`,
            attested_by_operator_id: "00000000-0000-4000-8000-000000000005",
            attested_at: "2026-11-18T01:00:00Z",
          }
        : null,
    };
  });
  const incomplete = items.filter((item) => !item.complete).map((item) => item.item);
  return {
    gate_enforced: gateEnforced,
    complete: incomplete.length === 0,
    gate_passes: !gateEnforced || incomplete.length === 0,
    items,
    incomplete_items: incomplete,
    updated_at: "2026-12-01T00:00:00Z",
    updated_by_operator_id: null,
  };
}

export function operatorFixture(overrides: Partial<OperatorListItem> = {}): OperatorListItem {
  return {
    id: "20000000-0000-4000-8000-000000000001",
    username: "guard.two",
    display_name: "Gray Guard",
    role_preset: "guard",
    last_login_at: null,
    is_active: true,
    has_pin: false,
    failed_login_attempts: 0,
    lockout_tier: 0,
    locked_until: null,
    retry_after_secs: null,
    overrides: {},
    permissions: [
      "kiosk.activate",
      "kiosk.control",
      "kiosk.manual_check_in",
      "kiosk.undo",
      "kiosk.visitor_register",
      "settings.kiosk.view",
    ],
    ...overrides,
  };
}
