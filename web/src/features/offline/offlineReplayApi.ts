import { apiFetch } from "../../lib/api.ts";
import type { QueuedEntry } from "./offlineQueue.ts";

/**
 * Offline queue replay (`T20`, `src/sync_exceptions/replay.rs`, FR-010,
 * NFR-004, FR-3 D3).
 */

/** Most entries one request may carry. */
export const MAX_BATCH_ENTRIES = 200;

export type ReplayStatus = "synced" | "already_synced" | "parked" | "already_parked" | "rejected";

/** What happened to one entry. Every listed status is final. */
export interface ReplayResult {
  /** Position in the request's `entries`. */
  index: number;
  /** `null` only when the server could not read the entry's ID. */
  client_entry_id: string | null;
  status: ReplayStatus;
  outcome: "checked_in" | "checked_out" | null;
  record_id: string | null;
  exception_id: string | null;
  failure_code: string | null;
  message: string | null;
}

export interface ReplayResponse {
  received_at: string;
  results: ReplayResult[];
}

/** An entry the `Guard` has to know about after a sync. */
export interface UnrecordedEntry {
  clientEntryId: string;
  queuedAt: string;
  /**
   * The typed ID, or the pass of a walk-in `Visitor`, whose name stays off the
   * screen. `null` when it may be an `LRN` and must not be shown (NFR-003).
   */
  identifier: string | null;
  failureCode: string | null;
  message: string | null;
  /** The Offline Sync Exception, for a parked entry. */
  exceptionId: string | null;
}

export interface ReplaySummary {
  /** Entries now recorded on the server. */
  synced: number;
  /** Entries waiting in Offline Sync Exceptions. */
  parked: UnrecordedEntry[];
  /** Entries the server refused and stored nowhere. */
  rejected: UnrecordedEntry[];
}

export interface SettledBatch {
  /** Entries to delete from `IndexedDB` now. */
  settledIds: string[];
  summary: ReplaySummary;
}

/** Sends one batch, oldest entry first. Safe to repeat after a lost answer. */
export function sendReplay(
  entries: readonly QueuedEntry[],
  signal?: AbortSignal,
): Promise<ReplayResponse> {
  return apiFetch<ReplayResponse>("/api/kiosks/current/offline-replay", {
    method: "POST",
    signal,
    json: {
      client_sent_at: new Date().toISOString(),
      // The server takes the Kiosk from the session. JSON leaves out undefined.
      entries: entries.map((entry) => ({ ...entry, kiosk_id: undefined })),
    },
  });
}

/** Matches the answer to the sent entries. Entries without a final status stay queued. */
export function settleBatch(
  batch: readonly QueuedEntry[],
  results: readonly ReplayResult[],
): SettledBatch {
  const settledIds: string[] = [];
  const summary: ReplaySummary = { synced: 0, parked: [], rejected: [] };
  for (const result of results) {
    const entry =
      batch.find(({ client_entry_id }) => client_entry_id === result.client_entry_id) ??
      (result.client_entry_id === null ? batch[result.index] : undefined);
    if (!entry) {
      continue;
    }
    const unrecorded: UnrecordedEntry = {
      clientEntryId: entry.client_entry_id,
      queuedAt: entry.queued_at,
      identifier:
        result.failure_code === "lrn_not_allowed"
          ? null
          : entry.kind === "walk_in_visitor"
            ? `Walk-in Visitor with pass ${entry.pass_no}`
            : `${entry.identifier_type}:${entry.identifier_value}`,
      failureCode: result.failure_code,
      message: result.message,
      exceptionId: result.exception_id,
    };
    switch (result.status) {
      case "synced":
      case "already_synced":
        summary.synced += 1;
        break;
      case "parked":
      case "already_parked":
        summary.parked.push(unrecorded);
        break;
      case "rejected":
        summary.rejected.push(unrecorded);
        break;
      default:
        continue;
    }
    settledIds.push(entry.client_entry_id);
  }
  return { settledIds, summary };
}

export function mergeSummaries(first: ReplaySummary | null, next: ReplaySummary): ReplaySummary {
  return first
    ? {
        synced: first.synced + next.synced,
        parked: [...first.parked, ...next.parked],
        rejected: [...first.rejected, ...next.rejected],
      }
    : next;
}
