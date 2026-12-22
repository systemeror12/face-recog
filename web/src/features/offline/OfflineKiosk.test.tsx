import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { Kiosk } from "../../lib/kiosks.ts";
import { kioskFixture, sessionFor } from "../../test/fixtures.ts";
import { callsTo, mockApi, type MockHandler, type MockReply, type MockRoutes } from "../../test/mockApi.ts";
import { renderApp } from "../../test/renderApp.tsx";
import { installFakeCamera, uninstallFakeBrowser } from "../kiosk/testing/fakeBrowser.ts";
import { installFakeScanSocket, server } from "../kiosk-scan/testing/fakeScanSocket.ts";
import { FAKE_LRN, foundFixture } from "../manual-checkin/testing/fixtures.ts";
import { NEW_VISITOR, VISIT, visitorFixture } from "../visitors/testing/fixtures.ts";
import { contactField, fillVisit, fillVisitor, searchField as visitorSearchField } from "../visitors/testing/visitorForm.ts";
import { createOfflineQueue, type NewQueuedEntry, type QueuedManualCheckIn } from "./offlineQueue.ts";
import type { ReplayResult, ReplayStatus } from "./offlineReplayApi.ts";
import { OFFLINE_TITLE } from "./OfflineBanner.tsx";
import { createFakeIndexedDb } from "./testing/fakeIndexedDb.ts";

vi.mock("../kiosk-scan/frameCapture.ts", () => ({
  captureFrame: vi.fn(async () => new Uint8Array([0xff, 0xd8, 0xff, 0xd9]).buffer),
}));

const REPLAY = "/api/kiosks/current/offline-replay";
const UNLOCK = "/api/kiosks/current/rail-unlock";
const LOOKUP = "/api/kiosks/current/manual-check-in/lookup";
const VISITOR_SEARCH = "/api/kiosks/current/visitors/search";
const KIOSK = kioskFixture().id;
const UNREACHABLE: MockHandler = () => {
  throw new TypeError("Failed to fetch");
};

interface ReplayBody {
  client_sent_at: string;
  entries: QueuedManualCheckIn[];
}

/** Answers a replay with one status per identifier value. The default is `synced`. */
function replayAs(statuses: Record<string, Partial<ReplayResult> & { status: ReplayStatus }> = {}) {
  return async (request: Request): Promise<MockReply> => {
    const { entries } = (await request.json()) as ReplayBody;
    const results = entries.map((entry, index) => ({
      index,
      client_entry_id: entry.client_entry_id,
      outcome: null,
      record_id: null,
      exception_id: null,
      failure_code: null,
      message: null,
      status: "synced",
      ...statuses[entry.identifier_value],
    }));
    return { body: { received_at: new Date().toISOString(), results } };
  };
}

function entry(value: string, overrides: Partial<QueuedManualCheckIn> = {}): NewQueuedEntry {
  return {
    kind: "manual_check_in",
    kiosk_id: KIOSK,
    mode: "auto",
    identifier_type: "STUDENT_NO",
    identifier_value: value,
    reason: "offline_capture",
    ...overrides,
  };
}

type User = ReturnType<typeof renderApp>["user"];

