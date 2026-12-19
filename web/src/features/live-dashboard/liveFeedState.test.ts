import { describe, expect, it } from "vitest";

import { applyEvent, feedFromSnapshot, feedReducer, upsertRecord } from "./liveFeedState.ts";
import {
  attendanceEvent,
  headcount,
  recordFixture,
  snapshotFixture,
  spoofEvent,
  spoofFixture,
  syncExceptionEvent,
} from "./testing/fixtures.ts";

const LATER = recordFixture({
  id: "30000000-0000-4000-8000-000000000002",
  full_name: "Pat Personnel",
  person_type: "personnel",
  academic_level: null,
  personnel_subtype: "faculty",
  time_in: "2026-12-07T23:30:00Z",
  updated_at: "2026-12-07T23:30:00Z",
});

describe("liveFeedState", () => {
  it("fr_008 drops events the snapshot already covers", () => {
    const feed = feedFromSnapshot(snapshotFixture({ sequence: 10 }));
    const stale = applyEvent(feed, attendanceEvent(10, LATER, headcount(2)));
    expect(stale).toBe(feed);

    const fresh = applyEvent(feed, attendanceEvent(11, LATER, headcount(2)));
    expect(fresh.sequence).toBe(11);
    expect(fresh.records.map((record) => record.full_name)).toEqual(["Pat Personnel", "Sam Student"]);
    expect(fresh.headcount.present).toBe(2);
  });

  it("fr_008 replaces a record by id on checkout and Undo, keeping newest check-in first", () => {
    let feed = feedFromSnapshot(snapshotFixture());
    feed = applyEvent(feed, attendanceEvent(11, LATER, headcount(2)));
    const undone = { ...LATER, status: "voided" as const, updated_at: "2026-12-07T23:30:20Z" };
    feed = applyEvent(feed, attendanceEvent(12, undone, headcount(1), "undone"));

    expect(feed.records).toHaveLength(2);
    expect(feed.records[0]).toMatchObject({ id: LATER.id, status: "voided" });
    expect(feed.headcount.present).toBe(1);
  });

  it("fr_008 ignores an older copy of a record already newer in the feed", () => {
    const newer = recordFixture({ status: "closed", updated_at: "2026-12-08T01:00:00Z" });
    const older = recordFixture({ status: "open", updated_at: "2026-12-07T23:02:00Z" });
    expect(upsertRecord([newer], older)).toEqual([newer]);
  });

  it("fr_008 moves only the headcount for an earlier day and flags a later day for reload", () => {
    const feed = feedFromSnapshot(snapshotFixture());
    const yesterday = recordFixture({ id: "30000000-0000-4000-8000-000000000009", attendance_date: "2026-12-07" });
    const corrected = applyEvent(feed, attendanceEvent(11, yesterday, headcount(1), "corrected"));
    expect(corrected.records).toHaveLength(1);
    expect(corrected.dayRolledOver).toBe(false);

    const tomorrow = recordFixture({ id: "30000000-0000-4000-8000-000000000010", attendance_date: "2026-12-09" });
    expect(applyEvent(feed, attendanceEvent(11, tomorrow, headcount(1))).dayRolledOver).toBe(true);
  });

  it("fr_008 prepends new spoof alerts once and keeps newest first", () => {
    const early = spoofFixture();
    const late = spoofFixture({
      scan_event_id: "50000000-0000-4000-8000-000000000002",
      kiosk_name: "Main Gate",
      occurred_at: "2026-12-08T00:05:00Z",
    });
    let feed = feedFromSnapshot(snapshotFixture({ spoof_alerts: [early] }));
    feed = applyEvent(feed, spoofEvent(11, late));
    feed = applyEvent(feed, spoofEvent(12, late));

    expect(feed.spoofAlerts.map((alert) => alert.kiosk_name)).toEqual(["Main Gate", "Back Gate"]);
  });

  it("fr_008 fr_010 moves the pending count and the revision when an exception is parked or resolved", () => {
    const feed = feedReducer(null, { type: "snapshot", snapshot: snapshotFixture({ pending_sync_exceptions: 1 }) });
    const reduce = (current: typeof feed, event: ReturnType<typeof syncExceptionEvent>) =>
      feedReducer(current, { type: "event", event });
    const parked = reduce(feed, syncExceptionEvent(11, "sync_exception_parked", 2));
    expect(parked?.pendingSyncExceptions).toBe(2);
    const resolved = reduce(parked, syncExceptionEvent(12, "sync_exception_resolved", 1));
    expect(resolved?.pendingSyncExceptions).toBe(1);

    const resynced = feedReducer(resolved, { type: "snapshot", snapshot: snapshotFixture({ sequence: 1 }) });
    const revisions = [feed, parked, resolved, resynced].map((state) => state?.syncExceptionsRevision);
    expect(revisions).toEqual([1, 2, 3, 4]);
  });

  it("fr_008 replaces all state when a new snapshot arrives", () => {
    const first = feedReducer(null, { type: "snapshot", snapshot: snapshotFixture() });
    const afterEvent = feedReducer(first, { type: "event", event: attendanceEvent(11, LATER, headcount(2)) });
    const resynced = feedReducer(afterEvent, {
      type: "snapshot",
      snapshot: snapshotFixture({ sequence: 3, attendance_records: [], headcount: headcount(0) }),
    });

    expect(resynced).toMatchObject({ sequence: 3, records: [], headcount: { present: 0 } });
    expect(feedReducer(null, { type: "event", event: attendanceEvent(11, LATER, headcount(2)) })).toBeNull();
  });
});
