import { createContext, useContext } from "react";

import type { Permission } from "./permissions.ts";
import type { AuthState, Credentials, SessionResponse, SignedOutReason } from "./types.ts";

export interface AuthContextValue {
  state: AuthState;
  /** The live session, or `null` while loading or signed out. */
  session: SessionResponse | null;
  /** Signs in. Throws `ApiError` (`invalid_credentials`, `locked_out`, `network`). */
  signIn(credentials: Credentials): Promise<SessionResponse>;
  /** Revokes the session on the server and returns to sign-in. */
  signOut(): Promise<void>;
  /**
   * Re-reads `GET /api/auth/me`, for example after `Kiosk` activation swaps
   * the dashboard cookie for a `Kiosk` session. Resolves to the new session,
   * or `null` (and signs out locally) when none is live.
   */
  refresh(): Promise<SessionResponse | null>;
  /** Clears the local session without a server call, for example after `Kiosk` exit. */
  endSession(reason: SignedOutReason): void;
  /** Whether the live session holds `permission`. */
  can(permission: Permission): boolean;
}

export const AuthContext = createContext<AuthContextValue | null>(null);

/** Reads the auth context. Throws outside `AuthProvider`. */
export function useAuth(): AuthContextValue {
  const value = useContext(AuthContext);
  if (value === null) {
    throw new Error("useAuth must be used inside <AuthProvider>");
  }
  return value;
}
