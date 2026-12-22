import { apiFetch, isApiError } from "../../lib/api.ts";
import type { ReauthCredential } from "../kiosk/kioskApi.ts";
import type { ScanConfirmation } from "../kiosk-scan/index.ts";

/**
 * Walk-in `Visitor` search, registration, and check-in, with optional opt-in
 * biometrics (`src/visitors/`, FR-011, FR-012, FR-006, NFR-002, FR-4 D1 to D4).
 */

/** One active returning `Visitor`. The server never sends the full contact number. */
export interface VisitorMatch {
  person_id: string;
  full_name: string;
  contact_last_four: string | null;
  is_minor: boolean | null;
  /** `false` is when the opt-in biometrics step may ask again (FR-4 D4). */
  has_active_biometrics: boolean;
  /** Set when they still have an open visit. */
  checked_in_since: string | null;
}

export interface VisitorMatches {
  matches: VisitorMatch[];
  truncated: boolean;
}

export type Sex = "female" | "male";

/** Who a new `Visitor` is. The contact number is text, never a number (FR-012). */
export interface NewVisitorDetails {
  given_name: string;
  middle_name?: string;
  family_name: string;
  name_suffix?: string;
  contact_number: string;
  is_minor: boolean;
  sex?: Sex;
}

/** Fresh details of this visit. `pass_no` is a reusable physical pass (FR-4 D1). */
export interface VisitDetails {
  visit_purpose: string;
  visit_host: string;
  pass_no: string;
}

/**
 * An explicit opt-in, stored together with the check-in or not at all
 * (FR-011, `src/visitors/enroll_biometrics.rs`). A request without one
 * enrolls nothing.
 */
export interface VisitorBiometrics {
  consent: true;
  /** `YYYY-MM-DD`. The server computes the age from it. */
  date_of_birth: string;
  /** Both are set for a minor, and `null` for an adult (NFR-003). */
  guardian_name: string | null;
  guardian_relationship: string | null;
  /** 1 to 3 JPEG `data:` URLs, front-facing first. */
  photos: string[];
}

/** A recorded `Visitor` check-in. Only the fields the `Kiosk` uses are typed. */
export interface VisitorCheckedIn extends ScanConfirmation {
  person_id: string;
  record_id: string;
  person_created: boolean;
  pass_no: string;
}

/**
 * Finds active `Visitors` by name or contact number. A `POST`, so neither
 * lands in a URL. An `Unattended` `Kiosk` must pass the secret on every call.
 */
export function searchVisitors(
  query: string,
  credential: ReauthCredential | null,
): Promise<VisitorMatches> {
  return apiFetch<VisitorMatches>("/api/kiosks/current/visitors/search", {
    method: "POST",
    json: { query, ...credential },
  });
}

/** Creates the `Visitor` and checks them in, together or not at all. */
export function registerVisitor(
  request: NewVisitorDetails & VisitDetails & { biometrics?: VisitorBiometrics },
  credential: ReauthCredential | null,
): Promise<VisitorCheckedIn> {
  return apiFetch<VisitorCheckedIn>("/api/kiosks/current/visitors/register", {
    method: "POST",
    json: { ...request, ...credential },
  });
}

/** Checks a returning `Visitor` in. A recent entry answers 409 `duplicate_check_in`. */
export function checkInVisitor(
  request: VisitDetails & {
    person_id: string;
    confirm_duplicate?: boolean;
    biometrics?: VisitorBiometrics;
  },
  credential: ReauthCredential | null,
): Promise<VisitorCheckedIn> {
  return apiFetch<VisitorCheckedIn>("/api/kiosks/current/visitors/check-in", {
    method: "POST",
    json: { ...request, ...credential },
  });
}

/** The `Person` ID from a 409 `visitor_exists`, or `null`. */
export function existingVisitorId(error: unknown): string | null {
  if (!isApiError(error, "visitor_exists")) {
    return null;
  }
  return (error.body as { person_id?: string } | null)?.person_id ?? null;
}
