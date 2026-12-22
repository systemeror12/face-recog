import { isApiError } from "../../lib/api.ts";
import { errorCopy as sharedErrorCopy } from "../manual-checkin/labels.ts";
import { duplicateOf, type RecentDuplicate } from "../manual-checkin/manualCheckInApi.ts";
import { existingVisitorId } from "./visitorsApi.ts";

/** Why an entry was not saved, as `VisitorFormStep` shows it (FR-012). */
export type VisitProblem =
  /** Logged inside the cooldown. The `Guard` may record anyway. */
  | { kind: "duplicate"; duplicate: RecentDuplicate }
  /** An active `Visitor` has this name and contact number. Use them instead. */
  | { kind: "visitor_exists"; message: string; personId: string }
  /** The pass is on another open visit (FR-4 D1). */
  | { kind: "pass_in_use"; message: string }
  | { kind: "error"; message: string };

/** Plain-English reason a call failed. Never repeats a name or contact number. */
export function errorCopy(error: unknown): string {
  return isApiError(error, "forbidden")
    ? "This Operator can't register Visitors. Ask an Admin to allow it."
    : sharedErrorCopy(error);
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
  return { kind: "error", message: errorCopy(error) };
}
