import { screen, waitFor, within } from "@testing-library/react";
import { beforeEach, describe, expect, it } from "vitest";

import { sessionFor } from "../../test/fixtures.ts";
import { callsTo, mockApi, type MockReply } from "../../test/mockApi.ts";
import { renderApp } from "../../test/renderApp.tsx";
import { formatSchoolTime } from "./labels.ts";
import type { RealtimeSnapshot } from "./realtimeApi.ts";
import { installFakeEventSource } from "./testing/fakeEventSource.ts";
import {
  attendanceEvent,
  DAY,
  headcount,
  recordFixture,
  snapshotFixture,
  spoofEvent,
  spoofFixture,
} from "./testing/fixtures.ts";

const SNAPSHOT = "/api/realtime/snapshot";
const at = (iso: string) => formatSchoolTime(iso, DAY.school_timezone);

const VISITOR = recordFixture({
  id: "30000000-0000-4000-8000-000000000002",
  person_id: "40000000-0000-4000-8000-000000000002",
  person_type: "visitor",
  academic_level: null,
  full_name: "Val Visitor",
  time_in: "2026-12-07T23:40:00Z",
  check_in_method: "manual",
  updated_at: "2026-12-07T23:40:00Z",
});

let streams: ReturnType<typeof installFakeEventSource>;

beforeEach(() => {
  streams = installFakeEventSource();
});

function adminApi(snapshot: (request: Request) => MockReply | Promise<MockReply>) {
  return mockApi({
    "GET /api/auth/me": { body: sessionFor("admin") },
    "GET /api/kiosks": { body: [] },
    [`GET ${SNAPSHOT}`]: snapshot,
  });
}

function headcountOf(label: string) {
  return within(screen.getByRole("region", { name: "Present headcount" })).getByRole("group", { name: label });
}

function recordsTable() {
  return within(screen.getByRole("region", { name: "Today's Attendance Records" }));
}

/** Waits for the records table, then for `text` inside it. */
async function findInTable(text: string) {
  return within(await screen.findByRole("region", { name: "Today's Attendance Records" })).findByText(text);
}

