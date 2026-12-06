import { useQueryClient } from "@tanstack/react-query";
import { useCallback, useState } from "react";

import { isApiError } from "../../lib/api.ts";
import { type Kiosk, KIOSKS_QUERY_KEY, type KioskMode, type LiveSession, type LockMode } from "../../lib/kiosks.ts";
import { useAuth } from "../auth/index.ts";
import { saveCameraDeviceId } from "./cameraStorage.ts";
import { enterFullscreen } from "./fullscreen.ts";
import {
  activateKiosk,
  gateBlockedItems,
  type MissingComplianceItem,
  takeoverSession,
} from "./kioskApi.ts";

export interface LaunchChoices {
  mode: KioskMode;
  lock_mode: LockMode;
  /** The camera to reopen on the station. Stored as an opaque ID only (NFR-004). */
  cameraDeviceId: string | null;
}

function errorCopy(error: unknown): string {
  if (isApiError(error, "forbidden")) {
    return "Your Operator role can't activate Kiosks. Ask an Admin to allow it.";
  }
  if (isApiError(error, "not_found")) {
    return "This Kiosk no longer exists or is turned off.";
  }
  if (isApiError(error, "validation") || isApiError(error, "conflict")) {
    return error.message;
  }
  if (isApiError(error, "network")) {
    return "The server could not be reached. Check the connection and try again.";
  }
  return "The Kiosk didn't start. Try again in a moment.";
}

/**
 * Activation for the launcher (FR-001): asks to confirm a takeover when the
 * `Kiosk` already runs, reports the DO 003 Compliance Gate, and on success
 * goes fullscreen and swaps to the new `Kiosk` session.
 */
export function useLaunchKiosk(kiosk: Kiosk | undefined) {
  const queryClient = useQueryClient();
  const { refresh } = useAuth();
  const [launching, setLaunching] = useState(false);
  const [gateMissing, setGateMissing] = useState<MissingComplianceItem[] | null>(null);
  const [takeover, setTakeover] = useState<LiveSession | null>(null);
  const [error, setError] = useState<string | null>(null);

  const activate = useCallback(
    async (choices: LaunchChoices, confirmTakeover: boolean) => {
      if (!kiosk) {
        return;
      }
      setLaunching(true);
      setError(null);
      try {
        await activateKiosk(kiosk.id, {
          mode: choices.mode,
          lock_mode: choices.lock_mode,
          takeover: confirmTakeover,
        });
      } catch (caught) {
        setLaunching(false);
        const missing = gateBlockedItems(caught);
        const holder = takeoverSession(caught);
        setTakeover(holder);
        if (missing) {
          setGateMissing(missing);
        } else if (!holder) {
          setError(errorCopy(caught));
        }
        return;
      }

      setTakeover(null);
      setGateMissing(null);
      saveCameraDeviceId(choices.cameraDeviceId);
      await enterFullscreen();
      void queryClient.invalidateQueries({ queryKey: KIOSKS_QUERY_KEY });
      try {
        // The `Kiosk` session cookie replaced the dashboard one, so the
        // session guard now routes to the station.
        await refresh();
      } catch {
        setLaunching(false);
        setError("The Kiosk started, but this page couldn't switch to it. Reload the page.");
      }
    },
    [kiosk, queryClient, refresh],
  );

  const launch = useCallback(
    (choices: LaunchChoices) => {
      if (kiosk?.active_session) {
        setTakeover(kiosk.active_session);
        return;
      }
      void activate(choices, false);
    },
    [activate, kiosk],
  );

  const confirmTakeover = useCallback(
    (choices: LaunchChoices) => void activate(choices, true),
    [activate],
  );
  const cancelTakeover = useCallback(() => setTakeover(null), []);

  return { launching, gateMissing, takeover, error, launch, confirmTakeover, cancelTakeover };
}
