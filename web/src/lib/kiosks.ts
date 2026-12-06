import { useQuery } from "@tanstack/react-query";

import { apiFetch } from "./api.ts";

/** What a `Kiosk` records on a verified scan (`kiosks.mode`). */
export type KioskMode = "auto" | "check_in" | "check_out";
/** Whether Guard rail actions need re-authentication (`kiosks.lock_mode`). */
export type LockMode = "attended" | "unattended";

export interface KioskOperator {
  id: string;
  username: string;
  display_name: string;
}

/** The live session on a `Kiosk`. */
export interface LiveSession {
  operator: KioskOperator;
  activated_at: string;
  /** The session's hard 16-hour deadline. */
  expires_at: string;
}

/** A named `Kiosk` from `GET /api/kiosks` (`src/kiosks/mod.rs`). */
export interface Kiosk {
  id: string;
  name: string;
  mode: KioskMode;
  lock_mode: LockMode;
  is_active: boolean;
  last_seen_at: string | null;
  created_at: string;
  /** `null` when nobody has the `Kiosk` activated. */
  active_session: LiveSession | null;
}

/** Query key for the `Kiosk` list. Invalidate it after activation or takeover. */
export const KIOSKS_QUERY_KEY = ["kiosks"] as const;

/** `GET /api/kiosks`. Needs `kiosk.activate`. */
export function fetchKiosks(signal?: AbortSignal): Promise<Kiosk[]> {
  return apiFetch<Kiosk[]>("/api/kiosks", { signal });
}

/** The live `Kiosk` list. Pass `enabled: false` without `kiosk.activate`. */
export function useKiosks(enabled: boolean) {
  return useQuery({
    queryKey: KIOSKS_QUERY_KEY,
    queryFn: ({ signal }) => fetchKiosks(signal),
    enabled,
    refetchInterval: 30_000,
  });
}
