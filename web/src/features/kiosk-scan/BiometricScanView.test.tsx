import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { Kiosk } from "../../lib/kiosks.ts";
import { kioskFixture, sessionFor } from "../../test/fixtures.ts";
import { callsTo, mockApi, type MockRoutes } from "../../test/mockApi.ts";
import { renderApp } from "../../test/renderApp.tsx";
import {
  installFakeCamera,
  installFakeFullscreen,
  uninstallFakeBrowser,
} from "../kiosk/testing/fakeBrowser.ts";
import type { ReadyMessage, ResultMessage, TrackingMessage } from "./scanProtocol.ts";
import { type FakeScanSocket, installFakeScanSocket, server } from "./testing/fakeScanSocket.ts";

vi.mock("./frameCapture.ts", () => ({
  captureFrame: vi.fn(async () => new Uint8Array([0xff, 0xd8, 0xff, 0xd9]).buffer),
}));

const DASH = "\u2014";
const SPOOF_PROMPT = `Verification failed ${DASH} adjust lighting or see Guard`;

const READY: ReadyMessage = {
  type: "ready",
  kiosk_id: kioskFixture().id,
  mode: "auto",
  stability_lock_ms: 750,
  zone: { left: 0.25, top: 0.15, right: 0.75, bottom: 0.85 },
  max_frame_bytes: 2 * 1024 * 1024,
};

function tracking(status: TrackingMessage["status"], progress = 0, prompt: string | null = null, faces = 1): TrackingMessage {
  return { type: "tracking", status, prompt, progress, faces };
}

function checkedIn(overrides: Partial<ResultMessage> = {}, windowMs = 30_000): ResultMessage {
  const recordedAt = "2026-12-08T00:15:00Z";
  return {
    type: "result",
    outcome: "checked_in",
    prompt: "Checked in",
    full_name: "Rina Dela Paz",
    recorded_at: recordedAt,
    attendance_date: "2026-12-08",
    photo_path: null,
    undo: {
      undo_token: "00112233445566778899aabbccddeeff",
      action: "check_in",
      expires_at: new Date(Date.parse(recordedAt) + windowMs).toISOString(),
    },
    guard_notice: null,
    ...overrides,
  };
}

const UNDONE = {
  action: "check_in",
  status: "voided",
  reason: "wrong_person_matched",
  audit_reason: "Wrong person matched",
  undone_at: "2026-12-08T00:15:05Z",
};

function stationApi(options: { kiosk?: Kiosk; routes?: MockRoutes } = {}) {
  return mockApi({
    "GET /api/auth/me": { body: { ...sessionFor("guard", "kiosk"), has_pin: false } },
    "GET /api/kiosks/current": { body: options.kiosk ?? kioskFixture() },
    ...options.routes,
  });
}

function undoBodies(fetchMock: ReturnType<typeof mockApi>) {
  return callsTo(fetchMock, "POST", "/api/kiosks/current/undo").map(([, init]) =>
    JSON.parse(String(init?.body)),
  );
}

