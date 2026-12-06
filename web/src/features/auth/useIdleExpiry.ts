import { useEffect, useRef } from "react";

import { onApiSuccess } from "../../lib/api.ts";

/** Dashboard sessions end after 30 idle minutes on the server (NFR-001). */
export const DASHBOARD_IDLE_MS = 30 * 60 * 1000;
/** Extra wait past the idle window so the server has surely expired the session. */
const GRACE_MS = 5_000;

/**
 * Calls `onIdle` once no API call has succeeded for `idleMs` plus a short
 * grace period. The caller probes the server, which stays the source of
 * truth: a live session (activity in another tab) restarts the timer.
 * Also checks when the tab becomes visible, since background timers can lag.
 */
export function useIdleExpiry(enabled: boolean, onIdle: () => void, idleMs = DASHBOARD_IDLE_MS) {
  const onIdleRef = useRef(onIdle);

  useEffect(() => {
    onIdleRef.current = onIdle;
  }, [onIdle]);

  useEffect(() => {
    if (!enabled) {
      return;
    }
    let lastActivity = Date.now();
    let timer: number | undefined;

    const schedule = () => {
      window.clearTimeout(timer);
      const due = lastActivity + idleMs + GRACE_MS - Date.now();
      timer = window.setTimeout(check, Math.max(0, due));
    };
    const check = () => {
      if (Date.now() >= lastActivity + idleMs + GRACE_MS) {
        // Avoid a probe loop while the probe itself is in flight.
        lastActivity = Date.now();
        schedule();
        onIdleRef.current();
      } else {
        schedule();
      }
    };
    const onVisible = () => {
      if (document.visibilityState === "visible") {
        check();
      }
    };

    const unsubscribe = onApiSuccess(() => {
      lastActivity = Date.now();
      schedule();
    });
    document.addEventListener("visibilitychange", onVisible);
    schedule();

    return () => {
      unsubscribe();
      document.removeEventListener("visibilitychange", onVisible);
      window.clearTimeout(timer);
    };
  }, [enabled, idleMs]);
}
