import { isApiError } from "../../lib/api.ts";
import { formatClockTime, formatCountdown } from "../../lib/time.ts";
import { containsLrn } from "../manual-checkin/lrn.ts";
import type { IdentifierType } from "../manual-checkin/manualCheckInApi.ts";
import type { EntryKind, ExceptionStatus, Resolution, Resolved, SyncException } from "./syncExceptionsApi.ts";

export const ENTRY_KIND_LABELS: Record<EntryKind, string> = {
  manual_check_in: "Manual Check-In",
  manual_check_out: "Manual Check-Out",
  walk_in_visitor: "Walk-in Visitor",
};

export const STATUS_LABELS: Record<ExceptionStatus, string> = {
  pending: "Pending",
  resolved: "Resolved",
  dismissed: "Dismissed",
};

/** The types an offline entry may have. Never `LRN` (FR-3 D1). */
export const IDENTIFIER_TYPES: ReadonlyArray<{ value: Exclude<IdentifierType, "LRN">; label: string }> = [
  { value: "STUDENT_NO", label: "Student No." },
  { value: "EMPLOYEE_NO", label: "Employee No." },
  { value: "PASS_NO", label: "Pass No." },
];

export function identifierTypeLabel(type: IdentifierType | null): string {
  return IDENTIFIER_TYPES.find(({ value }) => value === type)?.label ?? "ID";
}

const FAILURE_LABELS: Record<string, string> = {
  person_not_found: "Unknown ID",
  person_not_active: "Archived or inactive Person",
  ambiguous_identifier: "ID shared by more than one Person",
  clock_skew: "Clock skew",
  out_of_order: "Session conflict",
  no_active_check_in: "Session conflict",
  open_session_elsewhere: "Session conflict",
  duplicate_check_in: "Recent duplicate",
  pass_no_in_use: "Pass in use",
  not_a_visitor: "Not a Visitor",
  invalid_entry: "Invalid field",
};

/** Short name of a `FailureCode`. The server's `failure_message` has the detail. */
export function failureLabel(code: string): string {
  return FAILURE_LABELS[code] ?? "Could not be recorded";
}

const MASK = "********";
/** 12 digits that are not part of a longer number, also written `0000-0000-0142`. */
const LRN_SHAPED = /(?<!\d)\d{4}[\s-]?\d{4}[\s-]?\d{4}(?!\d)/g;

/**
 * Hides all but the last four digits of anything shaped like an `LRN`. The
 * server already does this. Repeating it keeps one off a public `Kiosk`
 * screen whatever the server sends (NFR-003).
 */
export function maskLrn(text: string): string {
  return text.replace(LRN_SHAPED, (found) => MASK + found.slice(-4));
}

/** Whether `text` was masked, so it must never go back to the server. */
export function isMasked(text: string): boolean {
  return text.includes(MASK);
}

/** The server's rule for text: the word `LRN` before a number, or a 12-digit number. */
function holdsLrn(text: string): boolean {
  return /(?<![\p{L}\p{N}])lrn[^\p{L}\p{N}]*\p{N}/iu.test(text) || maskLrn(text) !== text;
}

/** An ID is stricter: any 12 digits, however grouped, or a typed `LRN:` QR string. */
function isLrnIdentifier(text: string): boolean {
  return holdsLrn(text) || containsLrn(text) || /(^|:)\s*lrn\s*:/i.test(text);
}

const IDENTIFIER_FIELDS: readonly string[] = ["identifier_value", "pass_no"];
/** A Philippine mobile number with its country code also has 12 digits. */
const CONTACT_FIELD = "contact_number";

export const REASON_REQUIRED = "Enter a reason. It goes in the Audit Log with your name and the time.";
export const NOTE_HOLDS_LRN = "Leave the LRN, or any 12-digit number, out of the text.";
export const EDIT_HOLDS_LRN = "An LRN can't be used here. Use a student, employee, or pass number.";

