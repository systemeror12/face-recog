import { screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { Kiosk } from "../../lib/kiosks.ts";
import { kioskFixture, sessionFor } from "../../test/fixtures.ts";
import { callsTo, mockApi, type MockHandler, type MockRoutes } from "../../test/mockApi.ts";
import { renderApp } from "../../test/renderApp.tsx";
import { installFakeCamera, uninstallFakeBrowser } from "../kiosk/testing/fakeBrowser.ts";
import { installFakeScanSocket } from "../kiosk-scan/testing/fakeScanSocket.ts";
import { foundFixture, matchFixture } from "../manual-checkin/testing/fixtures.ts";
import { createOfflineQueue } from "../offline/offlineQueue.ts";
import { createFakeIndexedDb } from "../offline/testing/fakeIndexedDb.ts";
import type { SyncException } from "./syncExceptionsApi.ts";
import {
  EXCEPTION_ID,
  exceptionFixture,
  listFixture,
  resolvedFixture,
  walkInException,
} from "./testing/fixtures.ts";

const LIST = "/api/sync-exceptions";
const LOOKUP = `${LIST}/people/lookup`;
const UNLOCK = "/api/kiosks/current/rail-unlock";
const REPLAY = "/api/kiosks/current/offline-replay";
const KIOSK = kioskFixture().id;
const UNREACHABLE: MockHandler = () => {
  throw new TypeError("Failed to fetch");
};

describe("Offline Sync Exceptions at the Kiosk", () => {
  let db: ReturnType<typeof createFakeIndexedDb>;
  let exceptions: SyncException[];

  beforeEach(() => {
    db = createFakeIndexedDb();
    vi.stubGlobal("indexedDB", db.factory);
    installFakeCamera();
    installFakeScanSocket();
    exceptions = [exceptionFixture(), walkInException()];
  });
  afterEach(() => {
    uninstallFakeBrowser();
  });

  function openStation(routes: MockRoutes = {}, kiosk: Kiosk = kioskFixture()) {
    const fetchMock = mockApi({
      "GET /api/auth/me": { body: { ...sessionFor("guard", "kiosk"), has_pin: true } },
      "GET /api/kiosks/current": { body: kiosk },
      [`GET ${LIST}`]: () => ({ body: listFixture(exceptions) }),
      [`POST ${UNLOCK}`]: { body: {} },
      ...routes,
    });
    return { fetchMock, ...renderApp("/kiosk") };
  }

  const bodiesOf = (fetchMock: ReturnType<typeof mockApi>, path: string) =>
    callsTo(fetchMock, "POST", path).map(([, init]) => JSON.parse(String(init?.body)));
  const cards = async (count: number) =>
    waitFor(() => {
      const items = within(screen.getByRole("list", { name: "Offline Sync Exceptions" })).getAllByRole("listitem");
      expect(items).toHaveLength(count);
      return items;
    });

  it("fr_010 nfr_002 badges and lists the active Kiosk's exceptions, and settles one when Attended", async () => {
    const { user, fetchMock } = openStation({
      [`POST ${LIST}/${EXCEPTION_ID}/dismiss`]: () => {
        exceptions = [walkInException()];
        return { body: resolvedFixture("dismissed") };
      },
    });
    await user.click(await screen.findByRole("button", { name: "Sync Exceptions, 2 pending" }));
    const drawer = screen.getByRole("dialog", { name: "Sync Exceptions" });
    const [card] = await cards(2);
    // Every exception is from this Kiosk, so there is nothing to name or to filter by.
    expect(within(drawer).queryByText(/at Main Gate/)).not.toBeInTheDocument();
    expect(within(drawer).queryByRole("combobox", { name: "Kiosk" })).not.toBeInTheDocument();
    for (const [input] of callsTo(fetchMock, "GET", LIST)) {
      expect(String(input)).toBe(`${LIST}?status=pending&kiosk_id=${KIOSK}`);
    }

    await user.click(within(card as HTMLElement).getByRole("button", { name: "Dismiss" }));
    await user.type(screen.getByLabelText("Reason"), "Typed twice");
    await user.click(screen.getByRole("button", { name: "Dismiss entry" }));
    expect(await screen.findByText("Entry dismissed. No attendance was recorded.")).toBeInTheDocument();
    await cards(1);
    expect(await screen.findByRole("button", { name: "Sync Exceptions, 1 pending" })).toBeInTheDocument();
    expect(bodiesOf(fetchMock, `${LIST}/${EXCEPTION_ID}/dismiss`)).toEqual([{ reason: "Typed twice" }]);
    expect(callsTo(fetchMock, "POST", UNLOCK)).toHaveLength(0);
  });

  it("fr_010 refreshes the badge when a replay parks an entry", async () => {
    exceptions = [];
    await createOfflineQueue(db.factory).add({
      kind: "manual_check_in",
      kiosk_id: KIOSK,
      mode: "auto",
      identifier_type: "STUDENT_NO",
      identifier_value: "2026-0O142",
      reason: "offline_capture",
    });
    openStation({
      [`POST ${REPLAY}`]: async (request) => {
        // Answers after the badge has loaded zero.
        await waitFor(() => expect(vi.mocked(fetch).mock.calls.some(([url]) => String(url).startsWith(LIST))).toBe(true));
        const { entries } = (await request.json()) as { entries: Array<{ client_entry_id: string }> };
        exceptions = [exceptionFixture()];
        const results = entries.map(({ client_entry_id }, index) => ({
          index,
          client_entry_id,
          status: "parked",
          outcome: null,
          record_id: null,
          exception_id: EXCEPTION_ID,
          failure_code: "person_not_found",
          message: "No Person has this identifier.",
        }));
        return { body: { received_at: "2026-12-08T01:20:00Z", results } };
      },
    });
    expect(await screen.findByRole("button", { name: "Sync Exceptions, 1 pending" })).toBeInTheDocument();
    expect(screen.getByText(/1 saved entry not recorded\. Check Offline Sync Exceptions/)).toBeInTheDocument();
  });

  it("nfr_002 nfr_003 unlocks the panel on an Unattended Kiosk and sends the secret with each call", async () => {
    const MATCH = `${LIST}/${EXCEPTION_ID}/match`;
    const { user, fetchMock } = openStation(
      {
        [`POST ${LOOKUP}`]: { body: foundFixture() },
        [`POST ${MATCH}`]: () => {
          exceptions = [walkInException()];
          return { body: resolvedFixture() };
        },
      },
      kioskFixture({ lock_mode: "unattended" }),
    );
    const dockButton = { name: /^Sync Exceptions, \d pending, needs password or PIN$/ };
    await user.click(await screen.findByRole("button", dockButton));
    expect(screen.getByLabelText("6-digit PIN")).toBeInTheDocument();
    // The badge shows without a PIN. The names behind it don't.
    expect(screen.queryByRole("list", { name: "Offline Sync Exceptions" })).not.toBeInTheDocument();
    expect(document.body).not.toHaveTextContent("Cara Reyes");

    await user.type(screen.getByLabelText("6-digit PIN"), "482913");
    await user.click(screen.getByRole("button", { name: "Unlock" }));
    const [card] = await cards(2);
    expect(bodiesOf(fetchMock, UNLOCK)).toEqual([{ pin: "482913", action: "manual_check_in" }]);

    await user.click(within(card as HTMLElement).getByRole("button", { name: "Match to a Person" }));
    await user.type(screen.getByLabelText("ID, name, or QR code"), "Ana{Enter}");
    await user.click(await screen.findByRole("button", { name: /Ana Santos/ }));
    await user.click(screen.getByRole("button", { name: "Match and record" }));
    expect(await screen.findByText(/^Ana Santos checked in at/)).toBeInTheDocument();
    expect(bodiesOf(fetchMock, LOOKUP)).toEqual([{ query: "Ana", pin: "482913" }]);
    expect(bodiesOf(fetchMock, MATCH)).toEqual([{ person_id: matchFixture().person_id, pin: "482913" }]);

    // Closing forgets the secret, so the next opening asks again.
    await user.click(screen.getByRole("button", { name: "Close Sync Exceptions" }));
    expect(document.body).not.toHaveTextContent("Cara Reyes");
    await user.click(screen.getByRole("button", dockButton));
    expect(screen.getByLabelText("6-digit PIN")).toHaveValue("");
  });

  it("fr_010 keeps the list but stops resolutions when the server goes away", async () => {
    const routes: MockRoutes = { health: {} };
    const { user } = openStation({
      "GET /health": (request) => {
        const handler = routes.health;
        return typeof handler === "function"
          ? handler(request)
          : { body: { status: "ok", database: "ok", version: "0.1.0" } };
      },
      [`POST ${LIST}/${EXCEPTION_ID}/retry`]: UNREACHABLE,
    });
    await user.click(await screen.findByRole("button", { name: "Sync Exceptions, 2 pending" }));
    const [card] = await cards(2);
    routes.health = UNREACHABLE;
    await user.click(within(card as HTMLElement).getByRole("button", { name: "Edit and retry" }));
    await user.click(screen.getByRole("button", { name: "Retry entry" }));
    expect(await screen.findByText(/The server could not be reached/)).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Cancel" }));

    expect(await screen.findByText("The Kiosk is offline")).toBeInTheDocument();
    for (const button of screen.getAllByRole("button", { name: "Edit and retry" })) {
      expect(button).toBeDisabled();
    }
    routes.health = {};
    exceptions = [walkInException()];
    await waitFor(() => expect(screen.queryByText("The Kiosk is offline")).not.toBeInTheDocument(), {
      timeout: 4_000,
    });
    await cards(1);
  }, 10_000);
});
