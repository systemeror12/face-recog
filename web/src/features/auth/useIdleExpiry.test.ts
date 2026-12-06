import { renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { apiFetch } from "../../lib/api.ts";
import { mockApi } from "../../test/mockApi.ts";
import { DASHBOARD_IDLE_MS, useIdleExpiry } from "./useIdleExpiry.ts";

describe("useIdleExpiry", () => {
  beforeEach(() => {
    vi.useFakeTimers();
  });
  afterEach(() => {
    vi.useRealTimers();
  });

  it("nfr_001 probes the session once the dashboard idles past 30 minutes", () => {
    const onIdle = vi.fn();
    renderHook(() => useIdleExpiry(true, onIdle));

    vi.advanceTimersByTime(DASHBOARD_IDLE_MS - 1_000);
    expect(onIdle).not.toHaveBeenCalled();

    vi.advanceTimersByTime(10_000);
    expect(onIdle).toHaveBeenCalledTimes(1);
  });

  it("nfr_001 restarts the idle window after each successful API call", async () => {
    mockApi({ "GET /api/kiosks": { body: [] } });
    const onIdle = vi.fn();
    renderHook(() => useIdleExpiry(true, onIdle));

    vi.advanceTimersByTime(DASHBOARD_IDLE_MS - 60_000);
    await apiFetch("/api/kiosks");
    vi.advanceTimersByTime(DASHBOARD_IDLE_MS - 60_000);
    expect(onIdle).not.toHaveBeenCalled();

    vi.advanceTimersByTime(120_000);
    expect(onIdle).toHaveBeenCalledTimes(1);
  });

  it("nfr_001 stays off for Kiosk sessions", () => {
    const onIdle = vi.fn();
    renderHook(() => useIdleExpiry(false, onIdle));

    vi.advanceTimersByTime(DASHBOARD_IDLE_MS * 4);
    expect(onIdle).not.toHaveBeenCalled();
  });
});
