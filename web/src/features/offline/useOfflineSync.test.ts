import { act, renderHook, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

import { mockApi } from "../../test/mockApi.ts";
import { createOfflineQueue } from "./offlineQueue.ts";
import { createFakeIndexedDb } from "./testing/fakeIndexedDb.ts";
import { useOfflineSync } from "./useOfflineSync.ts";

const KIOSK = "10000000-0000-4000-8000-000000000001";

describe("useOfflineSync", () => {
  it("fr_010 reports parked entries to the Offline Sync Exceptions seam", async () => {
    mockApi({
      "POST /api/kiosks/current/offline-replay": async (request) => {
        const { entries } = (await request.json()) as { entries: Array<{ client_entry_id: string }> };
        return {
          body: {
            received_at: "2026-12-08T08:00:00Z",
            results: entries.map(({ client_entry_id }, index) => ({
              index,
              client_entry_id,
              status: "parked",
              exception_id: `exception-${index}`,
              failure_code: "person_not_found",
              message: "No Person has this identifier.",
            })),
          },
        };
      },
    });
    const queue = createOfflineQueue(createFakeIndexedDb().factory);
    const onExceptionsParked = vi.fn();
    const { result } = renderHook(() => useOfflineSync({ kioskId: KIOSK, onExceptionsParked, queue }));

    act(() => result.current.reportConnection("reconnecting"));
    await act(async () => {
      await result.current.enqueue({
        kind: "manual_check_in",
        kiosk_id: KIOSK,
        mode: "auto",
        identifier_type: "PASS_NO",
        identifier_value: "V-014",
        reason: "offline_capture",
      });
    });
    await waitFor(() => expect(result.current.pendingCount).toBe(1));
    expect(result.current).toMatchObject({ offline: true, phase: "idle", parkedCount: 0 });

    act(() => result.current.reportConnection("live"));
    await waitFor(() => expect(result.current.parkedCount).toBe(1));
    expect(onExceptionsParked).toHaveBeenCalledTimes(1);
    expect(onExceptionsParked).toHaveBeenCalledWith([
      expect.objectContaining({
        identifier: "PASS_NO:V-014",
        exceptionId: "exception-0",
        failureCode: "person_not_found",
      }),
    ]);
    await waitFor(() => expect(result.current).toMatchObject({ pendingCount: 0, phase: "idle" }));
    expect(result.current.lastReplaySummary).toMatchObject({ synced: 0, rejected: [] });

    act(() => result.current.dismissSummary());
    expect(result.current.lastReplaySummary).toBeNull();
    expect(result.current.parkedCount).toBe(1);
  });
});
