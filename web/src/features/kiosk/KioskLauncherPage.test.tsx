import { screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import type { Kiosk, LiveSession } from "../../lib/kiosks.ts";
import { kioskFixture, sessionFor } from "../../test/fixtures.ts";
import { callsTo, mockApi, type MockRoutes } from "../../test/mockApi.ts";
import { renderApp } from "../../test/renderApp.tsx";
import {
  FAKE_CAMERAS,
  installFakeCamera,
  installFakeFullscreen,
  uninstallFakeBrowser,
} from "./testing/fakeBrowser.ts";

const KIOSK_ID = kioskFixture().id;
const LAUNCHER = `/kiosks/${KIOSK_ID}`;

const OTHER_SESSION: LiveSession = {
  operator: { id: "00000000-0000-4000-8000-0000000000a9", username: "guard.two", display_name: "Morgan Guard" },
  activated_at: "2026-12-01T07:02:00Z",
  expires_at: "2026-12-01T23:02:00Z",
};

const GATE_BLOCKED = {
  status: 409,
  body: {
    error: "compliance_gate_blocked",
    message: "Complete the DepEd DO 003 checklist before activating a Kiosk.",
    incomplete_items: [
      { item: "pia_completed", label: "Privacy Impact Assessment completed" },
      { item: "human_oversight_attested", label: "Human oversight attested" },
    ],
    checklist_path: "/api/settings/compliance/do003",
  },
};

function complianceStatus(missing: string[], enforced = true) {
  const items = [
    ["pia_completed", "Privacy Impact Assessment completed"],
    ["ai_registry_logged", "DepEd AI Registry logged"],
    ["privacy_notice_opt_out_active", "RA 10173 privacy notice and non-biometric opt-out active"],
    ["human_oversight_attested", "Human oversight attested"],
  ].map(([item, label]) => ({ item, label, complete: !missing.includes(item!) }));
  return {
    gate_enforced: enforced,
    complete: missing.length === 0,
    gate_passes: !enforced || missing.length === 0,
    items,
    incomplete_items: missing,
  };
}

function activated(kiosk: Kiosk) {
  return {
    kiosk,
    session: { kind: "kiosk", absolute_expires_at: "2099-01-01T12:00:00Z" },
    taken_over: null,
  };
}

/**
 * A launcher for `role` whose `POST .../activate` answers with `activate`.
 * After a successful activation, `GET /api/auth/me` answers with a `Kiosk`
 * session, as the swapped cookie would.
 */
function launcherApi(
  role: "admin" | "guard",
  options: { kiosk?: Kiosk; activate?: MockRoutes[string]; extra?: MockRoutes } = {},
) {
  const kiosk = options.kiosk ?? kioskFixture();
  let kioskSession = false;
  const activate = options.activate ?? { body: activated(kiosk) };
  return mockApi({
    "GET /api/auth/me": () => ({ body: sessionFor(role, kioskSession ? "kiosk" : "dashboard") }),
    "GET /api/kiosks": { body: [kiosk] },
    "GET /api/kiosks/current": { body: kiosk },
    "GET /api/settings/compliance/do003": { body: complianceStatus([]) },
    [`POST /api/kiosks/${KIOSK_ID}/activate`]: async (request) => {
      const reply = typeof activate === "function" ? await activate(request) : activate;
      if ((reply.status ?? 200) < 300) {
        kioskSession = true;
      }
      return reply;
    },
    ...options.extra,
  });
}

async function postedBodies(fetchMock: ReturnType<typeof mockApi>) {
  return callsTo(fetchMock, "POST", `/api/kiosks/${KIOSK_ID}/activate`).map(([, init]) =>
    JSON.parse(String(init?.body)),
  );
}

async function launchButton() {
  const button = await screen.findByRole("button", { name: "Launch Kiosk" });
  await waitFor(() => expect(button).toBeEnabled());
  return button;
}

describe("KioskLauncherPage", () => {
  beforeEach(() => {
    installFakeCamera();
  });
  afterEach(() => {
    uninstallFakeBrowser();
  });

  it("fr_001 shows an Admin the DO 003 block with a link to the checklist before launch", async () => {
    launcherApi("admin", {
      extra: {
        "GET /api/settings/compliance/do003": {
          body: complianceStatus(["pia_completed", "ai_registry_logged"]),
        },
      },
    });
    const { user, router } = renderApp(LAUNCHER);

    const notice = (await screen.findByText(
      "This Kiosk can't start until the DO 003 checklist is complete.",
    )).closest("[role=alert]") as HTMLElement;
    expect(notice).toHaveTextContent("Missing: Privacy Impact Assessment completed, DepEd AI Registry logged.");
    const readiness = screen.getByRole("complementary", { name: "Readiness" });
    expect(within(readiness).getByText("2 of 4 missing")).toBeInTheDocument();

    await user.click(within(notice).getByRole("link", { name: "Open the DO 003 checklist" }));
    expect(router.state.location.pathname).toBe("/compliance");
  });

  it("fr_001 tells a Guard to ask an Admin when the DO 003 gate blocks activation", async () => {
    const fetchMock = launcherApi("guard", { activate: GATE_BLOCKED });
    const { user, router } = renderApp(LAUNCHER);

    expect(
      within(await screen.findByRole("complementary", { name: "Readiness" })).getByText("Checked at launch"),
    ).toBeInTheDocument();
    expect(callsTo(fetchMock, "GET", "/api/settings/compliance/do003")).toHaveLength(0);

    await user.click(await launchButton());

    const notice = await screen.findByText(/This Kiosk can't start/);
    const alert = notice.closest("[role=alert]") as HTMLElement;
    expect(alert).toHaveTextContent(
      "Missing: Privacy Impact Assessment completed, Human oversight attested.",
    );
    expect(alert).toHaveTextContent("Ask an Admin to complete it.");
    expect(within(alert).queryByRole("link")).not.toBeInTheDocument();
    expect(router.state.location.pathname).toBe(LAUNCHER);
  });

  it("fr_001 confirms a takeover of an already-active Kiosk before activating", async () => {
    const kiosk = kioskFixture({ active_session: OTHER_SESSION });
    const fetchMock = launcherApi("guard", { kiosk });
    const { user, router } = renderApp(LAUNCHER);

    expect(await screen.findByText("Launching here takes over this Kiosk.")).toBeInTheDocument();
    await user.click(await launchButton());

    const dialog = await screen.findByRole("dialog", { name: "Take over Main Gate?" });
    expect(dialog).toHaveTextContent("Morgan Guard started it");
    expect(await postedBodies(fetchMock)).toEqual([]);

    await user.click(within(dialog).getByRole("button", { name: "Take over" }));

    await waitFor(() => expect(router.state.location.pathname).toBe("/kiosk"));
    expect(await postedBodies(fetchMock)).toEqual([
      { mode: "auto", lock_mode: "attended", takeover: true },
    ]);
  });

  it("fr_001 asks to confirm when the server reports a takeover, and can leave it running", async () => {
    const fetchMock = launcherApi("guard", {
      activate: {
        status: 409,
        body: {
          error: "kiosk_takeover_required",
          message: "This Kiosk is already active. Confirm the takeover to end the other session.",
          kiosk_id: KIOSK_ID,
          active_session: OTHER_SESSION,
        },
      },
    });
    const { user, router } = renderApp(LAUNCHER);

    await user.click(await launchButton());
    const dialog = await screen.findByRole("dialog", { name: "Take over Main Gate?" });
    expect(dialog).toHaveTextContent("Morgan Guard started it");

    await user.click(within(dialog).getByRole("button", { name: "Leave it running" }));
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(await postedBodies(fetchMock)).toEqual([
      { mode: "auto", lock_mode: "attended", takeover: false },
    ]);
    expect(router.state.location.pathname).toBe(LAUNCHER);
  });

  it("fr_001 launches fullscreen with the chosen camera, mode, and Guard presence", async () => {
    const fullscreen = installFakeFullscreen();
    const fetchMock = launcherApi("admin");
    const { user, router } = renderApp(LAUNCHER);

    await launchButton();
    await user.selectOptions(screen.getByRole("combobox", { name: "Camera" }), "Spare Camera");
    await user.click(screen.getByRole("radio", { name: /Check-Out/ }));
    await user.click(screen.getByRole("radio", { name: /Unattended/ }));
    const kioskListCalls = callsTo(fetchMock, "GET", "/api/kiosks").length;

    await user.click(await launchButton());

    await waitFor(() => expect(router.state.location.pathname).toBe("/kiosk"));
    expect(await postedBodies(fetchMock)).toEqual([
      { mode: "check_out", lock_mode: "unattended", takeover: false },
    ]);
    expect(fullscreen.request).toHaveBeenCalledTimes(1);
    expect(callsTo(fetchMock, "GET", "/api/kiosks").length).toBeGreaterThan(kioskListCalls);
    expect(window.sessionStorage.getItem("facerecog.kiosk.cameraDeviceId")).toBe(
      FAKE_CAMERAS[1].deviceId,
    );
  });

  it("fr_001 still launches when the browser refuses fullscreen", async () => {
    const fullscreen = installFakeFullscreen();
    fullscreen.request.mockRejectedValueOnce(new TypeError("Permissions check failed"));
    launcherApi("guard");
    const { user, router } = renderApp(LAUNCHER);

    await user.click(await launchButton());

    await waitFor(() => expect(router.state.location.pathname).toBe("/kiosk"));
  });

  it("fr_001 shows a blocked camera with device re-selection and retry instead of freezing", async () => {
    const camera = installFakeCamera({ deny: true });
    launcherApi("guard");
    const { user } = renderApp(LAUNCHER);

    const readiness = await screen.findByRole("complementary", { name: "Readiness" });
    const alert = await within(readiness).findByRole("alert");
    expect(alert).toHaveTextContent("The browser blocked the camera");
    expect(within(readiness).getByText("Blocked")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Launch Kiosk" })).toBeDisabled();

    camera.state.deny = false;
    await user.selectOptions(within(alert).getByRole("combobox", { name: "Camera" }), "Spare Camera");
    await user.click(within(alert).getByRole("button", { name: "Try again" }));

    expect(await within(readiness).findByLabelText("Camera preview")).toBeInTheDocument();
    expect(camera.lastRequestedDeviceId()).toBe(FAKE_CAMERAS[1].deviceId);
    await launchButton();
  });
});
