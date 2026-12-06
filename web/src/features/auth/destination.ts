import { PATHS } from "../../navigation.ts";
import type { SessionResponse } from "./types.ts";

/** Router state that carries the page to return to after sign-in. */
export interface SignInLocationState {
  from?: string;
}

/** Where a session lands by default: the `Kiosk` station or the dashboard. */
export function homePathFor(session: SessionResponse): string {
  return session.session.kind === "kiosk" ? PATHS.kioskStation : PATHS.home;
}

/**
 * The page to open after sign-in. Only same-origin app paths are honored,
 * and a `Kiosk` session always opens the station.
 */
export function destinationAfterSignIn(session: SessionResponse, state: unknown): string {
  const home = homePathFor(session);
  if (session.session.kind === "kiosk") {
    return home;
  }
  const from = (state as SignInLocationState | null)?.from;
  if (
    typeof from === "string" &&
    from.startsWith("/") &&
    !from.startsWith("//") &&
    !from.startsWith(PATHS.signIn) &&
    !from.startsWith(PATHS.kioskStation)
  ) {
    return from;
  }
  return home;
}
