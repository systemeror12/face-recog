import { useQuery } from "@tanstack/react-query";

import { apiFetch } from "../../lib/api.ts";

/** `Kiosk` settings (`src/settings/kiosk_settings.rs`, FR-002). */
export interface KioskSettings {
  recognition_similarity_threshold: number;
  anti_spoof_threshold: number;
  stability_lock_ms: number;
  scan_cooldown_seconds: number;
  undo_window_seconds: number;
  kiosk_photo_display: boolean;
  /** `HH:MM`, 24-hour. */
  day_rollover_time: string;
  /** IANA time zone name, such as `Asia/Manila`. */
  school_timezone: string;
  visitor_biometric_retention_days: number;
  scan_event_retention_days: number;
}

/** Body of `GET` and `PATCH /api/settings/kiosk`. */
export interface KioskSettingsView extends KioskSettings {
  updated_at: string;
  updated_by_operator_id: string | null;
}

export type KioskSettingsPatch = Partial<KioskSettings>;

export const KIOSK_SETTINGS_PATH = "/api/settings/kiosk";
export const KIOSK_SETTINGS_QUERY_KEY = ["settings", "kiosk"] as const;

/** `GET /api/settings/kiosk`. Needs `settings.kiosk.view`. */
export function useKioskSettings() {
  return useQuery({
    queryKey: KIOSK_SETTINGS_QUERY_KEY,
    queryFn: ({ signal }) => apiFetch<KioskSettingsView>(KIOSK_SETTINGS_PATH, { signal }),
  });
}

/** `PATCH /api/settings/kiosk`. Needs `settings.kiosk.manage`. Audited. */
export function saveKioskSettings(changes: KioskSettingsPatch, reason: string) {
  return apiFetch<KioskSettingsView>(KIOSK_SETTINGS_PATH, {
    method: "PATCH",
    json: { changes, reason },
  });
}
