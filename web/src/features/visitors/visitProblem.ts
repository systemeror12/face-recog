import { isApiError } from "../../lib/api.ts";
import { errorCopy as sharedErrorCopy } from "../manual-checkin/labels.ts";
import { duplicateOf, type RecentDuplicate } from "../manual-checkin/manualCheckInApi.ts";
import type { ConsentField } from "./visitorBiometrics.ts";
import { existingVisitorId } from "./visitorsApi.ts";

/** Why an entry was not saved, as the steps of the drawer show it (FR-011, FR-012). */
export type VisitProblem =
  /** Logged inside the cooldown. The `Guard` may record anyway. */
  | { kind: "duplicate"; duplicate: RecentDuplicate }
  /** An active `Visitor` has this name and contact number. Use them instead. */
  | { kind: "visitor_exists"; message: string; personId: string }
  /** The pass is on another open visit (FR-4 D1). */
  | { kind: "pass_in_use"; message: string }
  /** A consent answer is missing or refused. */
  | { kind: "consent"; field: ConsentField; message: string }
  /** These photos need a retake. `index` is the position in the request. */
  | { kind: "photos"; message: string; retakes: PhotoRetake[] }
  /** The `Visitor` is enrolled already, so they check in without photos. */
  | { kind: "already_enrolled"; message: string }
  | { kind: "error"; message: string };

export interface PhotoRetake {
  index: number;
  message: string;
}

/** Which consent answer each 422 refusal is about. */
const CONSENT_REFUSALS: Record<string, ConsentField> = {
  consent_required: "consent",
  date_of_birth_required: "date_of_birth",
  date_of_birth_invalid: "date_of_birth",
  date_of_birth_mismatch: "date_of_birth",
  guardian_consent_required: "guardian_name",
};

/** Plain-English reason a call failed. Never repeats a name or contact number. */
export function errorCopy(error: unknown): string {
  return isApiError(error, "forbidden")
    ? "This Operator can't register Visitors. Ask an Admin to allow it."
    : sharedErrorCopy(error);
}

/** Reads a refused opt-in (`src/visitors/enroll_biometrics.rs`). `null` for other errors. */
function biometricsProblem(error: unknown): VisitProblem | null {
  if (!isApiError(error)) {
    return null;
  }
  const { code, message } = error;
  const field = CONSENT_REFUSALS[code];
  if (field) {
    return { kind: "consent", field, message };
  }
  switch (code) {
    case "photo_retake_required":
    case "photo_count_invalid":
      return {
        kind: "photos",
        message,
        retakes: (error.body as { photos?: PhotoRetake[] } | null)?.photos ?? [],
      };
    case "biometrics_already_active":
      return { kind: "already_enrolled", message };
    case "biometrics_unavailable":
      return { kind: "error", message };
    default:
      return null;
  }
}

/** Reads a failed entry, including the 409 answers of `src/visitors/mod.rs`. */
export function visitProblem(error: unknown): VisitProblem {
  const duplicate = duplicateOf(error);
  if (duplicate) {
    return { kind: "duplicate", duplicate };
  }
  const personId = existingVisitorId(error);
  if (personId !== null && isApiError(error)) {
    return { kind: "visitor_exists", message: error.message, personId };
  }
  if (isApiError(error, "pass_no_in_use")) {
    return { kind: "pass_in_use", message: error.message };
  }
  return biometricsProblem(error) ?? { kind: "error", message: errorCopy(error) };
}
