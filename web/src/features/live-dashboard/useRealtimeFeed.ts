import { useCallback, useEffect, useReducer, useState } from "react";

import { isApiError } from "../../lib/api.ts";
import { useAuth } from "../auth/authContext.ts";
import { feedReducer, type LiveFeed } from "./liveFeedState.ts";
import {
  EVENTS_PATH,
  fetchSnapshot,
  REALTIME_EVENT_TYPES,
  type RealtimeEnvelope,
} from "./realtimeApi.ts";

/**
 * - `connecting`: first load, nothing to show yet.
 * - `live`: snapshot loaded and events flowing.
 * - `reconnecting`: the stream dropped. The last state stays on screen.
 * - `ended`: the server ended the stream for this session. No retries.
 */
export type FeedStatus = "connecting" | "live" | "reconnecting" | "ended";

export interface RealtimeFeed {
  status: FeedStatus;
  feed: LiveFeed | null;
  /** The last snapshot failure, cleared by the next successful load. */
  error: unknown;
  /** Opens a fresh stream and reloads the snapshot. */
  reconnect: () => void;
}

/** First retry delay. Each failure doubles it up to {@link MAX_RETRY_MS}. */
export const BASE_RETRY_MS = 1_000;
export const MAX_RETRY_MS = 30_000;
/** Extra wait after the operational day ends before reloading. */
const ROLLOVER_GRACE_MS = 1_000;
/** Longest delay `setTimeout` accepts. Longer ones fire at once. */
const MAX_TIMEOUT_MS = 2_147_483_647;

export function retryDelay(attempt: number): number {
  return Math.min(MAX_RETRY_MS, BASE_RETRY_MS * 2 ** attempt);
}

function parseEnvelope(event: Event): RealtimeEnvelope | null {
  try {
    return JSON.parse(String((event as MessageEvent).data)) as RealtimeEnvelope;
  } catch {
    return null;
  }
}

/**
 * Subscribes to the `Admin` live feed (FR-008, NFR-002).
 *
 * Sync order per connection: open the SSE stream, wait for `ready`, load the
 * snapshot, then apply buffered and later events newer than the snapshot.
 * A dropped stream or a `resync` reconnects with backoff and reloads the
 * snapshot, so state never drifts. `session_ended` stops for good and asks
 * the auth shell to re-check the session, which returns to sign-in when it is
 * gone. Repeated failures before `ready` also re-check the session, since a
 * refused `EventSource` cannot report a 401.
 */
export function useRealtimeFeed(): RealtimeFeed {
  const { refresh } = useAuth();
  const [feed, dispatch] = useReducer(feedReducer, null);
  const [status, setStatus] = useState<FeedStatus>("connecting");
  const [error, setError] = useState<unknown>(null);
  const [connection, setConnection] = useState(0);

  const reconnect = useCallback(() => {
    setStatus((current) => (current === "connecting" ? current : "reconnecting"));
    setConnection((count) => count + 1);
  }, []);

  useEffect(() => {
    let source: EventSource | null = null;
    let buffer: RealtimeEnvelope[] | null = null;
    let snapshotAbort: AbortController | null = null;
    let retryTimer: ReturnType<typeof setTimeout> | undefined;
    let attempt = 0;

    const close = () => {
      snapshotAbort?.abort();
      snapshotAbort = null;
      source?.close();
      source = null;
      clearTimeout(retryTimer);
    };

    const scheduleRetry = () => {
      close();
      setStatus((current) => (current === "connecting" ? current : "reconnecting"));
      if (attempt >= 1) {
        refresh().catch(() => {
          // Unreachable server: keep retrying; the next answer decides.
        });
      }
      retryTimer = setTimeout(open, retryDelay(attempt));
      attempt += 1;
    };

    const stop = () => {
      close();
      setStatus("ended");
    };

    const loadSnapshot = (stream: EventSource) => {
      snapshotAbort?.abort();
      const controller = new AbortController();
      snapshotAbort = controller;
      fetchSnapshot(controller.signal)
        .then((snapshot) => {
          if (source !== stream) {
            return;
          }
          dispatch({ type: "snapshot", snapshot });
          for (const event of buffer ?? []) {
            dispatch({ type: "event", event });
          }
          buffer = null;
          attempt = 0;
          setError(null);
          setStatus("live");
        })
        .catch((caught: unknown) => {
          if (controller.signal.aborted || source !== stream) {
            return;
          }
          setError(caught);
          if (isApiError(caught) && (caught.status === 401 || caught.status === 403)) {
            stop();
          } else {
            scheduleRetry();
          }
        });
    };

    function open() {
      buffer = [];
      const stream = new EventSource(EVENTS_PATH);
      source = stream;
      stream.addEventListener("ready", () => loadSnapshot(stream));
      for (const type of REALTIME_EVENT_TYPES) {
        stream.addEventListener(type, (message) => {
          const event = parseEnvelope(message);
          if (source !== stream || !event) {
            return;
          }
          if (buffer) {
            buffer.push(event);
          } else {
            dispatch({ type: "event", event });
          }
        });
      }
      stream.addEventListener("resync", () => {
        if (source === stream) {
          attempt = 0;
          scheduleRetry();
        }
      });
      stream.addEventListener("session_ended", () => {
        if (source === stream) {
          stop();
          refresh().catch(() => {});
        }
      });
      stream.addEventListener("error", () => {
        if (source === stream) {
          scheduleRetry();
        }
      });
    }

    open();
    return close;
  }, [connection, refresh]);

  const endsAt = feed?.day.ends_at;
  useEffect(() => {
    if (!endsAt) {
      return;
    }
    const wait = Math.min(MAX_TIMEOUT_MS, Math.max(0, Date.parse(endsAt) - Date.now()) + ROLLOVER_GRACE_MS);
    const timer = setTimeout(reconnect, wait);
    return () => clearTimeout(timer);
  }, [endsAt, reconnect]);

  const dayRolledOver = feed?.dayRolledOver ?? false;
  useEffect(() => {
    if (!dayRolledOver) {
      return;
    }
    const timer = setTimeout(reconnect, 0);
    return () => clearTimeout(timer);
  }, [dayRolledOver, reconnect]);

  return { status, feed, error, reconnect };
}
