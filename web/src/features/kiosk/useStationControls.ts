import { useQueryClient } from "@tanstack/react-query";
import { useCallback, useRef, useState } from "react";

import type { Kiosk } from "../../lib/kiosks.ts";
import { useAuth } from "../auth/index.ts";
import { leaveFullscreen } from "./fullscreen.ts";
import {
  CURRENT_KIOSK_QUERY_KEY,
  exitKiosk,
  type RailAction,
  type ReauthCredential,
  switchKioskMode,
  unlockRail,
} from "./kioskApi.ts";
import { RAIL_ACTION_LABELS } from "./kioskLabels.ts";
import type { ModeChange } from "./ModeSwitchDialog.tsx";

/** A station control waiting for `Operator` re-authentication. */
export type ReauthIntent =
  | { kind: "exit" }
  | { kind: "mode"; change: ModeChange }
  | { kind: "rail"; action: RailAction };

/**
 * The open Guard drawer. `credential` is the secret that unlocked it on an
 * `Unattended` `Kiosk`, because each Guard call must send it again. It lives
 * only in this React state and goes away with the drawer (NFR-002).
 */
interface OpenDrawer {
  action: RailAction;
  credential: ReauthCredential | null;
}

export interface ReauthCopy {
  title: string;
  description: string;
  confirmLabel: string;
}

export function reauthCopy(intent: ReauthIntent): ReauthCopy {
  switch (intent.kind) {
    case "exit":
      return {
        title: "Exit Kiosk",
        description: "Leaving fullscreen ends this Kiosk session. Confirm it is you.",
        confirmLabel: "Exit Kiosk",
      };
    case "mode":
      return {
        title: "Change Kiosk mode",
        description: "Mode changes need an Operator. Confirm it is you.",
        confirmLabel: "Change mode",
      };
    case "rail":
      return {
        title: RAIL_ACTION_LABELS[intent.action],
        description: "This Kiosk is Unattended, so Guard actions need an Operator.",
        confirmLabel: "Unlock",
      };
  }
}

/**
 * Station controls behind re-authentication (NFR-002): exit always, mode
 * changes always, and Guard rail actions only on an `Unattended` `Kiosk`.
 */
export function useStationControls(kiosk: Kiosk | undefined) {
  const queryClient = useQueryClient();
  const { endSession } = useAuth();
  /** Set while a confirmed exit leaves fullscreen, so that is not "lost". */
  const exitingRef = useRef(false);
  const [picking, setPicking] = useState(false);
  const [intent, setIntent] = useState<ReauthIntent | null>(null);
  const [drawer, setDrawer] = useState<OpenDrawer | null>(null);

  const requestExit = useCallback(() => setIntent({ kind: "exit" }), []);
  const requestModeChange = useCallback(() => setPicking(true), []);
  const cancelModeChange = useCallback(() => setPicking(false), []);
  const continueModeChange = useCallback((change: ModeChange) => {
    setPicking(false);
    setIntent({ kind: "mode", change });
  }, []);

  const requestAction = useCallback(
    (action: RailAction) => {
      if (kiosk?.lock_mode === "unattended") {
        setIntent({ kind: "rail", action });
      } else {
        setDrawer({ action, credential: null });
      }
    },
    [kiosk?.lock_mode],
  );
  /** Moves the open drawer to another Guard action without unlocking again. */
  const switchAction = useCallback(
    (action: RailAction) => setDrawer((open) => open && { ...open, action }),
    [],
  );
  const closeAction = useCallback(() => setDrawer(null), []);
  const cancelReauth = useCallback(() => setIntent(null), []);

  const submitReauth = useCallback(
    async (credential: ReauthCredential) => {
      if (!intent) {
        return;
      }
      if (intent.kind === "exit") {
        exitingRef.current = true;
        try {
          await exitKiosk(credential);
        } catch (error) {
          exitingRef.current = false;
          throw error;
        }
        await leaveFullscreen();
        endSession("signed_out");
        return;
      }
      if (intent.kind === "mode") {
        const switched = await switchKioskMode(credential, intent.change);
        queryClient.setQueryData(CURRENT_KIOSK_QUERY_KEY, switched.kiosk);
        setIntent(null);
        // A drawer opened while Attended has no secret for an Unattended Kiosk.
        setDrawer(null);
        return;
      }
      await unlockRail(credential, intent.action);
      setIntent(null);
      setDrawer({ action: intent.action, credential });
    },
    [endSession, intent, queryClient],
  );

  return {
    exitingRef,
    picking,
    intent,
    openAction: drawer?.action ?? null,
    /** Re-sent with each call of the open drawer. `null` on an `Attended` `Kiosk`. */
    actionCredential: drawer?.credential ?? null,
    requestExit,
    requestModeChange,
    cancelModeChange,
    continueModeChange,
    requestAction,
    switchAction,
    closeAction,
    cancelReauth,
    submitReauth,
  };
}
