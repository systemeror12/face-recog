import { useCallback, useEffect, useEffectEvent, useRef, useState } from "react";

import { isApiError } from "../../lib/api.ts";
import { type NewQueuedEntry, offlineQueue, type OfflineQueue } from "./offlineQueue.ts";
import {
  MAX_BATCH_ENTRIES,
  mergeSummaries,
  type ReplaySummary,
  sendReplay,
  settleBatch,
  type UnrecordedEntry,
} from "./offlineReplayApi.ts";
import { backoffDelay, useKioskConnection } from "./useKioskConnection.ts";

/** Longest wait for one batch. Sending it again is safe. */
const SEND_TIMEOUT_MS = 60_000;

/**
 * - `idle`: nothing is being sent.
 * - `syncing`: a batch is on its way.
 * - `retrying`: the last try failed. The entries are kept and sent again.
 * - `forbidden`: this `Operator` may not send them. They are kept for the next one.
 */
export type ReplayPhase = "idle" | "syncing" | "retrying" | "forbidden";

export interface OfflineSyncOptions {
  /** The `Kiosk` whose entries are sent. `undefined` while it loads. */
  kioskId: string | undefined;
  /** Newly parked entries, after each batch, for Offline Sync Exceptions (`T31`). */
  onExceptionsParked?(parked: UnrecordedEntry[]): void;
  /** Tests pass their own. */
  queue?: OfflineQueue;
}

/**
 * Offline mode of the `Kiosk` (FR-010, NFR-004, FR-3 D3): knows whether the
 * `Kiosk` is offline, saves entries in `IndexedDB`, and sends them oldest
 * first when the connection is back, or on load when some were left over.
 * Every entry the server settles is deleted right away.
 */
export function useOfflineSync({
  kioskId,
  onExceptionsParked,
  queue = offlineQueue,
}: OfflineSyncOptions) {
  const { offline, browserOffline, reportConnection, checkConnection } = useKioskConnection();
  const [pendingCount, setPendingCount] = useState(0);
  const [phase, setPhase] = useState<ReplayPhase>("idle");
  const [summary, setSummary] = useState<ReplaySummary | null>(null);
  const [parkedCount, setParkedCount] = useState(0);
  /** Goes up with each saved entry, so the count and the replay look again. */
  const [saves, setSaves] = useState(0);
  /** The running replay. The next one waits, so no entry is sent twice at once. */
  const running = useRef<Promise<void>>(Promise.resolve());

  const record = useEffectEvent((batch: ReplaySummary) => {
    setSummary((current) => mergeSummaries(current, batch));
    if (batch.parked.length > 0) {
      setParkedCount((count) => count + batch.parked.length);
      onExceptionsParked?.(batch.parked);
    }
  });

  useEffect(() => {
    if (!kioskId) {
      return;
    }
    let stopped = false;
    let attempt = 0;
    let retryTimer: number | undefined;
    let sending: AbortController | null = null;

    /** The waiting entries. Storage that can't be read has nothing to send. */
    const load = async () => {
      const entries = await queue.list(kioskId).catch(() => []);
      if (!stopped) {
        setPendingCount(entries.length);
      }
      return entries;
    };

    const sendOldest = async (entries: Awaited<ReturnType<typeof load>>) => {
      const batch = entries.slice(0, MAX_BATCH_ENTRIES);
      const controller = new AbortController();
      sending = controller;
      const timeout = window.setTimeout(() => controller.abort(), SEND_TIMEOUT_MS);
      try {
        const { results } = await sendReplay(batch, controller.signal);
        const { settledIds, summary: settled } = settleBatch(batch, results);
        if (settledIds.length === 0) {
          throw new Error("The server settled none of the queued entries.");
        }
        await queue.remove(settledIds);
        record(settled);
      } finally {
        window.clearTimeout(timeout);
        sending = null;
      }
    };

    /** Decides what to do with a batch that stays queued. */
    const handleFailure = async (error: unknown): Promise<ReplayPhase> => {
      if (isApiError(error) && error.status === 401) {
        // The session is over. The next activation of this Kiosk sends them.
        return "idle";
      }
      if (isApiError(error) && error.status === 403) {
        return "forbidden";
      }
      // When the server is gone, the return of the connection starts over.
      if (await checkConnection()) {
        if (!stopped) {
          retryTimer = window.setTimeout(start, backoffDelay(attempt));
          attempt += 1;
        }
      }
      return "retrying";
    };

    const sync = async () => {
      let entries = await load();
      let next: ReplayPhase = "idle";
      while (!offline && !stopped && entries.length > 0) {
        setPhase("syncing");
        try {
          await sendOldest(entries);
          attempt = 0;
        } catch (error) {
          if (!stopped) {
            next = await handleFailure(error);
          }
          break;
        }
        entries = await load();
      }
      if (!stopped) {
        setPhase(next);
      }
    };

    const start = () => {
      running.current = running.current.then(sync);
    };
    start();

    return () => {
      stopped = true;
      window.clearTimeout(retryTimer);
      sending?.abort();
    };
  }, [checkConnection, kioskId, offline, queue, saves]);

  /** Saves an entry on this `Kiosk`. Rejects when the browser can't store it. */
  const enqueue = useCallback(
    async (entry: NewQueuedEntry) => {
      const saved = await queue.add(entry);
      setSaves((count) => count + 1);
      return saved;
    },
    [queue],
  );

  const dismissSummary = useCallback(() => setSummary(null), []);

  return {
    /** No connection to the server. `Manual Check-In` entries are saved on the `Kiosk`. */
    offline,
    /** The browser has no network at all, so scanning must stop. */
    browserOffline,
    /** Entries of this `Kiosk` that wait in `IndexedDB`. */
    pendingCount,
    phase,
    /** What the last sync did, until the `Guard` dismisses it. */
    lastReplaySummary: summary,
    dismissSummary,
    /** Entries this station has parked since it opened, for the `T31` badge. */
    parkedCount,
    enqueue,
    reportConnection,
    checkConnection,
  };
}

export type OfflineSync = ReturnType<typeof useOfflineSync>;