describe("Offline Kiosk", () => {
  let db: ReturnType<typeof createFakeIndexedDb>;
  let sockets: ReturnType<typeof installFakeScanSocket>;
  let routes: MockRoutes;

  beforeEach(() => {
    window.localStorage.clear();
    db = createFakeIndexedDb();
    vi.stubGlobal("indexedDB", db.factory);
    installFakeCamera();
    sockets = installFakeScanSocket();
  });
  afterEach(() => {
    uninstallFakeBrowser();
  });

  /** Opens the station. Change `routes` later to change what the server answers. */
  function openStation(overrides: MockRoutes = {}, kiosk: Kiosk = kioskFixture()) {
    routes = {
      "GET /health": { body: { status: "ok", database: "ok", version: "0.1.0" } },
      [`POST ${REPLAY}`]: replayAs(),
      [`POST ${UNLOCK}`]: { body: {} },
      [`POST ${LOOKUP}`]: { body: foundFixture() },
      ...overrides,
    };
    const live: MockRoutes = Object.fromEntries(
      Object.keys(routes).map((key) => [
        key,
        (request: Request) => {
          const handler = routes[key] ?? {};
          return typeof handler === "function" ? handler(request) : handler;
        },
      ]),
    );
    const fetchMock = mockApi({
      "GET /api/auth/me": { body: { ...sessionFor("guard", "kiosk"), has_pin: true } },
      "GET /api/kiosks/current": { body: kiosk },
      ...live,
    });
    return { fetchMock, ...renderApp("/kiosk") };
  }

  const ready = async () => {
    const socket = await sockets.opened();
    server(() => {
      socket.serverOpen();
      socket.serverSend({
        type: "ready",
        kiosk_id: KIOSK,
        mode: "auto",
        stability_lock_ms: 750,
        zone: { left: 0.25, top: 0.15, right: 0.75, bottom: 0.85 },
        max_frame_bytes: 1024,
      });
    });
    return socket;
  };
  /** The server goes away: no HTTP, and the scan socket drops. */
  const drop = async () => {
    const socket = await ready();
    routes["GET /health"] = UNREACHABLE;
    routes[`POST ${REPLAY}`] = UNREACHABLE;
    routes[`POST ${UNLOCK}`] = UNREACHABLE;
    server(() => socket.serverClose(1006));
    return socket;
  };
  const restore = (replay: MockHandler = replayAs()) => {
    routes["GET /health"] = { body: { status: "ok", database: "ok", version: "0.1.0" } };
    routes[`POST ${REPLAY}`] = replay;
  };
  /** Answers the next scan socket, or the one that already waits for an answer. */
  const reconnect = async () => {
    await waitFor(() => expect(sockets.latest().readyState).toBe(WebSocket.CONNECTING), { timeout: 2_500 });
    await ready();
  };

  const banner = () => screen.queryByText(OFFLINE_TITLE);
  const replays = (fetchMock: ReturnType<typeof mockApi>): ReplayBody[] =>
    callsTo(fetchMock, "POST", REPLAY).map(([, init]) => JSON.parse(String(init?.body)));
  const searchField = () => screen.getByLabelText("ID, name, or QR code");
  const openDrawer = async (user: User, name: string | RegExp = "Manual Check-In") =>
    user.click(await screen.findByRole("button", { name }));
  async function queueEntry(user: User, text: string) {
    await user.type(searchField(), `${text}{Enter}`);
    await user.click(await screen.findByRole("button", { name: /^Record/ }));
    await screen.findByText(/Saved on this Kiosk\. It is sent/);
    await user.click(screen.getByRole("button", { name: "Done" }));
  }

  it("fr_010 shows the amber banner and stops scanning when the socket drops, then backs off and recovers", async () => {
    openStation();
    await screen.findByText(/Camera on,/);
    const first = await ready();
    await waitFor(() => expect(first.sent).toHaveLength(1));
    expect(banner()).not.toBeInTheDocument();

    server(() => first.serverClose(1006));
    expect(screen.getByRole("alert")).toHaveTextContent("Kiosk Offline \u2014 Reconnecting...");
    expect(screen.getByRole("alert").closest("div.bg-\\[\\#a35b00\\]")).not.toBeNull();
    expect(screen.getByRole("button", { name: "Manual Check-In" })).toBeEnabled();
    expect(screen.getByRole("progressbar", { name: "Hold still to scan" })).toHaveAttribute("aria-valuenow", "0");

    await waitFor(() => expect(sockets.instances).toHaveLength(2), { timeout: 2_500 });
    server(() => sockets.latest().serverClose(1006));
    // The second wait is twice as long as the first.
    await new Promise((resolve) => setTimeout(resolve, 1_300));
    expect(sockets.instances).toHaveLength(2);
    expect(first.sent).toHaveLength(1);
    expect(banner()).toBeInTheDocument();

    await reconnect();
    await waitFor(() => expect(banner()).not.toBeInTheDocument());
    await waitFor(() => expect(sockets.latest().sent).toHaveLength(1));
  }, 10_000);

  it("fr_010 goes offline with the browser's network and waits for the server to answer", async () => {
    openStation();
    await screen.findByText(/Camera on,/);
    const socket = await ready();
    routes["GET /health"] = UNREACHABLE;

    act(() => void window.dispatchEvent(new Event("offline")));
    expect(banner()).toBeInTheDocument();
    expect(socket.closedWith).toBe(1000);
    expect(sockets.instances).toHaveLength(1);

    act(() => void window.dispatchEvent(new Event("online")));
    await waitFor(() => expect(sockets.instances).toHaveLength(2));
    expect(banner()).toBeInTheDocument();
    restore();
    await waitFor(() => expect(banner()).not.toBeInTheDocument(), { timeout: 4_500 });
  }, 10_000);

  it("fr_010 nfr_004 queues offline entries, replays them oldest first, and clears them at once", async () => {
    const setItem = vi.spyOn(Storage.prototype, "setItem");
    const { fetchMock, user } = openStation({}, kioskFixture({ mode: "check_in" }));
    await screen.findByText(/Camera on,/);
    await drop();

    await openDrawer(user);
    await queueEntry(user, "PASS_NO:V-014");
    await openDrawer(user);
    await user.click(screen.getByRole("radio", { name: "Employee No." }));
    await queueEntry(user, "E-0042");
    expect(screen.getByText("2 saved entries waiting to be sent")).toBeInTheDocument();
    expect(callsTo(fetchMock, "POST", LOOKUP)).toHaveLength(0);

    const stored = db.rows();
    expect(stored).toHaveLength(2);
    for (const row of stored) {
      // Only these keys: no name, photo, LRN, embedding, or Person ID.
      expect(Object.keys(row).sort()).toEqual([
        "client_entry_id",
        "identifier_type",
        "identifier_value",
        "kind",
        "kiosk_id",
        "mode",
        "queued_at",
        "reason",
      ]);
      expect(row).toMatchObject({ kind: "manual_check_in", mode: "check_in", reason: "offline_capture" });
      expect(row.client_entry_id).toMatch(/^[0-9a-f-]{36}$/);
      expect(row.queued_at).toMatch(/^\d{4}-\d\d-\d\dT[\d:.]+Z$/);
    }

    restore();
    await reconnect();
    expect(await screen.findByText("2 saved entries recorded.")).toBeInTheDocument();
    expect(banner()).not.toBeInTheDocument();
    expect(db.rows()).toEqual([]);
    const sent = replays(fetchMock).at(-1);
    expect(sent?.client_sent_at).toMatch(/Z$/);
    expect(sent?.entries.map((item) => [item.identifier_type, item.identifier_value])).toEqual([
      ["PASS_NO", "V-014"],
      ["EMPLOYEE_NO", "E-0042"],
    ]);
    expect(sent?.entries[0]).not.toHaveProperty("kiosk_id");
    expect(window.localStorage).toHaveLength(0);
    expect(setItem).not.toHaveBeenCalled();
  }, 15_000);

  it("nfr_004 refuses an LRN offline and writes nothing to browser storage", async () => {
    const { user } = openStation();
    await screen.findByText(/Camera on,/);
    await drop();
    await openDrawer(user);

    for (const text of [`LRN:${FAKE_LRN}`, FAKE_LRN]) {
      await user.clear(searchField());
      await user.type(searchField(), `${text}{Enter}`);
      expect(await screen.findByText(/An LRN can't be saved offline/)).toBeInTheDocument();
      expect(screen.queryByRole("button", { name: /^Record/ })).not.toBeInTheDocument();
    }
    expect(document.body).not.toHaveTextContent(FAKE_LRN);
    expect(db.rows()).toEqual([]);
    expect(window.localStorage).toHaveLength(0);
  }, 10_000);

  it("fr_010 reads a plain ID again when the Guard changes its type", async () => {
    const { user } = openStation();
    await screen.findByText(/Camera on,/);
    await drop();
    await openDrawer(user);
    await user.type(searchField(), "V-014{Enter}");
    expect(await screen.findByText("STUDENT_NO:V-014")).toBeInTheDocument();
    expect(screen.getByRole("radio", { name: "Offline capture" })).toBeChecked();

    await user.click(screen.getByRole("radio", { name: "Pass No." }));
    await queueEntry(user, "V-014");
    expect(db.rows()).toMatchObject([{ identifier_type: "PASS_NO", identifier_value: "V-014" }]);
  }, 10_000);

  it("fr_010 nfr_004 sends leftovers on load, clears every final status, and reports parked and rejected ones", async () => {
    const queue = createOfflineQueue(db.factory);
    for (const value of ["A-1", "A-2", "A-3", "A-4", "A-5", "A-6"]) {
      await queue.add(entry(value));
    }
    const foreign = await queue.add(entry("B-1", { kiosk_id: "10000000-0000-4000-8000-000000000002" }));
    openStation({
      [`POST ${REPLAY}`]: replayAs({
        "A-2": { status: "already_synced" },
        "A-3": { status: "parked", exception_id: "e-1", failure_code: "person_not_found" },
        "A-4": { status: "already_parked", exception_id: "e-2", failure_code: "clock_skew" },
        "A-5": { status: "rejected", failure_code: "malformed_entry", message: "The queued entry could not be read." },
        "A-6": { status: "rejected", failure_code: "lrn_not_allowed", message: "An LRN cannot be used offline." },
      }),
    });

    const report = (await screen.findByText("2 saved entries recorded.")).closest('[role="alert"]');
    expect(report).toHaveTextContent("2 saved entries not recorded. Check Offline Sync Exceptions to fix them.");
    expect(report).toHaveTextContent("2 saved entries refused and not kept.");
    expect(report).toHaveTextContent("STUDENT_NO:A-5");
    expect(report).toHaveTextContent("The queued entry could not be read.");
    expect(report).not.toHaveTextContent("A-6");
    // Another Kiosk's entries stay for that Kiosk.
    expect(db.rows()).toEqual([foreign]);

    act(() => screen.getByRole("button", { name: "Dismiss" }).click());
    expect(screen.queryByRole("region", { name: "Kiosk connection" })).not.toBeInTheDocument();
  });

  it("fr_010 sends at most 200 entries at a time, oldest batch first", async () => {
    const queue = createOfflineQueue(db.factory);
    vi.useFakeTimers({ toFake: ["Date"] });
    for (let index = 0; index < 201; index += 1) {
      vi.setSystemTime(Date.parse("2026-12-08T08:00:00Z") + index);
      await queue.add(entry(`A-${index}`));
    }
    vi.useRealTimers();
    const { fetchMock } = openStation();

    expect(await screen.findByText("201 saved entries recorded.")).toBeInTheDocument();
    const batches = replays(fetchMock).map(({ entries }) => entries.map((item) => item.identifier_value));
    expect(batches.map((batch) => batch.length)).toEqual([200, 1]);
    expect(batches.flat()).toEqual(Array.from({ length: 201 }, (_, index) => `A-${index}`));
    expect(db.rows()).toEqual([]);
  });

  it.each([
    { name: "a server error", reply: { status: 500 } as MockHandler },
    { name: "a lost connection", reply: UNREACHABLE },
    { name: "an answer that settles nothing", reply: { body: { received_at: "", results: [] } } as MockHandler },
  ])("fr_010 keeps the entries after $name and sends them again", async ({ reply }) => {
    const queue = createOfflineQueue(db.factory);
    const saved = await queue.add(entry("A-1"));
    const { fetchMock } = openStation({ [`POST ${REPLAY}`]: reply });

    expect(await screen.findByText("1 saved entry not sent yet. Trying again…")).toBeInTheDocument();
    expect(db.rows()).toEqual([saved]);

    routes[`POST ${REPLAY}`] = replayAs();
    expect(await screen.findByText("1 saved entry recorded.", {}, { timeout: 2_500 })).toBeInTheDocument();
    expect(db.rows()).toEqual([]);
    const sent = replays(fetchMock).map(({ entries }) => entries[0]?.client_entry_id);
    expect(new Set(sent)).toEqual(new Set([saved.client_entry_id]));
  });

  it("fr_010 keeps the entries when the Operator may not send them or the session ended", async () => {
    const queue = createOfflineQueue(db.factory);
    const saved = await queue.add(entry("A-1"));
    const { fetchMock, unmount } = openStation({
      [`POST ${REPLAY}`]: { status: 403, body: { error: "forbidden", message: "Not allowed." } },
    });
    expect(await screen.findByText(/This Operator can't send 1 saved entry/)).toBeInTheDocument();
    expect(replays(fetchMock)).toHaveLength(1);
    unmount();

    const { router } = openStation({
      [`POST ${REPLAY}`]: { status: 401, body: { error: "unauthorized", message: "Sign in." } },
    });
    await waitFor(() => expect(router.state.location.pathname).toBe("/signin"));
    expect(db.rows()).toEqual([saved]);
  });

  it("fr_010 nfr_002 opens Manual Check-In without the unreachable password check on an Unattended Kiosk", async () => {
    const { fetchMock, user } = openStation({}, kioskFixture({ lock_mode: "unattended" }));
    await screen.findByText(/Camera on,/);
    await drop();
    expect(screen.getByText(/Manual Check-In and Walk-in Visitor open without a password or PIN/)).toBeInTheDocument();

    await openDrawer(user, /^Manual Check-In/);
    expect(screen.queryByLabelText("6-digit PIN")).not.toBeInTheDocument();
    await queueEntry(user, "STUDENT_NO:2026-00142");
    expect(db.rows()).toHaveLength(1);
    expect(callsTo(fetchMock, "POST", UNLOCK)).toHaveLength(0);

    // Other Guard actions still need the server.
    await openDrawer(user, /^Sync Exceptions/);
    await user.click(screen.getByRole("button", { name: "Cancel" }));

    // Back online the drawer that skipped the check closes, and the next one asks.
    await openDrawer(user, /^Manual Check-In/);
    restore();
    await waitFor(() => expect(banner()).not.toBeInTheDocument(), { timeout: 2_500 });
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    await openDrawer(user, /^Manual Check-In/);
    expect(screen.getByLabelText("6-digit PIN")).toBeInTheDocument();
  }, 10_000);

  it("fr_010 nfr_002 falls back to the offline drawer when the server is lost during the unlock", async () => {
    const { user } = openStation({}, kioskFixture({ lock_mode: "unattended" }));
    await screen.findByText(/Camera on,/);
    await ready();
    await openDrawer(user, /^Manual Check-In/);
    routes[`POST ${UNLOCK}`] = UNREACHABLE;
    routes["GET /health"] = UNREACHABLE;

    await user.type(screen.getByLabelText("6-digit PIN"), "482913");
    await user.click(screen.getByRole("button", { name: "Unlock" }));
    expect(await screen.findByRole("radio", { name: "Student No." })).toBeInTheDocument();
    expect(banner()).toBeInTheDocument();
  });

  it("fr_010 switches an open drawer to offline when a lookup finds the server gone, and back", async () => {
    const { user } = openStation();
    await screen.findByText(/Camera on,/);
    await ready();
    await openDrawer(user);
    routes[`POST ${LOOKUP}`] = UNREACHABLE;
    routes["GET /health"] = UNREACHABLE;
    await user.type(searchField(), "Ana{Enter}");

    expect(await screen.findByRole("radio", { name: "Student No." })).toBeInTheDocument();
    expect(searchField()).toHaveValue("");
    expect(banner()).toBeInTheDocument();

    restore();
    await waitFor(() => expect(banner()).not.toBeInTheDocument(), { timeout: 2_500 });
    expect(screen.queryByRole("radio", { name: "Student No." })).not.toBeInTheDocument();
    expect(searchField()).toBeInTheDocument();
  });

  it("fr_010 keeps the receipt up when the connection returns right after an entry is saved", async () => {
    const { user } = openStation();
    await screen.findByText(/Camera on,/);
    await drop();
    await openDrawer(user);
    await user.type(searchField(), "2026-00142{Enter}");
    await user.click(await screen.findByRole("button", { name: /^Record/ }));
    await screen.findByText(/Saved on this Kiosk\. It is sent/);

    restore();
    await waitFor(() => expect(banner()).not.toBeInTheDocument(), { timeout: 2_500 });
    expect(within(screen.getByRole("dialog")).getByText("STUDENT_NO:2026-00142")).toBeInTheDocument();
    expect(await screen.findByText("1 saved entry recorded.")).toBeInTheDocument();
    expect(db.rows()).toEqual([]);
  });

  it("fr_010 tells the Guard when the browser cannot save an entry", async () => {
    const { user } = openStation();
    await screen.findByText(/Camera on,/);
    await drop();
    await openDrawer(user);
    await user.type(searchField(), "2026-00142{Enter}");
    db.state.failing = true;
    await user.click(await screen.findByRole("button", { name: /^Record/ }));
    expect(await screen.findByText(/couldn't save the entry\. Write it down/)).toBeInTheDocument();
    expect(screen.queryByText(/It is sent when/)).not.toBeInTheDocument();
  });

  it("fr_010 fr_012 nfr_004 queues a walk-in Visitor without biometrics and replays it in order", async () => {
    const setItem = vi.spyOn(Storage.prototype, "setItem");
    const { fetchMock, user } = openStation({}, kioskFixture({ mode: "check_out" }));
    await screen.findByText(/Camera on,/);
    await drop();

    await openDrawer(user, "Walk-in Visitor");
    expect(screen.queryByLabelText("Visitor name or contact number")).not.toBeInTheDocument();
    expect(screen.getByRole("note")).toHaveTextContent(/Offline, so earlier Visitors can't be searched/);
    await fillVisitor(user);
    await fillVisit(user, "PASS_NO:V-014");
    await user.click(screen.getByRole("button", { name: "Save check-in" }));
    expect(await screen.findByText(/Saved on this Kiosk\. It is sent/)).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Done" }));
    // Nothing is recorded yet, so there is nothing to undo.
    expect(screen.queryByRole("button", { name: /^Undo check-in/ })).not.toBeInTheDocument();
    await openDrawer(user);
    await queueEntry(user, "STUDENT_NO:2026-00142");

    // The shape of `QueuedEntry` in `src/sync_exceptions/mod.rs`, and nothing
    // more: no roster, Person ID, photo, consent, or embedding.
    const walkIn = {
      kind: "walk_in_visitor",
      mode: "check_out",
      ...NEW_VISITOR,
      ...VISIT,
      client_entry_id: expect.stringMatching(/^[0-9a-f-]{36}$/),
      queued_at: expect.stringMatching(/^\d{4}-\d\d-\d\dT[\d:.]+Z$/),
    };
    const stored = db.rows();
    expect(stored).toHaveLength(2);
    expect(stored[0]).toStrictEqual({ ...walkIn, kiosk_id: KIOSK });

    restore();
    await reconnect();
    expect(await screen.findByText("2 saved entries recorded.")).toBeInTheDocument();
    expect(db.rows()).toEqual([]);
    const sent = replays(fetchMock).at(-1)?.entries;
    expect(sent?.[0]).toStrictEqual(walkIn);
    expect(sent?.map(({ kind }) => kind)).toEqual(["walk_in_visitor", "manual_check_in"]);
    expect(window.localStorage).toHaveLength(0);
    expect(setItem).not.toHaveBeenCalled();
  }, 15_000);

  it("fr_010 fr_012 keeps a half-filled walk-in through a lost connection and back", async () => {
    const { user } = openStation({
      [`POST ${VISITOR_SEARCH}`]: { body: { matches: [visitorFixture()], truncated: false } },
      "POST /api/kiosks/current/visitors/register": UNREACHABLE,
    });
    await screen.findByText(/Camera on,/);
    await ready();
    await openDrawer(user, "Walk-in Visitor");
    await user.type(visitorSearchField(), "Cara{Enter}");
    await user.click(await screen.findByRole("button", { name: /register new Visitor/i }));
    await fillVisitor(user);
    await fillVisit(user);
    routes["GET /health"] = UNREACHABLE;
    await user.click(screen.getByRole("button", { name: "Continue" }));
    await user.click(screen.getByRole("button", { name: "Check in" }));

    expect(await screen.findByRole("button", { name: "Save check-in" })).toBeInTheDocument();
    expect(banner()).toBeInTheDocument();
    expect(contactField()).toHaveValue("09171234567");
    await user.click(screen.getByRole("button", { name: "Save check-in" }));
    expect(await screen.findByText(/Saved on this Kiosk\. It is sent/)).toBeInTheDocument();
    expect(db.rows()).toMatchObject([{ kind: "walk_in_visitor", ...NEW_VISITOR, ...VISIT }]);
  }, 10_000);

  it("fr_011 fr_012 nfr_004 drops consent and photos from a walk-in that has to be saved offline", async () => {
    const setItem = vi.spyOn(Storage.prototype, "setItem");
    const { fetchMock, user } = openStation({
      [`POST ${VISITOR_SEARCH}`]: { body: { matches: [], truncated: false } },
      "POST /api/kiosks/current/visitors/register": UNREACHABLE,
    });
    await screen.findByText(/Camera on,/);
    await ready();
    await openDrawer(user, "Walk-in Visitor");
    await user.type(visitorSearchField(), "Cara{Enter}");
    await user.click(await screen.findByRole("button", { name: /register new Visitor/i }));
    await fillVisitor(user);
    await fillVisit(user);
    await user.click(screen.getByRole("button", { name: "Continue" }));
    await user.click(screen.getByRole("radio", { name: "Yes, they agree" }));
    fireEvent.change(screen.getByLabelText("Date of birth"), { target: { value: "1990-05-17" } });
    await user.click(screen.getByRole("button", { name: "Continue to photos" }));
    await user.click(await screen.findByRole("button", { name: "Take photo 1" }));
    await screen.findByRole("img", { name: "Photo 1" });
    routes["GET /health"] = UNREACHABLE;
    await user.click(screen.getByRole("button", { name: "Check in" }));

    // The form is back, with no consent or photo step while offline.
    await user.click(await screen.findByRole("button", { name: "Save check-in" }));
    expect(await screen.findByText(/Saved on this Kiosk\. It is sent/)).toBeInTheDocument();
    const [, sent] = callsTo(fetchMock, "POST", "/api/kiosks/current/visitors/register")[0] ?? [];
    expect(JSON.parse(String(sent?.body)).biometrics.photos).toHaveLength(1);
    expect(db.rows()).toStrictEqual([
      {
        kind: "walk_in_visitor",
        kiosk_id: KIOSK,
        mode: "auto",
        ...NEW_VISITOR,
        ...VISIT,
        client_entry_id: expect.any(String),
        queued_at: expect.any(String),
      },
    ]);
    expect(setItem).not.toHaveBeenCalled();
  }, 10_000);

  it("fr_012 goes from a form opened offline to the search once the connection is back", async () => {
    const { user } = openStation({
      [`POST ${VISITOR_SEARCH}`]: { body: { matches: [], truncated: false } },
    });
    await screen.findByText(/Camera on,/);
    await drop();
    await openDrawer(user, "Walk-in Visitor");
    await fillVisitor(user);

    restore();
    expect(await screen.findByText(/details you typed are kept/, {}, { timeout: 4_500 })).toBeInTheDocument();
    expect(screen.queryByLabelText("Given name")).not.toBeInTheDocument();
    await user.type(visitorSearchField(), "Cara Reyes{Enter}");
    await user.click(await screen.findByRole("button", { name: "Register new Visitor" }));
    expect(screen.getByLabelText("Given name")).toHaveValue("Cara");
    expect(contactField()).toHaveValue("09171234567");
  }, 10_000);

  it("fr_010 nfr_002 opens the offline walk-in on an Unattended Kiosk, but not without the permission", async () => {
    const { user, unmount } = openStation({}, kioskFixture({ lock_mode: "unattended" }));
    await screen.findByText(/Camera on,/);
    await drop();
    await openDrawer(user, /^Walk-in Visitor/);
    expect(screen.queryByLabelText("6-digit PIN")).not.toBeInTheDocument();
    expect(screen.getByLabelText("Given name")).toBeInTheDocument();
    unmount();

    const session = sessionFor("guard", "kiosk");
    const permissions = session.permissions.filter((key) => key !== "kiosk.visitor_register");
    const second = openStation({ "GET /api/auth/me": { body: { ...session, permissions } } });
    await screen.findByText(/Camera on,/);
    await drop();
    await openDrawer(second.user, /^Walk-in Visitor/);
    expect(screen.getByText(/This Operator can't register Visitors/)).toBeInTheDocument();
    expect(screen.queryByLabelText("Given name")).not.toBeInTheDocument();
  }, 10_000);

  it("fr_010 nfr_003 names a refused walk-in by its pass only", async () => {
    await createOfflineQueue(db.factory).add({
      kind: "walk_in_visitor",
      kiosk_id: KIOSK,
      mode: "auto",
      ...NEW_VISITOR,
      ...VISIT,
    });
    openStation({
      [`POST ${REPLAY}`]: async (request) => {
        const { entries } = (await request.json()) as ReplayBody;
        const results = entries.map(({ client_entry_id }, index) => ({
          index,
          client_entry_id,
          status: "rejected",
          failure_code: "malformed_entry",
          message: "The queued entry could not be read.",
        }));
        return { body: { received_at: new Date().toISOString(), results } };
      },
    });
    expect(await screen.findByText(/Walk-in Visitor with pass V-014, saved at/)).toBeInTheDocument();
    expect(document.body).not.toHaveTextContent(/Cara|09171234567/);
  });
});
