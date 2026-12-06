import type { KioskSettings } from "./kioskSettingsApi.ts";

export type SettingKey = keyof KioskSettings;
export type SettingValue = KioskSettings[SettingKey];
/** What the control holds while editing: text for inputs, a boolean for switches. */
export type DraftValue = string | boolean;

/**
 * - `threshold`: slider from 0 to 1 with a two-decimal readout.
 * - `integer`: whole-number field with a unit.
 * - `switch`, `time` (`HH:MM`), and `timezone` (IANA name).
 */
export type FieldKind = "threshold" | "integer" | "switch" | "time" | "timezone";

export interface FieldSpec {
  key: SettingKey;
  label: string;
  help: string;
  kind: FieldKind;
  /** Unit shown after an `integer` field, plural. */
  unit?: string;
  min?: number;
  max?: number;
  step?: number;
}

export interface SectionSpec {
  title: string;
  description: string;
  fields: FieldSpec[];
}

/** Ranges mirror `KioskSettings::validate` in `src/settings/kiosk_settings.rs`. */
export const SETTINGS_SECTIONS: SectionSpec[] = [
  {
    title: "Recognition",
    description: "How sure the system must be before it logs a scan.",
    fields: [
      {
        key: "recognition_similarity_threshold",
        label: "Recognition similarity threshold",
        help: "AuraFace match score a face needs before a scan is logged. Higher is stricter.",
        kind: "threshold",
        min: 0.01,
        max: 0.99,
        step: 0.01,
      },
      {
        key: "anti_spoof_threshold",
        label: "Anti-spoofing threshold",
        help: "Liveness score a face needs. Higher rejects more photo and screen attacks.",
        kind: "threshold",
        min: 0.01,
        max: 0.99,
        step: 0.01,
      },
    ],
  },
  {
    title: "Timing",
    description: "How long a face holds steady, repeat scans, and how long a Guard can take one back.",
    fields: [
      {
        key: "stability_lock_ms",
        label: "Stability lock",
        help: "How long a face must hold steady before recognition runs.",
        kind: "integer",
        unit: "ms",
        min: 500,
        max: 1000,
        step: 50,
      },
      {
        key: "scan_cooldown_seconds",
        label: "Scan cooldown",
        help: "Repeat scans by the same Person inside this window are ignored.",
        kind: "integer",
        unit: "seconds",
        min: 1,
        max: 3600,
        step: 1,
      },
      {
        key: "undo_window_seconds",
        label: "Guard Undo window",
        help: "How long a Guard can undo a just-logged Attendance Record.",
        kind: "integer",
        unit: "seconds",
        min: 1,
        max: 300,
        step: 1,
      },
    ],
  },
  {
    title: "Display and day boundary",
    description: "What the Kiosk shows, and when one school day ends.",
    fields: [
      {
        key: "kiosk_photo_display",
        label: "Show enrolled photo on Kiosk",
        help: "Shows the matched Person's enrolled photo after a scan.",
        kind: "switch",
      },
      {
        key: "day_rollover_time",
        label: "Day rollover time",
        help: "When one school day ends. Open check-ins from the day before become missed checkouts.",
        kind: "time",
      },
      {
        key: "school_timezone",
        label: "School time zone",
        help: "IANA time zone name, such as Asia/Manila. Rollover and Reports use it.",
        kind: "timezone",
      },
    ],
  },
  {
    title: "Retention",
    description: "How long data is kept before it's deleted.",
    fields: [
      {
        key: "visitor_biometric_retention_days",
        label: "Visitor biometrics retention",
        help: "Days a Visitor's face data is kept before it's deleted.",
        kind: "integer",
        unit: "days",
        min: 7,
        max: 90,
        step: 1,
      },
      {
        key: "scan_event_retention_days",
        label: "Scan Event retention",
        help: "Days Scan Events are kept for review before they're deleted.",
        kind: "integer",
        unit: "days",
        min: 30,
        max: 365,
        step: 1,
      },
    ],
  },
];

export const SETTING_FIELDS: FieldSpec[] = SETTINGS_SECTIONS.flatMap((section) => section.fields);

/** The control value for a saved setting. */
export function toDraftValue(field: FieldSpec, value: SettingValue): DraftValue {
  if (typeof value === "boolean") {
    return value;
  }
  if (field.kind === "threshold" && typeof value === "number") {
    return value.toFixed(2);
  }
  return String(value);
}

export type ParseResult = { ok: true; value: SettingValue } | { ok: false; error: string };

const TIME = /^([01]\d|2[0-3]):[0-5]\d(:00(\.0+)?)?$/;
const TIMEZONE = /^[A-Za-z0-9/_+-]{1,64}$/;

/** Parses and range-checks a control value the way the server will. */
export function parseDraftValue(field: FieldSpec, raw: DraftValue): ParseResult {
  if (typeof raw === "boolean") {
    return { ok: true, value: raw };
  }
  const text = raw.trim();
  switch (field.kind) {
    case "threshold": {
      const value = Number(text);
      return text !== "" && value > 0 && value < 1
        ? { ok: true, value }
        : { ok: false, error: "Pick a value between 0 and 1." };
    }
    case "integer": {
      const value = Number(text);
      const inRange = /^\d+$/.test(text) && value >= (field.min ?? 0) && value <= (field.max ?? Infinity);
      return inRange
        ? { ok: true, value }
        : { ok: false, error: `Enter a whole number from ${field.min} to ${field.max}.` };
    }
    case "time":
      return TIME.test(text)
        ? { ok: true, value: text.slice(0, 5) }
        : { ok: false, error: "Enter a time as HH:MM." };
    case "timezone":
      return TIMEZONE.test(text)
        ? { ok: true, value: text }
        : { ok: false, error: "Enter an IANA time zone name, such as Asia/Manila." };
    case "switch":
      return { ok: false, error: "Turn this on or off." };
  }
}

/** Human-readable value for saved values and the reason dialog. */
export function formatSettingValue(field: FieldSpec, value: SettingValue): string {
  if (typeof value === "boolean") {
    return value ? "On" : "Off";
  }
  if (field.kind === "threshold" && typeof value === "number") {
    return value.toFixed(2);
  }
  return field.unit ? `${value} ${field.unit}` : String(value);
}
