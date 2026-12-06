import { useQueryClient } from "@tanstack/react-query";
import { type ReactNode, useCallback, useEffect, useMemo, useRef, useState } from "react";

import { onSessionExpired } from "../../lib/api.ts";
import { AuthContext, type AuthContextValue } from "./authContext.ts";
import { fetchSession, login, logout } from "./authApi.ts";
import type { Permission } from "./permissions.ts";
import type { AuthState, Credentials, SignedOutReason } from "./types.ts";
import { useIdleExpiry } from "./useIdleExpiry.ts";

/**
 * Holds the `Operator` session for the SPA (NFR-001, NFR-002).
 *
 * - Reads `GET /api/auth/me` once on load.
 * - Returns to sign-in with an `expired` reason when any API call answers
 *   401 `unauthorized`, or when the dashboard idles past 30 minutes and the
 *   server confirms the session is gone.
 * - Clears every cached query on sign-out or expiry, so no data from the
 *   previous session stays in memory.
 */
export function AuthProvider({ children }: { children: ReactNode }) {
  const queryClient = useQueryClient();
  const [state, setState] = useState<AuthState>({ status: "loading" });
  const signedInRef = useRef(false);

  useEffect(() => {
    signedInRef.current = state.status === "signed_in";
  }, [state.status]);

  const endSession = useCallback(
    (reason: SignedOutReason) => {
      queryClient.clear();
      setState({ status: "signed_out", reason });
    },
    [queryClient],
  );

  useEffect(() => {
    const controller = new AbortController();
    fetchSession(controller.signal)
      .then((session) => {
        setState(
          session ? { status: "signed_in", session } : { status: "signed_out", reason: "initial" },
        );
      })
      .catch(() => {
        if (!controller.signal.aborted) {
          setState({ status: "signed_out", reason: "initial" });
        }
      });
    return () => controller.abort();
  }, []);

  useEffect(
    () =>
      onSessionExpired(() => {
        if (signedInRef.current) {
          signedInRef.current = false;
          endSession("expired");
        }
      }),
    [endSession],
  );

  const refresh = useCallback(async () => {
    const session = await fetchSession();
    if (session) {
      setState({ status: "signed_in", session });
    } else if (signedInRef.current) {
      endSession("expired");
    }
    return session;
  }, [endSession]);

  const probeIdle = useCallback(() => {
    refresh().catch(() => {
      // Unreachable server: keep the session; the next API call decides.
    });
  }, [refresh]);

  const session = state.status === "signed_in" ? state.session : null;
  useIdleExpiry(session?.session.kind === "dashboard", probeIdle);

  const signIn = useCallback(
    async (credentials: Credentials) => {
      const next = await login(credentials);
      queryClient.clear();
      setState({ status: "signed_in", session: next });
      return next;
    },
    [queryClient],
  );

  const signOut = useCallback(async () => {
    try {
      await logout();
    } finally {
      endSession("signed_out");
    }
  }, [endSession]);

  const can = useCallback(
    (permission: Permission) => session?.permissions.includes(permission) ?? false,
    [session],
  );

  const value = useMemo<AuthContextValue>(
    () => ({ state, session, signIn, signOut, refresh, endSession, can }),
    [state, session, signIn, signOut, refresh, endSession, can],
  );

  return <AuthContext.Provider value={value}>{children}</AuthContext.Provider>;
}
