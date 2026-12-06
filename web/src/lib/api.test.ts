import { afterEach, describe, expect, it, vi } from "vitest";

import { mockApi } from "../test/mockApi.ts";
import { ApiError, apiFetch, onApiSuccess, onSessionExpired, parseRetryAfter } from "./api.ts";

describe("apiFetch", () => {
  const cleanups: Array<() => void> = [];
  afterEach(() => {
    cleanups.splice(0).forEach((cleanup) => cleanup());
  });

  it("nfr_001 parses Retry-After as seconds or an HTTP date", () => {
    expect(parseRetryAfter("110")).toBe(110);
    expect(parseRetryAfter(null)).toBeNull();
    expect(parseRetryAfter("soon")).toBeNull();
    const now = Date.parse("2026-12-06T00:00:00Z");
    expect(parseRetryAfter("Sun, 06 Dec 2026 00:02:00 GMT", now)).toBe(120);
  });

  it("nfr_001 turns 429 locked_out into a typed error with retryAfterSecs", async () => {
    mockApi({
      "POST /api/auth/login": {
        status: 429,
        body: { error: "locked_out", message: "Too many failed sign-ins. Try again later." },
        headers: { "Retry-After": "120" },
      },
    });

    const error = await apiFetch("/api/auth/login", { method: "POST", json: {} }).catch(
      (caught: unknown) => caught,
    );

    expect(error).toBeInstanceOf(ApiError);
    expect(error).toMatchObject({ status: 429, code: "locked_out", retryAfterSecs: 120 });
  });

  it("nfr_001 reports 401 unauthorized to session-expired listeners", async () => {
    mockApi({
      "GET /api/kiosks": { status: 401, body: { error: "unauthorized", message: "Sign in." } },
    });
    const listener = vi.fn();
    cleanups.push(onSessionExpired(listener));

    await expect(apiFetch("/api/kiosks")).rejects.toMatchObject({ code: "unauthorized" });
    expect(listener).toHaveBeenCalledTimes(1);
  });

  it("nfr_001 does not treat wrong credentials or opted-out calls as expiry", async () => {
    mockApi({
      "POST /api/auth/login": {
        status: 401,
        body: { error: "invalid_credentials", message: "Invalid username or password." },
      },
    });
    const listener = vi.fn();
    cleanups.push(onSessionExpired(listener));

    await expect(apiFetch("/api/auth/login", { method: "POST" })).rejects.toMatchObject({
      code: "invalid_credentials",
    });
    await expect(apiFetch("/api/auth/me", { ignoreSessionExpiry: true })).rejects.toMatchObject({
      code: "unauthorized",
    });
    expect(listener).not.toHaveBeenCalled();
  });

  it("nfr_001 notifies success listeners and returns undefined for 204", async () => {
    mockApi({ "POST /api/auth/logout": { status: 204 } });
    const listener = vi.fn();
    cleanups.push(onApiSuccess(listener));

    await expect(apiFetch("/api/auth/logout", { method: "POST" })).resolves.toBeUndefined();
    expect(listener).toHaveBeenCalledTimes(1);
  });

  it("nfr_007 maps network failures to a network error", async () => {
    vi.stubGlobal("fetch", vi.fn().mockRejectedValue(new TypeError("Failed to fetch")));

    await expect(apiFetch("/api/kiosks")).rejects.toMatchObject({ status: 0, code: "network" });
  });
});
