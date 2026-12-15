import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useCallback } from "react";

import { apiFetch } from "../../lib/api.ts";
import type { KioskMode } from "../../lib/kiosks.ts";
import type { ReauthCredential } from "../kiosk/kioskApi.ts";
import type { IdentifierType, LookupResult, ManualReasonCode } from "../manual-checkin/manualCheckInApi.ts";

/**
 * Offline Sync Exceptions (`T21`, `src/sync_exceptions/`, FR-010, NFR-002,
 * NFR-003, NFR-005, FR-3 D4).
 *
 * The server scopes every call: a `Kiosk` session to its own `Kiosk`, an
 * `Admin` to the campus. It masks anything that could be an `LRN`.
 */

export const EXCEPTIONS_PATH = "/api/sync-exceptions";
export const LOOKUP_PATH = `${EXCEPTIONS_PATH}/people/lookup`;

export type ExceptionStatus = "pending" | "resolved" | "dismissed";
export type StatusFilter = ExceptionStatus | "all";
export type EntryKind = "manual_check_in" | "manual_check_out" | "walk_in_visitor";

export interface OperatorRef {
  operator_id: string;
  display_name: string;
}

export interface ManualEntryView {
  kind: "manual_check_in";
  mode: KioskMode;
  identifier_type: IdentifierType | null;
  identifier_value: string;
  reason: ManualReasonCode;
  note: string | null;
}

export interface WalkInEntryView {
  kind: "walk_in_visitor";
  mode: KioskMode;
  given_name: string;
  middle_name: string | null;
  family_name: string;
  name_suffix: string | null;
  /** `null` when the queued contact number is not valid. */
  contact_last_four: string | null;
  is_minor: boolean;
  visit_purpose: string;
  visit_host: string;
  pass_no: string;
}

export type EntryView = ManualEntryView | WalkInEntryView;

export interface SyncException {
  id: string;
  kiosk_id: string;
  kiosk_name: string;
  client_entry_id: string;
  entry_kind: EntryKind;
  status: ExceptionStatus;
  /** The `Kiosk` clock when the `Guard` captured the entry. */
  queued_at: string;
  /** The server clock when the entry arrived. */
  received_at: string;
  queued_by: OperatorRef | null;
  failure_code: string;
  failure_message: string;
  /** `null` when the stored entry can't be read. It can only be dismissed. */
  entry: EntryView | null;
  resolution: {
    resolved_at: string;
    resolved_by: OperatorRef;
    note: string | null;
    attendance_record_id: string | null;
  } | null;
}

export interface ExceptionList {
  /** Pending ones first, in the order they were captured. At most 200. */
  exceptions: SyncException[];
  /** Every pending one of the `Kiosk` or campus, whatever the status filter. */
  pending_count: number;
  truncated: boolean;
}

/** Changed fields only. A field left out keeps its queued value. */
export type EntryEdit = Record<string, string | boolean | null>;

/** What the `Operator` decided (FR-3 D4). */
export type Resolution =
  | { action: "retry"; edit: EntryEdit; note: string }
  | { action: "match"; personId: string; note: string }
  | { action: "dismiss"; reason: string };

export type ResolutionAction = Resolution["action"];

/** Answer of all three resolutions. */
export interface Resolved {
  exception: SyncException;
  /** `null` for a dismissal. */
  attendance: {
    record_id: string;
    outcome: "checked_in" | "checked_out";
    person_id: string;
    full_name: string;
    recorded_at: string;
    attendance_date: string;
  } | null;
  audit_log_id: number;
}

export interface ExceptionFilter {
  status: StatusFilter;
  /** One `Kiosk`, or every `Kiosk` in the session's scope. */
  kioskId?: string;
}

function fetchExceptions({ status, kioskId }: ExceptionFilter, signal?: AbortSignal): Promise<ExceptionList> {
  const query = new URLSearchParams({ status, ...(kioskId ? { kiosk_id: kioskId } : {}) });
  return apiFetch<ExceptionList>(`${EXCEPTIONS_PATH}?${query}`, { signal });
}

/** Finds active people for a match. A `POST`, so an `LRN` never lands in a URL. */
export function lookupForMatch(query: string, credential: ReauthCredential | null): Promise<LookupResult> {
  return apiFetch<LookupResult>(LOOKUP_PATH, { method: "POST", json: { query, ...credential } });
}

function requestBody(resolution: Resolution) {
  if (resolution.action === "dismiss") {
    return { reason: resolution.reason.trim() };
  }
  const note = resolution.note.trim();
  return {
    ...(resolution.action === "match" ? { person_id: resolution.personId } : {}),
    ...(resolution.action === "retry" && Object.keys(resolution.edit).length > 0
      ? { edit: resolution.edit }
      : {}),
    ...(note ? { note } : {}),
  };
}

/** Sends one audited resolution. An `Unattended` `Kiosk` must pass its secret. */
export function resolveException(
  id: string,
  resolution: Resolution,
  credential: ReauthCredential | null,
): Promise<Resolved> {
  return apiFetch<Resolved>(`${EXCEPTIONS_PATH}/${encodeURIComponent(id)}/${resolution.action}`, {
    method: "POST",
    json: { ...requestBody(resolution), ...credential },
  });
}

const QUERY_KEY = ["sync-exceptions"] as const;
const countKey = (kioskId: string | undefined) => [...QUERY_KEY, "pending-count", kioskId ?? null] as const;

/**
 * The filtered list. It holds walk-in names, so it leaves the cache as soon
 * as nothing shows it (NFR-003).
 */
export function useSyncExceptions({ status, kioskId }: ExceptionFilter, enabled: boolean) {
  const client = useQueryClient();
  return useQuery({
    queryKey: [...QUERY_KEY, "list", status, kioskId ?? null],
    queryFn: async ({ signal }) => {
      const list = await fetchExceptions({ status, kioskId }, signal);
      client.setQueryData(countKey(kioskId), list.pending_count);
      return list;
    },
    enabled,
    gcTime: 0,
  });
}

/**
 * Pending exceptions of one `Kiosk`, for the Guard dock badge. It loads again
 * whenever `enabled` turns on, so also when the connection returns. Only the
 * number is kept, because the badge shows without re-authentication (NFR-002).
 */
export function usePendingExceptionCount(kioskId: string | undefined, enabled: boolean): number {
  const { data } = useQuery({
    queryKey: countKey(kioskId),
    queryFn: async ({ signal }) =>
      (await fetchExceptions({ status: "pending", kioskId }, signal)).pending_count,
    enabled: enabled && kioskId !== undefined,
  });
  return data ?? 0;
}

/**
 * Loads every shown list and count again. It cancels a load that is already
 * running first, since that one may predate the change.
 */
export function useRefreshSyncExceptions(): () => Promise<void> {
  const client = useQueryClient();
  return useCallback(async () => {
    await client.cancelQueries({ queryKey: QUERY_KEY });
    await client.invalidateQueries({ queryKey: QUERY_KEY });
  }, [client]);
}
