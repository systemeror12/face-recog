import type { VisitorBiometrics } from "./visitorsApi.ts";
import type { VisitorEntry } from "./visitorSource.ts";

/** Server limits (`src/visitors/enroll_biometrics.rs`). */
export const MAX_PHOTOS = 3;
export const MAX_PHOTO_BYTES = 2 * 1024 * 1024;
export const MAX_GUARDIAN_NAME_CHARS = 200;
export const MAX_GUARDIAN_RELATIONSHIP_CHARS = 100;
const MAX_AGE_YEARS = 120;
const ADULT_AGE = 18;

/** One photo taken for the opt-in. The first one is front-facing (FR-4 D3). */
export interface CapturedPhoto {
  id: string;
  /** `data:image/jpeg;base64,...`, both shown and sent. */
  dataUrl: string;
  /** Why the server wants it retaken. `null` when it has no complaint. */
  problem: string | null;
}

/**
 * The opt-in while the `Guard` fills it in. It lives only in the state of the
 * open drawer, never in `IndexedDB` or `localStorage` (NFR-004).
 */
export interface BiometricsDraft {
  /** Off until the `Visitor`, or a minor's guardian, says yes (FR-011). */
  consent: boolean;
  date_of_birth: string;
  guardian_name: string;
  guardian_relationship: string;
  /** The server asked for Guardian Consent for this date of birth. */
  guardianAsked: boolean;
  photos: CapturedPhoto[];
}

export const EMPTY_BIOMETRICS: BiometricsDraft = {
  consent: false,
  date_of_birth: "",
  guardian_name: "",
  guardian_relationship: "",
  guardianAsked: false,
  photos: [],
};

export type ConsentField = "consent" | "date_of_birth" | "guardian_name" | "guardian_relationship";
export type ConsentErrors = Partial<Record<ConsentField, string>>;
export type ConsentAnswers = Omit<VisitorBiometrics, "photos">;

/** Today on this `Kiosk` as `YYYY-MM-DD`. The server decides by the school's date. */
export function localToday(now: Date = new Date()): string {
  const pad = (part: number) => String(part).padStart(2, "0");
  return `${now.getFullYear()}-${pad(now.getMonth() + 1)}-${pad(now.getDate())}`;
}

/** Full years from `dateOfBirth` to `today`, both `YYYY-MM-DD`. `null` for a date that can't be right. */
export function ageOn(dateOfBirth: string, today: string): number | null {
  if (!/^\d{4}-\d{2}-\d{2}$/.test(dateOfBirth) || dateOfBirth > today) {
    return null;
  }
  const years = Number(today.slice(0, 4)) - Number(dateOfBirth.slice(0, 4));
  const age = today.slice(5) < dateOfBirth.slice(5) ? years - 1 : years;
  return age <= MAX_AGE_YEARS ? age : null;
}

/**
 * Whether the opt-in needs Guardian Consent (NFR-003, FR-4 D2). A new
 * `Visitor` ticked as a minor always does. A returning one may have turned 18
 * since, so their date of birth decides and the server has the last word.
 */
export function needsGuardian(
  entry: VisitorEntry,
  draft: BiometricsDraft,
  today: string = localToday(),
): boolean {
  if (draft.guardianAsked || (entry.kind === "new" && entry.visitor.is_minor)) {
    return true;
  }
  const age = ageOn(draft.date_of_birth, today);
  return age === null
    ? entry.kind === "returning" && entry.person.is_minor === true
    : age < ADULT_AGE;
}

/** Checks the consent answers by the server's rules, before any photo is taken. */
export function checkConsent(
  entry: VisitorEntry,
  draft: BiometricsDraft,
  today: string = localToday(),
): { answers: ConsentAnswers; errors: null } | { answers: null; errors: ConsentErrors } {
  const errors: ConsentErrors = {};
  if (!draft.consent) {
    errors.consent = "Ask the Visitor first, or check in without biometrics.";
  }
  if (draft.date_of_birth === "") {
    errors.date_of_birth = "Enter the full date of birth.";
  } else if (ageOn(draft.date_of_birth, today) === null) {
    errors.date_of_birth = "Check the date of birth. It is in the future or too long ago.";
  }
  const text = (field: "guardian_name" | "guardian_relationship", max: number, message: string) => {
    const value = draft[field].trim().replace(/\s+/g, " ");
    if (value === "" || [...value].length > max) {
      errors[field] = message;
    }
    return value;
  };
  const guardian = needsGuardian(entry, draft, today)
    ? {
        guardian_name: text(
          "guardian_name",
          MAX_GUARDIAN_NAME_CHARS,
          `Enter the guardian's full name, at most ${MAX_GUARDIAN_NAME_CHARS} characters.`,
        ),
        guardian_relationship: text(
          "guardian_relationship",
          MAX_GUARDIAN_RELATIONSHIP_CHARS,
          `Enter how the guardian is related to the Visitor, at most ${MAX_GUARDIAN_RELATIONSHIP_CHARS} characters.`,
        ),
      }
    : { guardian_name: null, guardian_relationship: null };
  return Object.keys(errors).length > 0
    ? { answers: null, errors }
    : { answers: { consent: true, date_of_birth: draft.date_of_birth, ...guardian }, errors: null };
}

/** Whether a `Visitor` may still be asked to opt in (FR-012, FR-4 D4). */
export function mayEnroll(
  subject: { kind: "new" } | { kind: "returning"; person: { has_active_biometrics: boolean } },
): boolean {
  return subject.kind === "new" || !subject.person.has_active_biometrics;
}
