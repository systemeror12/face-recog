import { apiFetch, isApiError } from "../../lib/api.ts";
import type { Credentials, SessionResponse } from "./types.ts";

/**
 * `POST /api/auth/login`. Throws `ApiError` 401 `invalid_credentials` or
 * 429 `locked_out` with `retryAfterSecs`.
 */
export function login(credentials: Credentials): Promise<SessionResponse> {
  return apiFetch<SessionResponse>("/api/auth/login", {
    method: "POST",
    json: credentials,
    ignoreSessionExpiry: true,
  });
}

/** `POST /api/auth/logout`. Revokes the session and clears the cookie. */
export async function logout(): Promise<void> {
  await apiFetch<void>("/api/auth/logout", { method: "POST", ignoreSessionExpiry: true });
}

/**
 * `GET /api/auth/me`. Returns `null` when there is no live session
 * (401), and throws for other failures.
 */
export async function fetchSession(signal?: AbortSignal): Promise<SessionResponse | null> {
  try {
    return await apiFetch<SessionResponse>("/api/auth/me", { signal, ignoreSessionExpiry: true });
  } catch (error) {
    if (isApiError(error) && error.status === 401) {
      return null;
    }
    throw error;
  }
}
