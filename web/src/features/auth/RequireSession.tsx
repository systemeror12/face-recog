import type { ReactNode } from "react";
import { Navigate, useLocation } from "react-router";

import { PATHS } from "../../navigation.ts";
import { useAuth } from "./authContext.ts";
import { homePathFor, type SignInLocationState } from "./destination.ts";
import type { SessionKind } from "./types.ts";

export interface RequireSessionProps {
  /** The session kind this subtree serves. Others go to their own home. */
  kind: SessionKind;
  children: ReactNode;
}

/**
 * Sends signed-out visitors to sign-in and keeps each session kind on its
 * own surface: a `Kiosk` session only sees the station, and a dashboard
 * session never sees it. After an expiry the current page rides along in
 * router state (never in the URL) so sign-in can return to it.
 */
export function RequireSession({ kind, children }: RequireSessionProps) {
  const { state } = useAuth();
  const location = useLocation();

  if (state.status === "loading") {
    return (
      <div role="status" className="grid min-h-dvh place-items-center text-muted">
        Checking your session…
      </div>
    );
  }

  if (state.status === "signed_out") {
    const from =
      state.reason === "signed_out" ? undefined : `${location.pathname}${location.search}`;
    const signInState: SignInLocationState = { from };
    return <Navigate to={PATHS.signIn} replace state={signInState} />;
  }

  if (state.session.session.kind !== kind) {
    return <Navigate to={homePathFor(state.session)} replace />;
  }

  return children;
}
