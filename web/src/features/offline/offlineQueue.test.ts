import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { createOfflineQueue, type NewQueuedEntry, type QueuedManualCheckIn } from "./offlineQueue.ts";
import { createFakeIndexedDb } from "./testing/fakeIndexedDb.ts";

const KIOSK = "10000000-0000-4000-8000-000000000001";
const OTHER_KIOSK = "10000000-0000-4000-8000-000000000002";

function entry(value: string, kioskId = KIOSK): NewQueuedEntry {
  return {
    kind: "manual_check_in",
    kiosk_id: kioskId,
    mode: "auto",
    identifier_type: "PASS_NO",
    identifier_value: value,
    reason: "offline_capture",
  };
}

describe("offlineQueue", () => {
  beforeEach(() => void vi.useFakeTimers({ toFake: ["Date"] }));
  afterEach(() => void vi.useRealTimers());

  it("fr_010 lists one Kiosk's entries oldest first, with the ID as tie-breaker", async () => {
    const queue = createOfflineQueue(createFakeIndexedDb().factory);
    const ids = ["c", "b", "a", "d"].map((digit) => `${digit.repeat(8)}-0000-4000-8000-000000000000`);
    const randomUUID = vi.spyOn(crypto, "randomUUID");
    const times = ["08:02", "08:01", "08:01", "08:00"];
    for (const [index, id] of ids.entries()) {
      randomUUID.mockReturnValueOnce(id as ReturnType<typeof crypto.randomUUID>);
      vi.setSystemTime(new Date(`2026-12-08T${times[index]}:00Z`));
      await queue.add(entry(`V-${index}`, index === 3 ? OTHER_KIOSK : KIOSK));
    }

    const listed = await queue.list(KIOSK);
    expect(listed.map((item) => (item as QueuedManualCheckIn).identifier_value)).toEqual(["V-2", "V-1", "V-0"]);
    expect(listed[0]).toEqual({
      ...entry("V-2"),
      client_entry_id: ids[2],
      queued_at: "2026-12-08T08:01:00.000Z",
    });
  });

  it("nfr_004 removes only the given entries", async () => {
    const db = createFakeIndexedDb();
    const queue = createOfflineQueue(db.factory);
    const first = await queue.add(entry("V-1"));
    const second = await queue.add(entry("V-2"));
    const third = await queue.add(entry("V-3"));

    await queue.remove([first.client_entry_id, third.client_entry_id, "gone-already"]);
    expect(db.rows()).toEqual([second]);
  });

  it("fr_010 rejects when the browser cannot store the entry", async () => {
    const db = createFakeIndexedDb();
    db.state.failing = true;
    await expect(createOfflineQueue(db.factory).add(entry("V-1"))).rejects.toThrow("No space left.");
    await expect(createOfflineQueue().add(entry("V-1"))).rejects.toThrow("no IndexedDB");
  });
});
