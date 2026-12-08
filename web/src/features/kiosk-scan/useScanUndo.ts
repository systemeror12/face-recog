import { useCallback, useEffect, useState } from "react";

import { isApiError } from "../../lib/api.ts";
import type { LockMode } from "../../lib/kiosks.ts";
import type { ReauthCredential } from "../kiosk/kioskApi.ts";
import { type UndoReasonCode, undoScan } from "./undoApi.ts";
import { type UndoWindow, useUndoWindows } from "./useUndoWindows.ts";

/** How long the Undo banner stays on screen. */
export const UNDO_BANNER_MS = 4_000;

/** The Undo in progress: picking a reason, or (`Unattended`) re-authenticating. */
export type UndoStep =
  | { kind: "reason"; item: UndoWindow }
  | { kind: "reauth"; item: UndoWindow; reason: UndoReasonCode; note?: string };

export interface UndoBanner {
  tone: "done" | "info";
  text: string;
}

function doneText(item: UndoWindow): string {
  return item.action === "check_in"
    ? `Check-in undone for ${item.fullName}`
    : `Check-out undone for ${item.fullName}`;
}

/**
 * The Guard Undo flow for the `Kiosk` station (FR-006, NFR-002). Holds the
 * active Undo windows, the reason picker, and, on an `Unattended` `Kiosk`,
 * the re-authentication step before `POST /api/kiosks/current/undo`.
 */
export function useScanUndo(lockMode: LockMode | undefined) {
  const windows = useUndoWindows();
  const { items, remove } = windows;
  const [pending, setPending] = useState<UndoStep | null>(null);
  const [banner, setBanner] = useState<UndoBanner | null>(null);

  // A step closes on its own once its window closes or the item is undone.
  const step = pending && items.some((item) => item.token === pending.item.token) ? pending : null;

  useEffect(() => {
    if (!banner) {
      return;
    }
    const timer = window.setTimeout(() => setBanner(null), UNDO_BANNER_MS);
    return () => window.clearTimeout(timer);
  }, [banner]);

  const start = useCallback((item: UndoWindow) => {
    setBanner(null);
    setPending({ kind: "reason", item });
  }, []);

  /** The Guard dock's "Undo last scan": the newest scan still in its window. */
  const startLatest = useCallback(() => {
    const latest = items[0];
    if (latest) {
      start(latest);
    } else {
      setBanner({ tone: "info", text: "No scan is inside its Undo window." });
    }
  }, [items, start]);

  const cancel = useCallback(() => setPending(null), []);

  const submit = useCallback(
    async (item: UndoWindow, reason: UndoReasonCode, note: string | undefined, credential?: ReauthCredential) => {
      try {
        await undoScan({ undo_token: item.token, reason, ...(note ? { note } : {}) }, credential);
      } catch (error) {
        // The window closed or the token was used: nothing left to undo here.
        if (isApiError(error, "conflict")) {
          remove(item.token);
          setPending(null);
          setBanner({ tone: "info", text: error.message });
          return;
        }
        throw error;
      }
      remove(item.token);
      setPending(null);
      setBanner({ tone: "done", text: doneText(item) });
    },
    [remove],
  );

  /** Picker choice. `Attended` sends now; `Unattended` asks for a password or PIN first. */
  const chooseReason = useCallback(
    async (reason: UndoReasonCode, note?: string) => {
      if (!step) {
        return;
      }
      if (lockMode === "unattended") {
        setPending({ kind: "reauth", item: step.item, reason, note });
        return;
      }
      await submit(step.item, reason, note);
    },
    [lockMode, step, submit],
  );

  /** `ReauthModal` submit on an `Unattended` `Kiosk`. Throws for the modal to show. */
  const submitReauth = useCallback(
    async (credential: ReauthCredential) => {
      if (step?.kind !== "reauth") {
        return;
      }
      await submit(step.item, step.reason, step.note, credential);
    },
    [step, submit],
  );

  return {
    items,
    add: windows.add,
    step,
    banner,
    start,
    startLatest,
    cancel,
    chooseReason,
    submitReauth,
  };
}

export type ScanUndo = ReturnType<typeof useScanUndo>;
