import { useCallback, useEffect, useState } from "react";

import { fetchHealth } from "../../lib/health.ts";
import {
  RECONNECT_BASE_MS,
  RECONNECT_MAX_MS,
  type ScanConnection,
} from "../kiosk-scan/useScanStream.ts";

/** A dead network can leave a request hanging, so a check gives up after this. */
const CHECK_TIMEOUT_MS = 5_000;

/** The same exponential backoff as the scan socket. */
export function backoffDelay(attempt: number): number {
  return Math.min(RECONNECT_BASE_MS * 2 ** attempt, RECONNECT_MAX_MS);
}

async function serverReachable(): Promise<boolean> {
  const controller = new AbortController();
  const timer = window.setTimeout(() => controller.abort(), CHECK_TIMEOUT_MS);
  try {
    return (await fetchHealth(controller.signal)).kind === "online";
  } catch {
    return false;
  } finally {
    window.clearTimeout(timer);
  }
}

/**
 * Decides whether the `Kiosk` is offline (FR-010). It goes offline when the
 * scan socket drops, the browser loses its network, or a failed call turns out
 * to be an unreachable server. It comes back once the scan socket answers.
 *
 * An open drawer pauses the scan socket and with it the socket's own retries.
 * While that lasts, this hook checks the server with the same backoff.
 */
export function useKioskConnection() {
  const [browserOffline, setBrowserOffline] = useState(() => !navigator.onLine);
  // Stays set after the browser is back online, until the server answers.
  const [unreachable, setUnreachable] = useState(() => !navigator.onLine);
  const [socketRetrying, setSocketRetrying] = useState(false);
  const offline = browserOffline || unreachable;

  useEffect(() => {
    const handleOffline = () => {
      setBrowserOffline(true);
      setUnreachable(true);
    };
    const handleOnline = () => setBrowserOffline(false);
    window.addEventListener("offline", handleOffline);
    window.addEventListener("online", handleOnline);
    return () => {
      window.removeEventListener("offline", handleOffline);
      window.removeEventListener("online", handleOnline);
    };
  }, []);

  /** `BiometricScanView` reports each change of the scan socket here. */
  const reportConnection = useCallback((connection: ScanConnection) => {
    setSocketRetrying(connection === "reconnecting");
    if (connection === "reconnecting") {
      setUnreachable(true);
    } else if (connection !== "paused" && connection !== "connecting") {
      // Also "unavailable" and "ended": the server answered.
      setUnreachable(false);
    }
  }, []);

  /** Asks the server now, and goes offline when it doesn't answer. */
  const checkConnection = useCallback(async () => {
    const reachable = await serverReachable();
    if (!reachable) {
      setUnreachable(true);
    }
    return reachable;
  }, []);

  const checking = offline && !browserOffline && !socketRetrying;
  useEffect(() => {
    if (!checking) {
      return;
    }
    let stopped = false;
    let timer: number | undefined;
    const schedule = (attempt: number) => {
      timer = window.setTimeout(async () => {
        const reachable = await serverReachable();
        if (stopped) {
          return;
        }
        if (reachable) {
          setUnreachable(false);
        } else {
          schedule(attempt + 1);
        }
      }, backoffDelay(attempt));
    };
    schedule(0);
    return () => {
      stopped = true;
      window.clearTimeout(timer);
    };
  }, [checking]);

  return { offline, browserOffline, reportConnection, checkConnection };
}
