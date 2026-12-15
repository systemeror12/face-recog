import { useQuery } from "@tanstack/react-query";

import { apiFetch, isApiError } from "../../lib/api.ts";
import type { Kiosk, KioskMode, LiveSession, LockMode } from "../../lib/kiosks.ts";

/**
 * Typed calls for `Kiosk` activation and station controls
 * (`src/kiosks/routes.rs`, FR-001, NFR-002).
 */

/** A DO 003 checklist item key (`ComplianceItem`). Unknown future keys pass through. */
export type ComplianceItemKey =
  | "pia_completed"
  | "ai_registry_logged"
  | "privacy_notice_opt_out_active"
  | "human_oversight_attested"
  | (string & {});

export interface MissingComplianceItem {
  item: ComplianceItemKey;
  label: string;
}

/** `GET /api/settings/compliance/do003` (`ComplianceStatus`). Needs `settings.institution.manage`. */
export interface ComplianceStatus {
  gate_enforced: boolean;
  complete: boolean;
  gate_passes: boolean;
  items: Array<{ item: ComplianceItemKey; label: string; complete: boolean }>;
  incomplete_items: ComplianceItemKey[];
}

/** Body of HTTP 409 `compliance_gate_blocked`. */
export interface ComplianceGateBlockedBody {
  error: "compliance_gate_blocked";
  message: string;
  incomplete_items: MissingComplianceItem[];
  checklist_path: string;
}

/** Body of HTTP 409 `kiosk_takeover_required`. */
export interface TakeoverRequiredBody {
  error: "kiosk_takeover_required";
  message: string;
  kiosk_id: string;
  active_session: LiveSession;
}

export interface ActivateRequest {
  mode: KioskMode;
  lock_mode: LockMode;
  takeover: boolean;
}

/** `POST /api/kiosks/{id}/activate` answer. The `Kiosk` session cookie rides in `Set-Cookie`. */
export interface ActivateResponse {
  kiosk: Kiosk;
  session: { kind: "kiosk"; absolute_expires_at: string };
  taken_over: LiveSession | null;
}

/** Exactly one re-authentication secret. The server checks the session's `Operator`. */
export type ReauthCredential = { pin: string } | { password: string };

/** A Guard rail action (`RailAction`). */
export type RailAction = "undo" | "manual_check_in" | "visitor_register";

/** What the Guard dock opens: a rail action, or Offline Sync Exceptions (`T31`). */
export type GuardAction = RailAction | "sync_exceptions";

/**
 * The rail action that unlocks `action`. Resolving a sync exception follows
 * the `Manual Check-In` rules on the server (`src/sync_exceptions/resolve.rs`).
 */
export function unlockingAction(action: GuardAction): RailAction {
  return action === "sync_exceptions" ? "manual_check_in" : action;
}

export interface ReauthSummary {
  operator_id: string;
  username: string;
  method: "password" | "pin";
}

export interface ModeSwitched {
  kiosk: Kiosk;
  reauthenticated: ReauthSummary;
}

export interface FullscreenExited {
  kiosk_id: string;
  session_ended_at: string;
  reauthenticated: ReauthSummary;
}

export interface RailUnlocked {
  kiosk_id: string;
  lock_mode: LockMode;
  reauthenticated: ReauthSummary;
  action: RailAction | null;
  actions: RailAction[];
}

export const COMPLIANCE_QUERY_KEY = ["settings", "compliance", "do003"] as const;
export const CURRENT_KIOSK_QUERY_KEY = ["kiosks", "current"] as const;

export function activateKiosk(kioskId: string, body: ActivateRequest): Promise<ActivateResponse> {
  return apiFetch<ActivateResponse>(`/api/kiosks/${encodeURIComponent(kioskId)}/activate`, {
    method: "POST",
    json: body,
  });
}

export function switchKioskMode(
  credential: ReauthCredential,
  change: { mode?: KioskMode; lock_mode?: LockMode },
): Promise<ModeSwitched> {
  return apiFetch<ModeSwitched>("/api/kiosks/current/mode", {
    method: "POST",
    json: { ...credential, ...change },
  });
}

export function exitKiosk(credential: ReauthCredential): Promise<FullscreenExited> {
  return apiFetch<FullscreenExited>("/api/kiosks/current/exit", {
    method: "POST",
    json: credential,
  });
}

export function unlockRail(credential: ReauthCredential, action: RailAction): Promise<RailUnlocked> {
  return apiFetch<RailUnlocked>("/api/kiosks/current/rail-unlock", {
    method: "POST",
    json: { ...credential, action },
  });
}

/** The DO 003 checklist, read only when the `Operator` may see it. */
export function useComplianceStatus(enabled: boolean) {
  return useQuery({
    queryKey: COMPLIANCE_QUERY_KEY,
    queryFn: ({ signal }) =>
      apiFetch<ComplianceStatus>("/api/settings/compliance/do003", { signal }),
    enabled,
  });
}

/** The `Kiosk` behind the current `Kiosk` session. */
export function useCurrentKiosk() {
  return useQuery({
    queryKey: CURRENT_KIOSK_QUERY_KEY,
    queryFn: ({ signal }) => apiFetch<Kiosk>("/api/kiosks/current", { signal }),
  });
}

/** The missing checklist items from a 409 `compliance_gate_blocked`, or `null`. */
export function gateBlockedItems(error: unknown): MissingComplianceItem[] | null {
  if (!isApiError(error, "compliance_gate_blocked")) {
    return null;
  }
  const body = error.body as Partial<ComplianceGateBlockedBody> | null;
  return Array.isArray(body?.incomplete_items) ? body.incomplete_items : [];
}

/** The live session from a 409 `kiosk_takeover_required`, or `null`. */
export function takeoverSession(error: unknown): LiveSession | null {
  if (!isApiError(error, "kiosk_takeover_required")) {
    return null;
  }
  const body = error.body as Partial<TakeoverRequiredBody> | null;
  return body?.active_session ?? null;
}
