import { isApiError } from "../../lib/api.ts";
import type { KioskMode } from "../../lib/kiosks.ts";
import { formatClockTime, formatCountdown } from "../../lib/time.ts";
import { containsLrn } from "./lrn.ts";
import type { IdentifierType, ManualMatch, RecentDuplicate } from "./manualCheckInApi.ts";

const TYPES: Record<string, string> = {
  student: "Student",
  personnel: "Personnel",
  visitor: "Visitor",
};

const DETAILS: Record<string, string> = {
  elementary: "Elementary",
  jhs: "JHS",
  shs: "SHS",
  college: "College",
  faculty: "Faculty",
  non_teaching: "Non-Teaching",
};

const IDENTIFIER_LABELS: Record<Exclude<IdentifierType, "LRN">, string> = {
  STUDENT_NO: "Student No.",
  EMPLOYEE_NO: "Employee No.",
  PASS_NO: "Pass No.",
};

/** `Person` type with its level or subtype, such as `Student · SHS`. */
export function personLabel(person: ManualMatch): string {
  const type = TYPES[person.person_type] ?? person.person_type;
  const detail = person.academic_level ?? person.personnel_subtype;
  return detail ? `${type} · ${DETAILS[detail] ?? detail}` : type;
}

/**
 * Identifiers safe to show, such as `Student No. 2026-00142`. The server
 * already leaves out every `LRN`. This drops anything shaped like one too, in
 * case a school filed it under another type (NFR-003).
 */
export function visibleIdentifiers(person: ManualMatch): string[] {
  return person.identifiers.flatMap(({ type, value }) =>
    type === "LRN" || containsLrn(value) ? [] : [`${IDENTIFIER_LABELS[type] ?? type} ${value}`],
  );
}

/** When and how the `Person` was last logged. */
export function duplicateText(fullName: string, duplicate: RecentDuplicate): string {
  const action = duplicate.last_action === "check_in" ? "checked in" : "checked out";
  const time = formatClockTime(duplicate.last_recorded_at);
  return `${fullName} was already ${action}${time ? ` at ${time}` : " just now"}.`;
}

/** What recording again does, given the `Kiosk` mode and the last action. */
export function duplicateEffect(mode: KioskMode, { last_action }: RecentDuplicate): string {
  if (last_action === "check_in") {
    return mode === "check_in"
      ? "Recording again opens a second check-in and marks the first one as a missed check-out."
      : "Recording again will check them out.";
  }
  return mode === "check_out"
    ? "They have no open check-in left, so another check-out will be refused."
    : "Recording again will check them in again.";
}

/** The submit button, naming the action when the `Kiosk` mode makes it certain. */
export function submitLabel(mode: KioskMode, duplicate: RecentDuplicate | null): string {
  const action =
    mode !== "auto"
      ? mode
      : duplicate && (duplicate.last_action === "check_in" ? "check_out" : "check_in");
  switch (action) {
    case "check_in":
      return "Record check-in";
    case "check_out":
      return "Record check-out";
    default:
      return "Record attendance";
  }
}

/** Plain-English reason a lookup or an entry failed. Never repeats the search text. */
export function errorCopy(error: unknown): string {
  if (isApiError(error, "validation") || isApiError(error, "conflict")) {
    return error.message;
  }
  if (isApiError(error, "reauth_failed")) {
    return "That PIN or password no longer works. Close this drawer and unlock it again.";
  }
  if (isApiError(error, "locked_out")) {
    return error.retryAfterSecs === null
      ? "This account is on hold after too many wrong tries. Try again later."
      : `This account is on hold after too many wrong tries. Try again in ${formatCountdown(error.retryAfterSecs)}.`;
  }
  if (isApiError(error, "forbidden")) {
    return "This Operator can't record a Manual Check-In. Ask an Admin to allow it.";
  }
  if (isApiError(error, "not_found")) {
    return "That Person is no longer on record. Search again.";
  }
  if (isApiError(error, "network")) {
    return "The server could not be reached. Check the connection and try again.";
  }
  if (isApiError(error, "unauthorized")) {
    return "This Kiosk session has ended.";
  }
  return "That didn't work. Try again in a moment.";
}