/** Why a resolution can't be sent, or `null`. Never repeats what was typed. */
export function resolutionProblem(resolution: Resolution): string | null {
  const auditText = resolution.action === "dismiss" ? resolution.reason : resolution.note;
  if (resolution.action === "dismiss" && auditText.trim() === "") {
    return REASON_REQUIRED;
  }
  if (holdsLrn(auditText)) {
    return NOTE_HOLDS_LRN;
  }
  if (resolution.action === "retry") {
    for (const [name, value] of Object.entries(resolution.edit)) {
      if (typeof value !== "string" || name === CONTACT_FIELD) {
        continue;
      }
      if (IDENTIFIER_FIELDS.includes(name) ? isLrnIdentifier(value) : holdsLrn(value)) {
        return EDIT_HOLDS_LRN;
      }
    }
  }
  return null;
}

/** `MAX_CLOCK_SKEW` and `MAX_QUEUE_AGE` in `src/sync_exceptions/replay.rs`. */
const MAX_AHEAD_MS = 5 * 60_000;
const MAX_AGE_MS = 7 * 24 * 60 * 60_000;

/**
 * Why the entry can only be dismissed, or `null`. The server refuses to
 * record an impossible captured time or an entry it can't read.
 */
export function dismissOnlyReason({ entry, queued_at, received_at }: SyncException): string | null {
  if (entry === null) {
    return "The saved entry can't be read, so it can only be dismissed.";
  }
  const age = Date.parse(received_at) - Date.parse(queued_at);
  if (age < -MAX_AHEAD_MS) {
    return "It was captured more than 5 minutes after it arrived. That can't be right, so it can only be dismissed.";
  }
  if (age > MAX_AGE_MS) {
    return "It was captured more than 7 days before it arrived, so it can only be dismissed.";
  }
  return null;
}

/** Date and time with the year, since a broken `Kiosk` clock may show any year. */
export function formatDateTime(iso: string): string {
  const date = new Date(iso);
  return Number.isNaN(date.getTime())
    ? "Unknown"
    : date.toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" });
}

/** The toast after a resolution. */
export function resolvedText({ attendance }: Resolved): string {
  if (!attendance) {
    return "Entry dismissed. No attendance was recorded.";
  }
  const action = attendance.outcome === "checked_in" ? "checked in" : "checked out";
  return `${attendance.full_name} ${action} at ${formatDateTime(attendance.recorded_at)}.`;
}

/** What to say when someone settled the exception first, or `null` for any other error. */
export function alreadyResolvedText(error: unknown): string | null {
  if (!isApiError(error, "already_resolved")) {
    return null;
  }
  const body = error.body as { status?: string; resolved_at?: string | null } | null;
  const status = body?.status === "dismissed" ? "dismissed" : "resolved";
  const time = body?.resolved_at ? formatClockTime(body.resolved_at) : "";
  return `That entry was already ${status}${time ? ` at ${time}` : ""}. Nothing was changed, and the list is up to date now.`;
}

/** Plain-English reason a lookup or a resolution failed. Never repeats what was typed. */
export function errorCopy(error: unknown): string {
  if (!isApiError(error)) {
    return "That didn't work. Try again in a moment.";
  }
  switch (error.code) {
    case "entry_not_recorded":
      return `${maskLrn(error.message)} The entry is still pending.`;
    case "lrn_not_allowed":
      return EDIT_HOLDS_LRN;
    case "malformed_entry":
      return "This entry can't be recorded as it is. Shorten or correct the text, or dismiss it.";
    case "validation":
    case "conflict":
    case "unsupported_identifier":
      return maskLrn(error.message);
    case "reauth_failed":
      return "That PIN or password no longer works. Close Sync Exceptions and unlock it again.";
    case "locked_out":
      return error.retryAfterSecs === null
        ? "This account is on hold after too many wrong tries. Try again later."
        : `This account is on hold after too many wrong tries. Try again in ${formatCountdown(error.retryAfterSecs)}.`;
    case "forbidden":
      return "This Operator can't resolve this entry. Ask an Admin to do it.";
    case "not_found":
      return "That entry or Person is no longer on record.";
    case "network":
      return "The server could not be reached. Check the connection and try again.";
    case "unauthorized":
      return "This session has ended.";
    default:
      return "That didn't work. Try again in a moment.";
  }
}
