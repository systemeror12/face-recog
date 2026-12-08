import { apiFetch } from "../../lib/api.ts";
import type { ReauthCredential } from "../kiosk/kioskApi.ts";

/**
 * Guard Undo of a recorded scan (`T17`, `src/attendance/undo_http.rs`,
 * FR-006, NFR-002, NFR-005).
 */

export type UndoReasonCode = "wrong_person_matched" | "accidental_scan" | "other";

/** The 1-tap preset reasons, in FR-006 order. `other` asks for a note. */
export const UNDO_REASONS: ReadonlyArray<{ value: UndoReasonCode; label: string }> = [
  { value: "wrong_person_matched", label: "Wrong person matched" },
  { value: "accidental_scan", label: "Accidental scan" },
  { value: "other", label: "Other..." },
];

export interface UndoScanRequest {
  undo_token: string;
  reason: UndoReasonCode;
  note?: string;
}

/**
 * `POST /api/kiosks/current/undo` answer. Only the fields the `Kiosk` uses
 * are typed. The record itself is not shown on the public screen.
 */
export interface Undone {
  action: "check_in" | "check_out";
  status: "voided" | "open";
  reason: UndoReasonCode;
  audit_reason: string;
  undone_at: string;
}

/**
 * Undoes a scan inside its window. An `Unattended` `Kiosk` passes the
 * re-authentication secret. An `Attended` one sends none and the server
 * checks the `Kiosk` session's `Operator`.
 */
export function undoScan(request: UndoScanRequest, credential?: ReauthCredential): Promise<Undone> {
  return apiFetch<Undone>("/api/kiosks/current/undo", {
    method: "POST",
    json: { ...request, ...credential },
  });
}
