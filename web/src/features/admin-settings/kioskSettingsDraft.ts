import type { ChangeLine } from "./changes.ts";
import type { KioskSettings, KioskSettingsPatch } from "./kioskSettingsApi.ts";
import {
  type DraftValue,
  type FieldSpec,
  formatSettingValue,
  parseDraftValue,
  SETTING_FIELDS,
  type SettingKey,
  type SettingValue,
  toDraftValue,
} from "./kioskSettingsFields.ts";

/** Control values the `Admin` has touched, keyed by setting. */
export type KioskSettingsDraft = Partial<Record<SettingKey, DraftValue>>;

export interface FieldState {
  field: FieldSpec;
  /** What the control shows. */
  raw: DraftValue;
  saved: SettingValue;
  /** Touched and different from the saved value, or not valid yet. */
  changed: boolean;
  error: string | null;
  /** The parsed value, when valid. */
  value: SettingValue | null;
}

/** Every field's state for the saved settings and the current draft. */
export function describeDraft(saved: KioskSettings, draft: KioskSettingsDraft): FieldState[] {
  return SETTING_FIELDS.map((field) => {
    const savedValue = saved[field.key];
    const raw = draft[field.key];
    if (raw === undefined) {
      return {
        field,
        raw: toDraftValue(field, savedValue),
        saved: savedValue,
        changed: false,
        error: null,
        value: savedValue,
      };
    }
    const parsed = parseDraftValue(field, raw);
    return {
      field,
      raw,
      saved: savedValue,
      changed: !parsed.ok || parsed.value !== savedValue,
      error: parsed.ok ? null : parsed.error,
      value: parsed.ok ? parsed.value : null,
    };
  });
}

/** Old value -> new value lines for the changed fields. */
export function draftChanges(fields: FieldState[]): ChangeLine[] {
  return fields
    .filter((state) => state.changed && state.value !== null)
    .map((state) => ({
      label: state.field.label,
      before: formatSettingValue(state.field, state.saved),
      after: formatSettingValue(state.field, state.value as SettingValue),
    }));
}

/** The `PATCH /api/settings/kiosk` `changes` object for the changed fields. */
export function draftPatch(fields: FieldState[]): KioskSettingsPatch {
  const patch: Record<string, SettingValue> = {};
  for (const state of fields) {
    if (state.changed && state.value !== null) {
      patch[state.field.key] = state.value;
    }
  }
  return patch as KioskSettingsPatch;
}
