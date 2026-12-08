import { useCallback, useEffect, useState } from "react";

import type { ScanConfirmation } from "./scanProtocol.ts";

/** FR-006 default Undo window, used when the grant's times are unreadable. */
export const DEFAULT_UNDO_WINDOW_MS = 30_000;
/** Longest window the rail trusts, so a bad timestamp can't pin an item. */
const MAX_UNDO_WINDOW_MS = 120_000;

/** One recorded scan still inside its Guard Undo window. */
export interface UndoWindow {
  token: string;
  action: "check_in" | "check_out";
  fullName: string;
  recordedAt: string;
  /** Local epoch milliseconds when the window closes. */
  deadline: number;
}

/**
 * The window length from the server's own clock (`expires_at` minus
 * `recorded_at`), so a `Kiosk` clock that runs fast or slow can't shorten
 * or stretch the countdown.
 */
function windowLength(recordedAt: string, expiresAt: string): number {
  const length = Date.parse(expiresAt) - Date.parse(recordedAt);
  if (!Number.isFinite(length) || length <= 0) {
    return DEFAULT_UNDO_WINDOW_MS;
  }
  return Math.min(length, MAX_UNDO_WINDOW_MS);
}

/**
 * Every scan still inside its 30-second Undo window, newest first
 * (FR-006). Items drop out on their own when the window closes.
 */
export function useUndoWindows() {
  const [items, setItems] = useState<UndoWindow[]>([]);

  const add = useCallback((confirmation: ScanConfirmation, receivedAt: number) => {
    const grant = confirmation.undo;
    if (!grant) {
      return;
    }
    const item: UndoWindow = {
      token: grant.undo_token,
      action: grant.action,
      fullName: confirmation.full_name,
      recordedAt: confirmation.recorded_at,
      deadline: receivedAt + windowLength(confirmation.recorded_at, grant.expires_at),
    };
    setItems((current) => [item, ...current.filter((other) => other.token !== item.token)]);
  }, []);

  const remove = useCallback((token: string) => {
    setItems((current) => current.filter((item) => item.token !== token));
  }, []);

  useEffect(() => {
    if (items.length === 0) {
      return;
    }
    const next = Math.min(...items.map((item) => item.deadline));
    const timer = window.setTimeout(
      () => {
        const now = Date.now();
        setItems((current) => current.filter((item) => item.deadline > now));
      },
      Math.max(0, next - Date.now()),
    );
    return () => window.clearTimeout(timer);
  }, [items]);

  return { items, add, remove };
}