describe("BiometricScanView on the Kiosk station", () => {
  let sockets: ReturnType<typeof installFakeScanSocket>;
  let camera: ReturnType<typeof installFakeCamera>;

  beforeEach(() => {
    camera = installFakeCamera();
    sockets = installFakeScanSocket();
  });
  afterEach(() => {
    uninstallFakeBrowser();
  });

  /** Opens the station and the scan socket, and answers `ready`. */
  async function liveStation(): Promise<FakeScanSocket> {
    await screen.findByText(/Camera on,/);
    const socket = await sockets.opened();
    server(() => {
      socket.serverOpen();
      socket.serverSend(READY);
    });
    await waitFor(() => expect(socket.sent).toHaveLength(1));
    return socket;
  }

  async function scanResult(socket: FakeScanSocket, result: ResultMessage) {
    const before = socket.sent.length;
    server(() => {
      socket.serverSend(tracking("locked", 1));
      socket.serverSend(result);
    });
    await waitFor(() => expect(socket.sent.length).toBe(before + 1));
  }

  it("fr_004 streams one frame per server reply and waits for the result after a lock", async () => {
    stationApi();
    renderApp("/kiosk");
    await screen.findByText(/Camera on,/);
    const socket = await sockets.opened();
    expect(socket.url).toBe(`ws://${window.location.host}/api/kiosks/current/scan/ws`);
    expect(socket.binaryType).toBe("arraybuffer");

    server(() => socket.serverOpen());
    await new Promise((resolve) => setTimeout(resolve, 120));
    expect(socket.sent).toHaveLength(0);

    server(() => socket.serverSend(READY));
    await waitFor(() => expect(socket.sent).toHaveLength(1));
    expect(socket.sent[0]).toBeInstanceOf(ArrayBuffer);
    await new Promise((resolve) => setTimeout(resolve, 150));
    expect(socket.sent).toHaveLength(1);

    server(() => socket.serverSend(tracking("steadying", 0.5, "Hold still")));
    expect(screen.getByRole("heading", { name: "Hold still" })).toBeInTheDocument();
    expect(screen.getByRole("progressbar", { name: "Hold still to scan" })).toHaveAttribute(
      "aria-valuenow",
      "50",
    );
    await waitFor(() => expect(socket.sent).toHaveLength(2));

    server(() => socket.serverSend(tracking("locked", 1)));
    expect(screen.getByRole("heading", { name: "Checking…" })).toBeInTheDocument();
    await new Promise((resolve) => setTimeout(resolve, 200));
    expect(socket.sent).toHaveLength(2);

    server(() => socket.serverSend(checkedIn()));
    await waitFor(() => expect(socket.sent).toHaveLength(3));
  });

  it("fr_004 pauses the lock on more than one face and resets when the face leaves", async () => {
    stationApi();
    renderApp("/kiosk");
    const socket = await liveStation();

    server(() => socket.serverSend(tracking("steadying", 0.6, "Hold still")));
    server(() => socket.serverSend(tracking("multi_face", 0, "One person at a time", 2)));

    expect(screen.getByRole("heading", { name: "One person at a time" })).toBeInTheDocument();
    expect(screen.getByRole("img", { name: "Face guide" })).toHaveAttribute("data-status", "multi_face");
    expect(screen.getByRole("progressbar")).toHaveAttribute("aria-valuenow", "0");

    server(() => socket.serverSend(tracking("align_face", 0, "Center your face in the guide", 0)));
    expect(screen.getByRole("heading", { name: "Center your face in the guide" })).toBeInTheDocument();
    expect(screen.getByRole("img", { name: "Face guide" })).toHaveAttribute("data-status", "align_face");
    expect(screen.getByRole("progressbar")).toHaveAttribute("aria-valuenow", "0");
  });

  it("fr_004 closes the socket while the camera is lost and reconnects after a drop", async () => {
    stationApi();
    renderApp("/kiosk");
    const first = await liveStation();

    camera.disconnect();
    await screen.findByRole("alertdialog", { name: "The camera stopped" });
    expect(first.closedWith).toBe(1000);
    expect(sockets.instances).toHaveLength(1);

    camera.state.deny = false;
    fireEvent.click(screen.getByRole("button", { name: "Try the camera again" }));
    await waitFor(() => expect(sockets.instances).toHaveLength(2));
    const second = sockets.latest();
    server(() => {
      second.serverOpen();
      second.serverSend(READY);
      second.serverClose(1006);
    });
    expect(screen.getByRole("heading", { name: "Reconnecting to the scanner…" })).toBeInTheDocument();
    await waitFor(() => expect(sockets.instances).toHaveLength(3), { timeout: 2_500 });
  });

  it("fr_004 nfr_002 pauses scanning when fullscreen is lost", async () => {
    const fullscreen = installFakeFullscreen();
    fullscreen.enter();
    stationApi();
    renderApp("/kiosk");
    const socket = await liveStation();

    fullscreen.userLeaves();
    await screen.findByRole("alertdialog", { name: "Fullscreen was closed" });
    expect(socket.closedWith).toBe(1000);
  });

  it("fr_006 nfr_003 shows only the name, status, and time on the confirmation card", async () => {
    stationApi();
    renderApp("/kiosk");
    const socket = await liveStation();

    // Even if extra fields ever arrived, the card must not show them.
    const leaky = { ...checkedIn(), lrn: "100000000001", date_of_birth: "2010-01-01", contact_number: "09170000000" };
    await scanResult(socket, leaky as ResultMessage);

    const card = screen.getByRole("article", { name: "Scan confirmation" });
    expect(within(card).getByRole("heading", { name: "Rina Dela Paz" })).toBeInTheDocument();
    expect(card).toHaveTextContent("Checked in");
    expect(within(card).getByText((_, element) => element?.tagName === "TIME")).toHaveAttribute(
      "datetime",
      "2026-12-08T00:15:00Z",
    );
    expect(within(card).queryByRole("img")).not.toBeInTheDocument();
    expect(document.body).not.toHaveTextContent("100000000001");
    expect(document.body).not.toHaveTextContent("2010-01-01");
    expect(document.body).not.toHaveTextContent("09170000000");
    expect(screen.queryByText(/LRN/)).not.toBeInTheDocument();
  });

  it("fr_006 shows the enrollment photo only when the Admin toggle sends one, with an initials fallback", async () => {
    stationApi();
    renderApp("/kiosk");
    const socket = await liveStation();

    await scanResult(socket, checkedIn({ photo_path: "persons/abc/enrollment.jpg" }));
    const card = screen.getByRole("article", { name: "Scan confirmation" });
    const photo = within(card).getByRole("img", { name: "Rina Dela Paz" });
    expect(photo.tagName).toBe("IMG");
    expect(photo).toHaveAttribute("src", "/api/media/persons/abc/enrollment.jpg");

    fireEvent.error(photo);
    const fallback = within(card).getByRole("img", { name: "Rina Dela Paz" });
    expect(fallback.tagName).toBe("SPAN");
    expect(fallback).toHaveTextContent("RD");
  });

  it("fr_007 shows the Guard notice on the confirmation card", async () => {
    stationApi();
    renderApp("/kiosk");
    const socket = await liveStation();

    await scanResult(
      socket,
      checkedIn({
        guard_notice: {
          notice: "missed_checkout_marked",
          message: "Previous session marked missed check-out",
        },
      }),
    );
    expect(screen.getByRole("note")).toHaveTextContent("Previous session marked missed check-out");
  });

  it("fr_005 shows the non-accusing spoof prompt without a card or Undo item", async () => {
    stationApi();
    renderApp("/kiosk");
    const socket = await liveStation();

    await scanResult(socket, { type: "result", outcome: "spoof_detected", prompt: SPOOF_PROMPT });

    expect(screen.getByRole("heading", { name: SPOOF_PROMPT })).toBeInTheDocument();
    expect(screen.queryByRole("article", { name: "Scan confirmation" })).not.toBeInTheDocument();
    expect(screen.queryByRole("complementary", { name: "Recent scans" })).not.toBeInTheDocument();
  });

  it("fr_006 undoes a scan with a 1-tap reason on an Attended Kiosk without re-authentication", async () => {
    const fetchMock = stationApi({ routes: { "POST /api/kiosks/current/undo": { body: UNDONE } } });
    const { user } = renderApp("/kiosk");
    const socket = await liveStation();
    await scanResult(socket, checkedIn());

    const rail = screen.getByRole("complementary", { name: "Recent scans" });
    const item = within(rail).getByRole("listitem", { name: "Rina Dela Paz, Check-in" });
    expect(within(item).getByLabelText(/seconds left/)).toHaveTextContent(/^(30|29)s$/);

    await user.click(within(item).getByRole("button", { name: "Undo check-in for Rina Dela Paz" }));
    const picker = screen.getByRole("dialog", { name: "Undo this scan" });
    expect(
      within(within(picker).getByRole("group", { name: "Reason" }))
        .getAllByRole("button")
        .map((button) => button.textContent),
    ).toEqual(["Wrong person matched", "Accidental scan", "Other..."]);
    expect(socket.closedWith).toBe(1000);

    await user.click(within(picker).getByRole("button", { name: "Wrong person matched" }));

    expect(await screen.findByText("Check-in undone for Rina Dela Paz")).toBeInTheDocument();
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(screen.queryByRole("listitem", { name: "Rina Dela Paz, Check-in" })).not.toBeInTheDocument();
    expect(screen.queryByLabelText("Password")).not.toBeInTheDocument();
    expect(undoBodies(fetchMock)).toEqual([
      { undo_token: "00112233445566778899aabbccddeeff", reason: "wrong_person_matched" },
    ]);
  });

  it("fr_006 requires a note for Other... before sending the Undo", async () => {
    const fetchMock = stationApi({ routes: { "POST /api/kiosks/current/undo": { body: UNDONE } } });
    const { user } = renderApp("/kiosk");
    const socket = await liveStation();
    await scanResult(socket, checkedIn());

    await user.click(screen.getByRole("button", { name: "Undo check-in for Rina Dela Paz" }));
    const picker = screen.getByRole("dialog", { name: "Undo this scan" });
    await user.click(within(picker).getByRole("button", { name: "Other..." }));
    const send = within(picker).getByRole("button", { name: "Undo scan" });
    expect(send).toBeDisabled();

    await user.type(within(picker).getByLabelText("What happened?"), "Twin siblings");
    await user.click(send);

    await screen.findByText("Check-in undone for Rina Dela Paz");
    expect(undoBodies(fetchMock)).toEqual([
      { undo_token: "00112233445566778899aabbccddeeff", reason: "other", note: "Twin siblings" },
    ]);
  });

  it("fr_006 nfr_002 gates the Undo behind ReauthModal on an Unattended Kiosk", async () => {
    const fetchMock = stationApi({
      kiosk: kioskFixture({ lock_mode: "unattended" }),
      routes: { "POST /api/kiosks/current/undo": { body: { ...UNDONE, reason: "accidental_scan" } } },
    });
    const { user } = renderApp("/kiosk");
    const socket = await liveStation();
    await scanResult(socket, checkedIn());

    await user.click(
      screen.getByRole("button", { name: "Undo check-in for Rina Dela Paz, needs password or PIN" }),
    );
    await user.click(
      within(screen.getByRole("dialog", { name: "Undo this scan" })).getByRole("button", {
        name: "Accidental scan",
      }),
    );
    expect(callsTo(fetchMock, "POST", "/api/kiosks/current/undo")).toHaveLength(0);

    const reauth = screen.getByRole("dialog", { name: "Undo scan" });
    expect(reauth).toHaveTextContent("This Kiosk is Unattended");
    await user.type(within(reauth).getByLabelText("Password"), "correct horse");
    await user.click(within(reauth).getByRole("button", { name: "Undo scan" }));

    await screen.findByText("Check-in undone for Rina Dela Paz");
    expect(undoBodies(fetchMock)).toEqual([
      {
        undo_token: "00112233445566778899aabbccddeeff",
        reason: "accidental_scan",
        password: "correct horse",
      },
    ]);
  });

  it("fr_006 drops a scan from the rail when its Undo window closes", async () => {
    stationApi();
    renderApp("/kiosk");
    const socket = await liveStation();
    await scanResult(socket, checkedIn({}, 1_000));

    expect(screen.getByRole("listitem", { name: "Rina Dela Paz, Check-in" })).toBeInTheDocument();
    await waitFor(
      () => expect(screen.queryByRole("listitem", { name: "Rina Dela Paz, Check-in" })).not.toBeInTheDocument(),
      { timeout: 2_500 },
    );
  });

  it("fr_006 shows the server's message when the Undo window already closed", async () => {
    stationApi({
      routes: {
        "POST /api/kiosks/current/undo": {
          status: 409,
          body: { error: "conflict", message: "The Undo window has closed." },
        },
      },
    });
    const { user } = renderApp("/kiosk");
    const socket = await liveStation();
    await scanResult(socket, checkedIn());

    await user.click(screen.getByRole("button", { name: "Undo check-in for Rina Dela Paz" }));
    await user.click(screen.getByRole("button", { name: "Accidental scan" }));

    expect(await screen.findByText("The Undo window has closed.")).toBeInTheDocument();
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(screen.queryByRole("listitem")).not.toBeInTheDocument();
  });

  it("fr_006 opens the reason picker for the newest scan from the Guard dock", async () => {
    stationApi();
    const { user } = renderApp("/kiosk");
    const socket = await liveStation();
    await scanResult(socket, checkedIn());
    await scanResult(
      socket,
      checkedIn({
        full_name: "Paolo Cruz",
        undo: {
          undo_token: "ffeeddccbbaa99887766554433221100",
          action: "check_in",
          expires_at: "2026-12-08T00:15:30Z",
        },
      }),
    );

    const rail = screen.getByRole("complementary", { name: "Recent scans" });
    expect(within(rail).getAllByRole("listitem").map((item) => item.getAttribute("aria-label"))).toEqual([
      "Paolo Cruz, Check-in",
      "Rina Dela Paz, Check-in",
    ]);

    const dock = screen.getByRole("navigation", { name: "Guard actions" });
    await user.click(within(dock).getByRole("button", { name: "Undo last scan" }));
    expect(screen.getByRole("dialog", { name: "Undo this scan" })).toHaveTextContent("Paolo Cruz");
    expect(screen.queryByRole("dialog", { name: "Undo last scan" })).not.toBeInTheDocument();
  });

  it("fr_004 nfr_001 re-checks the session and signs out when the server ends it", async () => {
    let sessionLive = true;
    stationApi({
      routes: {
        "GET /api/auth/me": () =>
          sessionLive
            ? { body: { ...sessionFor("guard", "kiosk"), has_pin: false } }
            : { status: 401, body: { error: "unauthorized", message: "Sign in to continue." } },
      },
    });
    const { router } = renderApp("/kiosk");
    const socket = await liveStation();

    sessionLive = false;
    server(() => {
      socket.serverSend({ type: "session_ended", prompt: `Kiosk session ended ${DASH} see Guard` });
      socket.serverClose(4401);
    });

    await waitFor(() => expect(router.state.location.pathname).toBe("/signin"));
    expect(sockets.instances).toHaveLength(1);
  });

  it("fr_004 shows the unavailable prompt when the face models are not loaded", async () => {
    stationApi();
    renderApp("/kiosk");
    await screen.findByText(/Camera on,/);
    const socket = await sockets.opened();
    const prompt = `Face scanning is unavailable ${DASH} see Guard for Manual Check-In`;
    server(() => {
      socket.serverOpen();
      socket.serverSend({ type: "unavailable", prompt });
      socket.serverClose(1013);
    });

    expect(screen.getByRole("heading", { name: prompt })).toBeInTheDocument();
    expect(socket.sent).toHaveLength(0);
  });
});
