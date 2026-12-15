import { useQueryClient } from "@tanstack/react-query";
import { useCallback, useRef, useState } from "react";

import type { Kiosk } from "../../lib/kiosks.ts";
import { useAuth } from "../auth/index.ts";
import { mayBeUnreachable, type OfflineSync } from "../offline/index.ts";
import { leaveFullscreen } from "./fullscreen.ts";
import {
  CURRENT_KIOSK_QUERY_KEY,
  exitKiosk,
  type GuardAction,
  type ReauthCredential,
  switchKioskMode,
  unlockingAction,
  unlockRail,
} from "./kioskApi.ts";
import { GUARD_ACTION_LABELS } from "./kioskLabels.ts";
import type { ModeChange } from "./ModeSwitchDialog.tsx";

/** A station control waiting for `Operator` re-authentication. */
export type ReauthIntent =
  | { kind: "exit" }
  | { kind: "mode"; change: ModeChange }
  | { kind: "rail"; action: GuardAction };

/**
 * The open Guard drawer. `credential` is the secret that unlocked it on an
 * `Unattended` `Kiosk`, because each Guard call must send it again. It lives
 * only in this React state and goes away with the drawer (NFR-002).
 */
interface OpenDrawer {
  action: GuardAction;
  credential: ReauthCredential | null;
  /** An offline entry was saved. Its receipt stays up if the connection returns. */
  queued?: boolean;
}

/** Guard actions that work without the server (FR-010). `T32` adds `visitor_register`. */
const OFFLINE_ACTIONS: readonly GuardAction[] = ["manual_check_in"];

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
        title: GUARD_ACTION_LABELS[intent.action],
        description: "This Kiosk is Unattended, so Guard actions need an Operator.",
        confirmLabel: "Unlock",
      };
  }
}

/**
 * Station controls behind re-authentication (NFR-002): exit always, mode
 * changes always, and Guard rail actions only on an `Unattended` `Kiosk`.
 *
 * Offline, nothing can check a password or PIN, and the browser must not keep
 * one to compare with. So {@link OFFLINE_ACTIONS} open without one, also on an
 * `Unattended` `Kiosk` (FR-010). They only save entries, which the server
 * checks at the replay. Once the connection is back, such a drawer closes.
 */
export function useStationControls(
  kiosk: Kiosk | undefined,
  { offline, checkConnection }: Pick<OfflineSync, "offline" | "checkConnection">,
) {
  const queryClient = useQueryClient();
  const { endSession } = useAuth();
  /** Set while a confirmed exit leaves fullscreen, so that is not "lost". */
  const exitingRef = useRef(false);
  const [picking, setPicking] = useState(false);
  const [intent, setIntent] = useState<ReauthIntent | null>(null);
  const [drawer, setDrawer] = useState<OpenDrawer | null>(null);

  const unattended = kiosk?.lock_mode === "unattended";
  if (drawer && unattended && !offline && !drawer.credential && !drawer.queued) {
    // It opened offline without a secret, which every online call needs.
    setDrawer(null);
  }

  const requestExit = useCallback(() => setIntent({ kind: "exit" }), []);
  const requestModeChange = useCallback(() => setPicking(true), []);
  const cancelModeChange = useCallback(() => setPicking(false), []);
  const continueModeChange = useCallback((change: ModeChange) => {
    setPicking(false);
    setIntent({ kind: "mode", change });
  }, []);

  const requestAction = useCallback(
    (action: GuardAction) => {
      if (unattended && !(offline && OFFLINE_ACTIONS.includes(action))) {
        setIntent({ kind: "rail", action });
      } else {
        setDrawer({ action, credential: null });
      }
    },
    [offline, unattended],
  );
  /** Moves the open drawer to another Guard action without unlocking again. */
  const switchAction = useCallback(
    (action: GuardAction) => setDrawer((open) => open && { ...open, action }),
    [],
  );
  const markQueued = useCallback(() => setDrawer((open) => open && { ...open, queued: true }), []);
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
      try {
        await unlockRail(credential, unlockingAction(intent.action));
      } catch (error) {
        const usable = OFFLINE_ACTIONS.includes(intent.action) && mayBeUnreachable(error);
        if (!usable || (await checkConnection())) {
          throw error;
        }
        // The server went away while the modal was open: go on offline.
        setIntent(null);
        setDrawer({ action: intent.action, credential: null });
        return;
      }
      setIntent(null);
      setDrawer({ action: intent.action, credential });
    },
    [checkConnection, endSession, intent, queryClient],
  );

  return {
    exitingRef,
    picking,
    intent,
    openAction: drawer?.action ?? null,
    /** Re-sent with each call of the open drawer. `null` on an `Attended` `Kiosk`. */
    actionCredential: drawer?.credential ?? null,
    /** The open drawer works offline: there is no connection, or its offline receipt shows. */
    drawerOffline: offline || (drawer?.queued ?? false),
    markQueued,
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
