import { screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import type { Kiosk } from "../../lib/kiosks.ts";
import { kioskFixture, sessionFor } from "../../test/fixtures.ts";
import { callsTo, mockApi, type MockRoutes } from "../../test/mockApi.ts";
import { renderApp } from "../../test/renderApp.tsx";
import { installFakeScanSocket } from "../kiosk-scan/testing/fakeScanSocket.ts";
import {
  FAKE_CAMERAS,
  installFakeCamera,
  installFakeFullscreen,
  uninstallFakeBrowser,
} from "./testing/fakeBrowser.ts";

const REAUTH_FAILED = { status: 401, body: { error: "reauth_failed", message: "Incorrect password or PIN." } };

function reauthSummary(method: "pin" | "password") {
  return { operator_id: sessionFor("guard").operator.id, username: "guard.one", method };
}

function stationApi(options: { kiosk?: Kiosk; hasPin?: boolean; routes?: MockRoutes } = {}) {
  const kiosk = options.kiosk ?? kioskFixture();
  return mockApi({
    "GET /api/auth/me": { body: { ...sessionFor("guard", "kiosk"), has_pin: options.hasPin ?? false } },
    "GET /api/kiosks/current": { body: kiosk },
    ...options.routes,
  });
}

function bodiesOf(fetchMock: ReturnType<typeof mockApi>, path: string) {
  return callsTo(fetchMock, "POST", path).map(([, init]) => JSON.parse(String(init?.body)));
}

async function station() {
  await screen.findByRole("heading", { name: "Main Gate", level: 1 });
  await screen.findByText(/Camera on,/);
}

describe("KioskStationPage", () => {
  let camera: ReturnType<typeof installFakeCamera>;

  beforeEach(() => {
    camera = installFakeCamera();
    // The scanning stage opens the scan socket. These tests leave it idle.
    installFakeScanSocket();
  });
  afterEach(() => {
    uninstallFakeBrowser();
  });

  it("fr_001 shows the slate station with the Kiosk name, mode, clock, and Guard dock", async () => {
    stationApi();
    renderApp("/kiosk");

    await station();
    expect(screen.getByText("Auto mode, attended")).toBeInTheDocument();
    expect(screen.getByLabelText("Current time")).toBeInTheDocument();
    expect(screen.getByRole("img", { name: "Face guide" })).toBeInTheDocument();
    const dock = screen.getByRole("navigation", { name: "Guard actions" });
    expect(within(dock).getAllByRole("button").map((button) => button.textContent)).toEqual([
      "Undo last scan",
      "Manual Check-In",
      "Walk-in Visitor",
      "Sync Exceptions",
    ]);
    expect(screen.getByText("Attended. Guard actions open right away.")).toBeInTheDocument();
  });

  it("fr_001 reopens the camera the launcher picked", async () => {
    window.sessionStorage.setItem("facerecog.kiosk.cameraDeviceId", FAKE_CAMERAS[1].deviceId);
    stationApi();
    renderApp("/kiosk");

    expect(await screen.findByText("Camera on, Spare Camera")).toBeInTheDocument();
    expect(camera.lastRequestedDeviceId()).toBe(FAKE_CAMERAS[1].deviceId);
  });

  it("fr_001 recovers from a camera disconnect with device re-selection and retry", async () => {
    stationApi();
    const { user } = renderApp("/kiosk");
    await station();

    camera.disconnect();

    const overlay = await screen.findByRole("alertdialog", { name: "The camera stopped" });
    expect(overlay).toHaveTextContent("Scanning is paused.");
    await user.selectOptions(within(overlay).getByRole("combobox", { name: "Camera" }), "Spare Camera");
    await user.click(within(overlay).getByRole("button", { name: "Try the camera again" }));

    expect(await screen.findByText("Camera on, Spare Camera")).toBeInTheDocument();
    expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
    expect(camera.lastRequestedDeviceId()).toBe(FAKE_CAMERAS[1].deviceId);
  });

  it("fr_001 shows an explicit overlay when the camera permission is denied", async () => {
    camera.state.deny = true;
    stationApi();
    const { user } = renderApp("/kiosk");

    const overlay = await screen.findByRole("alertdialog", { name: "The browser blocked the camera" });
    expect(screen.queryByText(/Camera on,/)).not.toBeInTheDocument();

    camera.state.deny = false;
    await user.click(within(overlay).getByRole("button", { name: "Try the camera again" }));
    expect(await screen.findByText(/Camera on,/)).toBeInTheDocument();
  });

  it("nfr_002 always asks for re-authentication to exit, then signs out of the Kiosk", async () => {
    const fullscreen = installFakeFullscreen();
    fullscreen.enter();
    let attempts = 0;
    const fetchMock = stationApi({
      routes: {
        "POST /api/kiosks/current/exit": () =>
          attempts++ === 0
            ? REAUTH_FAILED
            : {
                body: {
                  kiosk_id: kioskFixture().id,
                  session_ended_at: "2026-12-01T12:00:00Z",
                  reauthenticated: reauthSummary("password"),
                },
              },
      },
    });
    const { user, router } = renderApp("/kiosk");
    await station();

    await user.click(screen.getByRole("button", { name: "Exit Kiosk" }));
    const dialog = screen.getByRole("dialog", { name: "Exit Kiosk" });
    expect(dialog).toHaveTextContent("Gale Guard");
    expect(within(dialog).queryByRole("group", { name: "Confirm with" })).not.toBeInTheDocument();

    await user.type(within(dialog).getByLabelText("Password"), "not-it");
    await user.click(within(dialog).getByRole("button", { name: "Exit Kiosk" }));
    expect(await within(dialog).findByRole("alert")).toHaveTextContent("That password is wrong.");
    expect(router.state.location.pathname).toBe("/kiosk");

    await user.type(within(dialog).getByLabelText("Password"), "correct horse");
    await user.click(within(dialog).getByRole("button", { name: "Exit Kiosk" }));

    await waitFor(() => expect(router.state.location.pathname).toBe("/signin"));
    expect(bodiesOf(fetchMock, "/api/kiosks/current/exit")).toEqual([
      { password: "not-it" },
      { password: "correct horse" },
    ]);
    expect(fullscreen.exit).toHaveBeenCalledTimes(1);
  });

  it("nfr_002 asks for re-authentication before switching the Kiosk mode", async () => {
    const fetchMock = stationApi({
      hasPin: true,
      routes: {
        "POST /api/kiosks/current/mode": {
          body: { kiosk: kioskFixture({ mode: "check_out" }), reauthenticated: reauthSummary("pin") },
        },
      },
    });
    const { user } = renderApp("/kiosk");
    await station();

    await user.click(screen.getByRole("button", { name: "Change mode" }));
    const picker = screen.getByRole("dialog", { name: "Change mode" });
    expect(within(picker).getByRole("button", { name: "Continue" })).toBeDisabled();
    await user.click(within(picker).getByRole("radio", { name: /Check-Out/ }));
    await user.click(within(picker).getByRole("button", { name: "Continue" }));

    const dialog = screen.getByRole("dialog", { name: "Change Kiosk mode" });
    expect(within(dialog).getByRole("button", { name: "PIN" })).toHaveAttribute("aria-pressed", "true");
    await user.type(within(dialog).getByLabelText("6-digit PIN"), "12a3456");
    await user.click(within(dialog).getByRole("button", { name: "Change mode" }));

    expect(await screen.findByText("Check-Out mode, attended")).toBeInTheDocument();
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(bodiesOf(fetchMock, "/api/kiosks/current/mode")).toEqual([
      { pin: "123456", mode: "check_out" },
    ]);
  });

  it("nfr_002 opens a Guard action directly on an Attended Kiosk", async () => {
    const fetchMock = stationApi();
    const { user } = renderApp("/kiosk");
    await station();

    await user.click(screen.getByRole("button", { name: "Manual Check-In" }));

    expect(screen.getByRole("dialog", { name: "Manual Check-In" })).toBeInTheDocument();
    expect(screen.queryByLabelText("Password")).not.toBeInTheDocument();
    expect(callsTo(fetchMock, "POST", "/api/kiosks/current/rail-unlock")).toHaveLength(0);

    await user.click(screen.getByRole("button", { name: "Close Manual Check-In" }));
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  });

  it("nfr_002 requires re-authentication for a Guard action on an Unattended Kiosk", async () => {
    const fetchMock = stationApi({
      kiosk: kioskFixture({ lock_mode: "unattended" }),
      routes: {
        "POST /api/kiosks/current/rail-unlock": {
          body: {
            kiosk_id: kioskFixture().id,
            lock_mode: "unattended",
            reauthenticated: reauthSummary("password"),
            action: "visitor_register",
            actions: ["undo", "manual_check_in", "visitor_register"],
          },
        },
      },
    });
    const { user } = renderApp("/kiosk");
    await station();
    expect(screen.getByText("Unattended. Each Guard action asks for a password or PIN.")).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Walk-in Visitor, needs password or PIN" }));
    const dialog = screen.getByRole("dialog", { name: "Walk-in Visitor" });
    expect(dialog).toHaveTextContent("This Kiosk is Unattended");
    expect(callsTo(fetchMock, "POST", "/api/kiosks/current/rail-unlock")).toHaveLength(0);

    await user.type(within(dialog).getByLabelText("Password"), "correct horse");
    await user.click(within(dialog).getByRole("button", { name: "Unlock" }));

    expect(await screen.findByRole("button", { name: "Close Walk-in Visitor" })).toBeInTheDocument();
    expect(bodiesOf(fetchMock, "/api/kiosks/current/rail-unlock")).toEqual([
      { password: "correct horse", action: "visitor_register" },
    ]);
  });

  it("nfr_002 pauses on fullscreen loss and offers to go back or exit with re-authentication", async () => {
    const fullscreen = installFakeFullscreen();
    fullscreen.enter();
    stationApi();
    const { user } = renderApp("/kiosk");
    await station();

    fullscreen.userLeaves();
    const overlay = await screen.findByRole("alertdialog", { name: "Fullscreen was closed" });
    await user.click(within(overlay).getByRole("button", { name: "Back to fullscreen" }));
    expect(fullscreen.request).toHaveBeenCalledTimes(1);
    await waitFor(() => expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument());

    fullscreen.userLeaves();
    await user.click(
      within(await screen.findByRole("alertdialog", { name: "Fullscreen was closed" })).getByRole(
        "button",
        { name: "Exit Kiosk" },
      ),
    );
    expect(screen.getByRole("dialog", { name: "Exit Kiosk" })).toBeInTheDocument();
  });
});
