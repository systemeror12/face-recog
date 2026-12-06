/**
 * Shared JSON fetch helper for the Rust backend's `/api/*` routes.
 *
 * - Sends and receives JSON with the session cookie (`credentials: "same-origin"`).
 * - Turns non-2xx answers into a typed {@link ApiError} carrying the backend's
 *   `ErrorBody` code and the `Retry-After` header (429 `locked_out`).
 * - Reports idle or revoked sessions (401 `unauthorized`) to every listener
 *   registered with {@link onSessionExpired}, so one place can return the
 *   `Operator` to sign-in (NFR-001).
 */

/** The backend's JSON error body (`src/error.rs`). */
export interface ErrorBody {
  error: string;
  message: string;
}

/** Stable error codes the backend sends today. Other codes pass through as strings. */
export type ApiErrorCode =
  | "not_found"
  | "unauthorized"
  | "invalid_credentials"
  | "reauth_failed"
  | "forbidden"
  | "locked_out"
  | "validation"
  | "compliance_gate_blocked"
  | "kiosk_takeover_required"
  | "conflict"
  | "unavailable"
  | "internal"
  | "network"
  | (string & {});

/** A failed API call. `status` is 0 when the server could not be reached. */
export class ApiError extends Error {
  readonly status: number;
  readonly code: ApiErrorCode;
  /** Seconds from the `Retry-After` header, when present. */
  readonly retryAfterSecs: number | null;
  /** The parsed JSON body, for typed conflict bodies such as the DO 003 gate. */
  readonly body: unknown;

  constructor(options: {
    status: number;
    code: ApiErrorCode;
    message: string;
    retryAfterSecs?: number | null;
    body?: unknown;
  }) {
    super(options.message);
    this.name = "ApiError";
    this.status = options.status;
    this.code = options.code;
    this.retryAfterSecs = options.retryAfterSecs ?? null;
    this.body = options.body ?? null;
  }
}

/** Whether `error` is an {@link ApiError} with the given code. */
export function isApiError(error: unknown, code?: ApiErrorCode): error is ApiError {
  return error instanceof ApiError && (code === undefined || error.code === code);
}

/**
 * Parses a `Retry-After` value: delay seconds or an HTTP date. Returns whole
 * seconds from `now`, or `null` when missing or unreadable.
 */
export function parseRetryAfter(value: string | null, now: number = Date.now()): number | null {
  if (value === null || value.trim() === "") {
    return null;
  }
  const trimmed = value.trim();
  if (/^\d+$/.test(trimmed)) {
    return Number(trimmed);
  }
  const date = Date.parse(trimmed);
  if (Number.isNaN(date)) {
    return null;
  }
  return Math.max(0, Math.ceil((date - now) / 1000));
}

type SessionExpiredListener = () => void;
const sessionExpiredListeners = new Set<SessionExpiredListener>();

/**
 * Registers a listener for 401 `unauthorized` answers on API calls that did
 * not opt out. Returns the unsubscribe function.
 */
export function onSessionExpired(listener: SessionExpiredListener): () => void {
  sessionExpiredListeners.add(listener);
  return () => {
    sessionExpiredListeners.delete(listener);
  };
}

type ApiSuccessListener = () => void;
const apiSuccessListeners = new Set<ApiSuccessListener>();

/**
 * Registers a listener for every successful API answer. The server extends
 * the dashboard idle window on each authenticated request, so the auth
 * shell uses this to track idle time. Returns the unsubscribe function.
 */
export function onApiSuccess(listener: ApiSuccessListener): () => void {
  apiSuccessListeners.add(listener);
  return () => {
    apiSuccessListeners.delete(listener);
  };
}

export interface ApiRequestOptions extends Omit<RequestInit, "body"> {
  /** Serialized as JSON. */
  json?: unknown;
  /**
   * Skip the session-expired listeners on 401. Sign-in and the startup
   * session check use this, since "not signed in" is not an expiry.
   */
  ignoreSessionExpiry?: boolean;
}

function isErrorBody(value: unknown): value is ErrorBody {
  return (
    typeof value === "object" &&
    value !== null &&
    typeof (value as ErrorBody).error === "string" &&
    typeof (value as ErrorBody).message === "string"
  );
}

async function readJson(response: Response): Promise<unknown> {
  const text = await response.text();
  if (text === "") {
    return undefined;
  }
  try {
    return JSON.parse(text) as unknown;
  } catch {
    return undefined;
  }
}

/**
 * Calls a backend route and returns the parsed JSON body (`undefined` for
 * 204). Throws {@link ApiError} for HTTP errors and network failures, and
 * rethrows aborts unchanged.
 */
export async function apiFetch<T>(path: string, options: ApiRequestOptions = {}): Promise<T> {
  const { json, ignoreSessionExpiry = false, headers, ...init } = options;
  const requestHeaders = new Headers(headers);
  requestHeaders.set("Accept", "application/json");
  if (json !== undefined) {
    requestHeaders.set("Content-Type", "application/json");
  }

  let response: Response;
  try {
    response = await fetch(path, {
      credentials: "same-origin",
      ...init,
      headers: requestHeaders,
      body: json === undefined ? undefined : JSON.stringify(json),
    });
  } catch (error) {
    if (init.signal?.aborted) {
      throw error;
    }
    throw new ApiError({
      status: 0,
      code: "network",
      message: "The server could not be reached.",
    });
  }

  const body = await readJson(response);
  if (response.ok) {
    for (const listener of [...apiSuccessListeners]) {
      listener();
    }
    return body as T;
  }

  const error = new ApiError({
    status: response.status,
    code: isErrorBody(body) ? body.error : `http_${response.status}`,
    message: isErrorBody(body) ? body.message : `Request failed with HTTP ${response.status}.`,
    retryAfterSecs: parseRetryAfter(response.headers.get("Retry-After")),
    body,
  });
  if (response.status === 401 && error.code === "unauthorized" && !ignoreSessionExpiry) {
    for (const listener of [...sessionExpiredListeners]) {
      listener();
    }
  }
  throw error;
}