describe("LiveDashboardPage", () => {
  it("fr_008 loads today's records after ready and applies live check-ins and Undo without refresh", async () => {
    const fetchMock = adminApi(() => ({ body: snapshotFixture() }));
    renderApp("/live");

    await waitFor(() => expect(streams.all()).toHaveLength(1));
    const stream = streams.latest();
    expect(stream.url).toBe("/api/realtime/events");
    expect(callsTo(fetchMock, "GET", SNAPSHOT)).toHaveLength(0);

    stream.emit("ready", { sequence: 10 });
    expect(await screen.findByRole("status", { name: "Live updates: Live" })).toBeInTheDocument();
    expect(callsTo(fetchMock, "GET", SNAPSHOT)).toHaveLength(1);
    expect(within(headcountOf("Present")).getByText("1")).toBeInTheDocument();
    expect(recordsTable().getByText("Sam Student")).toBeInTheDocument();
    expect(recordsTable().getByText("Student · SHS")).toBeInTheDocument();
    expect(recordsTable().getByText(at("2026-12-07T23:02:00Z"))).toBeInTheDocument();
    expect(screen.getByText("No spoof attempts today.")).toBeInTheDocument();

    stream.emit("attendance_updated", attendanceEvent(11, VISITOR, headcount(2, 1, 0, 1)), 11);
    expect(await findInTable("Val Visitor")).toBeInTheDocument();
    expect(within(headcountOf("Present")).getByText("2")).toBeInTheDocument();
    expect(within(headcountOf("Visitors")).getByText("1")).toBeInTheDocument();
    const rows = recordsTable().getAllByRole("row");
    expect(rows[1]).toHaveTextContent("Val Visitor");
    expect(rows[1]).toHaveTextContent("Manual");
    expect(rows[2]).toHaveTextContent("Sam Student");

    const undone = { ...VISITOR, status: "voided" as const, updated_at: "2026-12-07T23:40:20Z" };
    stream.emit("attendance_updated", attendanceEvent(12, undone, headcount(1), "undone"), 12);
    expect(await findInTable("Undone")).toBeInTheDocument();
    expect(within(headcountOf("Present")).getByText("1")).toBeInTheDocument();
    expect(recordsTable().getAllByText("Val Visitor")).toHaveLength(1);
    expect(callsTo(fetchMock, "GET", SNAPSHOT)).toHaveLength(1);
  });

  it("fr_008 buffers events until the snapshot loads and drops ones it already covers", async () => {
    let release: (reply: MockReply) => void = () => {};
    adminApi(() => new Promise<MockReply>((resolve) => (release = resolve)));
    renderApp("/live");

    await waitFor(() => expect(streams.all()).toHaveLength(1));
    const stream = streams.latest();
    stream.emit("ready", { sequence: 10 });
    expect(await screen.findByText("Loading today's attendance…")).toBeInTheDocument();

    const covered = recordFixture({ full_name: "Sam Student", status: "closed", updated_at: "2026-12-08T09:00:00Z" });
    stream.emit("attendance_updated", attendanceEvent(9, covered, headcount(0), "checked_out"), 9);
    stream.emit("attendance_updated", attendanceEvent(11, VISITOR, headcount(2, 1, 0, 1)), 11);
    release({ body: snapshotFixture({ sequence: 10 }) });

    expect(await findInTable("Val Visitor")).toBeInTheDocument();
    expect(recordsTable().getAllByText("On campus")).toHaveLength(2);
    expect(recordsTable().queryByText("Checked out")).not.toBeInTheDocument();
    expect(within(headcountOf("Present")).getByText("2")).toBeInTheDocument();
  });

  it("fr_008 shows a live spoof alert badge naming the Kiosk and time", async () => {
    const earlier = spoofFixture({
      scan_event_id: "50000000-0000-4000-8000-000000000009",
      kiosk_name: "Main Gate",
      occurred_at: "2026-12-07T22:50:00Z",
    });
    adminApi(() => ({ body: snapshotFixture({ spoof_alerts: [earlier] }) }));
    renderApp("/live");

    await waitFor(() => expect(streams.all()).toHaveLength(1));
    const stream = streams.latest();
    stream.emit("ready", { sequence: 10 });
    const first = await screen.findByRole("alert");
    expect(first).toHaveTextContent(`Spoof attempt at Main Gate, ${at(earlier.occurred_at)}`);

    const alert = spoofFixture();
    stream.emit("spoof_alert", spoofEvent(11, alert), 11);
    const banner = await screen.findByRole("alert");
    await waitFor(() =>
      expect(banner).toHaveTextContent(`Spoof attempt at Back Gate, ${at(alert.occurred_at)}`),
    );
    expect(banner).toHaveTextContent("2 spoof attempts today");
    const earlierList = within(banner).getByRole("list", { name: "Earlier spoof alerts" });
    expect(earlierList).toHaveTextContent("Main Gate");
    expect(earlierList).toHaveTextContent(at(earlier.occurred_at));
  });

  it("fr_008 re-syncs from a fresh snapshot after a dropped stream and after resync", async () => {
    let snapshot: RealtimeSnapshot = snapshotFixture();
    const fetchMock = adminApi(() => ({ body: snapshot }));
    renderApp("/live");

    await waitFor(() => expect(streams.all()).toHaveLength(1));
    streams.latest().emit("ready", { sequence: 10 });
    expect(await findInTable("Sam Student")).toBeInTheDocument();

    // The server restarted while the stream was down: sequences start over.
    snapshot = snapshotFixture({
      sequence: 2,
      attendance_records: [VISITOR, recordFixture({ status: "closed", time_out: "2026-12-08T08:00:00Z" })],
      headcount: headcount(1, 0, 0, 1),
    });
    const dropped = streams.latest();
    dropped.fail();
    expect(dropped.closed).toBe(true);
    expect(await screen.findByText("Reconnecting to live updates")).toBeInTheDocument();
    expect(screen.getByRole("status", { name: "Live updates: Reconnecting…" })).toBeInTheDocument();
    expect(recordsTable().getByText("Sam Student")).toBeInTheDocument();

    await waitFor(() => expect(streams.all()).toHaveLength(2), { timeout: 3_000 });
    streams.latest().emit("ready", { sequence: 2 });
    expect(await findInTable("Val Visitor")).toBeInTheDocument();
    expect(recordsTable().getByText("Checked out")).toBeInTheDocument();
    expect(within(headcountOf("Visitors")).getByText("1")).toBeInTheDocument();
    expect(screen.queryByText("Reconnecting to live updates")).not.toBeInTheDocument();

    const later = recordFixture({
      id: "30000000-0000-4000-8000-000000000003",
      full_name: "Pat Personnel",
      person_type: "personnel",
      academic_level: null,
      personnel_subtype: "non_teaching",
      time_in: "2026-12-08T00:10:00Z",
      updated_at: "2026-12-08T00:10:00Z",
    });
    streams.latest().emit("attendance_updated", attendanceEvent(3, later, headcount(2, 0, 1, 1)), 3);
    expect(await findInTable("Pat Personnel")).toBeInTheDocument();

    const lagging = streams.latest();
    lagging.emit("resync", { skipped: 300 });
    expect(lagging.closed).toBe(true);
    await waitFor(() => expect(streams.all()).toHaveLength(3), { timeout: 3_000 });
    streams.latest().emit("ready", { sequence: 2 });
    await waitFor(() => expect(callsTo(fetchMock, "GET", SNAPSHOT)).toHaveLength(3));
    await waitFor(() => expect(recordsTable().queryByText("Pat Personnel")).not.toBeInTheDocument());
  });

  it("nfr_002 stops on session_ended and returns to sign-in when the session is gone", async () => {
    let signedIn = true;
    mockApi({
      "GET /api/auth/me": () =>
        signedIn
          ? { body: sessionFor("admin") }
          : { status: 401, body: { error: "unauthorized", message: "Sign in to continue." } },
      "GET /api/kiosks": { body: [] },
      [`GET ${SNAPSHOT}`]: { body: snapshotFixture() },
    });
    const { router } = renderApp("/live");

    await waitFor(() => expect(streams.all()).toHaveLength(1));
    const stream = streams.latest();
    stream.emit("ready", { sequence: 10 });
    expect(await findInTable("Sam Student")).toBeInTheDocument();

    signedIn = false;
    stream.emit("session_ended", {});
    expect(stream.closed).toBe(true);
    expect(await screen.findByRole("heading", { name: "Sign in" })).toBeInTheDocument();
    expect(router.state.location.pathname).toBe("/signin");
    expect(streams.all()).toHaveLength(1);
  });

  it("nfr_002 shows Live attendance only to Admins and refuses the page to a Guard", async () => {
    mockApi({
      "GET /api/auth/me": { body: sessionFor("admin") },
      "GET /api/kiosks": { body: [] },
      [`GET ${SNAPSHOT}`]: { body: snapshotFixture() },
    });
    const admin = renderApp("/");
    const manage = await screen.findByRole("navigation", { name: "Manage" });
    await admin.user.click(within(manage).getByRole("link", { name: "Live attendance" }));
    expect(admin.router.state.location.pathname).toBe("/live");
    admin.unmount();

    mockApi({
      "GET /api/auth/me": { body: sessionFor("guard") },
      "GET /api/kiosks": { body: [] },
    });
    renderApp("/live");
    expect(await screen.findByText(/Only Admins can open this page/)).toBeInTheDocument();
    expect(screen.queryByRole("link", { name: "Live attendance" })).not.toBeInTheDocument();
    expect(streams.all()).toHaveLength(1);
  });
});
