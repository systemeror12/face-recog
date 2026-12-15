import { apiFetch, isApiError } from "../../lib/api.ts";
import type { ReauthCredential } from "../kiosk/kioskApi.ts";
import type { ScanConfirmation } from "../kiosk-scan/index.ts";

/**
 * `Manual Check-In` lookup and recording (`T21`,
 * `src/attendance/manual_lookup.rs`, `src/attendance/manual_checkin.rs`,
 * FR-009, FR-006, NFR-002, NFR-003).
 */

export type IdentifierType = "LRN" | "STUDENT_NO" | "EMPLOYEE_NO" | "PASS_NO";

/** The `Person` was already logged inside the per-person cooldown. */
export interface RecentDuplicate {
  last_recorded_at: string;
  last_action: "check_in" | "check_out";
  cooldown_seconds: number;
}

/** One active `Person` a `Guard` can check in. */
export interface ManualMatch {
  person_id: string;
  full_name: string;
  person_type: "student" | "personnel" | "visitor" | (string & {});
  academic_level: string | null;
  personnel_subtype: string | null;
  /** The server leaves out every `LRN`. */
  identifiers: Array<{ type: IdentifierType; value: string }>;
  has_active_consent: boolean;
  recent_duplicate: RecentDuplicate | null;
}

export type LookupResult =
  | {
      status: "found";
      searched_type: IdentifierType | null;
      matches: ManualMatch[];
      truncated: boolean;
      inactive_matches: number;
    }
  | { status: "inactive"; searched_type: IdentifierType | null; message: string }
  | { status: "not_found"; searched_type: IdentifierType | null; message: string };

export type ManualReasonCode = "biometric_opt_out" | "scan_fallback" | "offline_capture" | "other";

/** The 1-tap preset reasons (FR-3 D5). `other` needs a note. */
export const MANUAL_REASONS: ReadonlyArray<{ value: ManualReasonCode; label: string }> = [
  { value: "biometric_opt_out", label: "Biometric opt-out" },
  { value: "scan_fallback", label: "Scan fallback" },
  { value: "offline_capture", label: "Offline capture" },
  { value: "other", label: "Other..." },
];

/** The reason half of an entry, as the `Guard` picked it. */
export interface ManualReason {
  reason: ManualReasonCode;
  note?: string;
}

export interface ManualCheckInRequest extends ManualReason {
  person_id: string;
  confirm_duplicate?: boolean;
}

/** A recorded `Manual Check-In`. Only the fields the `Kiosk` uses are typed. */
export interface ManualCheckedIn extends ScanConfirmation {
  record_id: string;
  duplicate_confirmed: boolean;
}

/**
 * Looks up active people. A `POST`, so an `LRN` never lands in a URL. An
 * `Unattended` `Kiosk` must pass the re-authentication secret on every call.
 */
export function lookupPerson(
  query: string,
  credential?: ReauthCredential | null,
): Promise<LookupResult> {
  return apiFetch<LookupResult>("/api/kiosks/current/manual-check-in/lookup", {
    method: "POST",
    json: { query, ...credential },
  });
}

/** Records the entry. A recent duplicate answers 409: see {@link duplicateOf}. */
export function recordManualCheckIn(
  request: ManualCheckInRequest,
  credential?: ReauthCredential | null,
): Promise<ManualCheckedIn> {
  return apiFetch<ManualCheckedIn>("/api/kiosks/current/manual-check-in", {
    method: "POST",
    json: { ...request, ...credential },
  });
}

/** The duplicate from a 409 `duplicate_check_in`, or `null`. */
export function duplicateOf(error: unknown): RecentDuplicate | null {
  if (!isApiError(error, "duplicate_check_in")) {
    return null;
  }
  const body = error.body as { recent_duplicate?: RecentDuplicate } | null;
  return body?.recent_duplicate ?? null;
}
