import { fireEvent, screen, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";

import { sessionFor } from "../../test/fixtures.ts";
import { callsTo, mockApi } from "../../test/mockApi.ts";
import { renderApp } from "../../test/renderApp.tsx";
import { kioskSettingsFixture } from "./testFixtures.ts";

function signedInAs(role: "admin" | "guard", patch?: Parameters<typeof mockApi>[0]) {
  return mockApi({
    "GET /api/auth/me": { body: sessionFor(role) },
    "GET /api/kiosks": { body: [] },
    "GET /api/settings/kiosk": { body: kioskSettingsFixture() },
    ...patch,
  });
}

function topBar() {
  return screen.getByText("Kiosk settings", { selector: "p" }).parentElement as HTMLElement;
}

describe("KioskSettingsPage", () => {
  it("fr_002_nfr_005 saves a changed setting only after a non-blank reason and confirms the Audit Log entry", async () => {
    const fetchMock = signedInAs("admin", {
      "PATCH /api/settings/kiosk": async (request) => {
        const body = (await request.json()) as { changes: Record<string, unknown> };
        return { body: kioskSettingsFixture(body.changes) };
      },
    });
    const { user } = renderApp("/settings");

    const cooldown = await screen.findByLabelText("Scan cooldown");
    expect(within(topBar()).queryByRole("button", { name: "Save changes" })).not.toBeInTheDocument();

    await user.clear(cooldown);
    await user.type(cooldown, "90");
    expect(screen.getByText("Saved value: 60 seconds")).toBeInTheDocument();
    expect(within(topBar()).getByText("1 unsaved change")).toBeInTheDocument();

    await user.click(within(topBar()).getByRole("button", { name: "Save changes" }));
    const dialog = screen.getByRole("dialog", { name: "Save Kiosk settings" });
    const changes = within(dialog).getByRole("list", { name: "Changes" });
    expect(changes).toHaveTextContent("Scan cooldown");
    expect(changes).toHaveTextContent("60 seconds");
    expect(changes).toHaveTextContent("90 seconds");

    await user.type(within(dialog).getByLabelText("Reason"), "   ");
    await user.click(within(dialog).getByRole("button", { name: "Save changes" }));
    expect(within(dialog).getByRole("alert")).toHaveTextContent("Enter a reason");
    expect(callsTo(fetchMock, "PATCH", "/api/settings/kiosk")).toHaveLength(0);

    await user.type(within(dialog).getByLabelText("Reason"), "Lunch exit queue was backing up");
    await user.click(within(dialog).getByRole("button", { name: "Save changes" }));

    expect(await screen.findByText("Recorded in the Audit Log.")).toBeInTheDocument();
    expect(screen.getByText("Saved 1 Kiosk setting.")).toBeInTheDocument();
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    const [call] = callsTo(fetchMock, "PATCH", "/api/settings/kiosk");
    expect(JSON.parse(String(call?.[1]?.body))).toEqual({
      changes: { scan_cooldown_seconds: 90 },
      reason: "Lunch exit queue was backing up",
    });
    expect(within(topBar()).queryByText(/unsaved change/)).not.toBeInTheDocument();
    expect(screen.getByLabelText("Scan cooldown")).toHaveValue(90);
  });

  it("fr_002 edits every setting kind, lists each change, and sends one patch", async () => {
    const fetchMock = signedInAs("admin", {
      "PATCH /api/settings/kiosk": { body: kioskSettingsFixture() },
    });
    const { user } = renderApp("/settings");

    fireEvent.change(await screen.findByLabelText("Recognition similarity threshold"), {
      target: { value: "0.65" },
    });
    fireEvent.change(screen.getByLabelText("Anti-spoofing threshold"), { target: { value: "0.7" } });
    await user.click(screen.getByRole("switch", { name: "Show enrolled photo on Kiosk" }));
    fireEvent.change(screen.getByLabelText("Day rollover time"), { target: { value: "05:30" } });
    await user.clear(screen.getByLabelText("School time zone"));
    await user.type(screen.getByLabelText("School time zone"), "Asia/Singapore");
    await user.clear(screen.getByLabelText("Scan Event retention"));
    await user.type(screen.getByLabelText("Scan Event retention"), "120");

    expect(within(topBar()).getByText("6 unsaved changes")).toBeInTheDocument();
    await user.click(within(topBar()).getByRole("button", { name: "Save changes" }));
    const changes = within(screen.getByRole("dialog")).getByRole("list", { name: "Changes" });
    expect(within(changes).getAllByRole("listitem")).toHaveLength(6);
    expect(changes).toHaveTextContent("0.600.65");

    await user.type(screen.getByLabelText("Reason"), "Term start calibration");
    await user.click(within(screen.getByRole("dialog")).getByRole("button", { name: "Save changes" }));
    await screen.findByText("Saved 6 Kiosk settings.");

    const [call] = callsTo(fetchMock, "PATCH", "/api/settings/kiosk");
    expect(JSON.parse(String(call?.[1]?.body)).changes).toEqual({
      recognition_similarity_threshold: 0.65,
      anti_spoof_threshold: 0.7,
      kiosk_photo_display: false,
      day_rollover_time: "05:30",
      school_timezone: "Asia/Singapore",
      scan_event_retention_days: 120,
    });
  });

  it("fr_002 resets one row, discards the rest, and blocks out-of-range values", async () => {
    signedInAs("admin");
    const { user } = renderApp("/settings");

    const undo = await screen.findByLabelText("Guard Undo window");
    await user.clear(undo);
    await user.type(undo, "900");
    expect(screen.getByText("Enter a whole number from 1 to 300.")).toBeInTheDocument();
    expect(within(topBar()).getByRole("button", { name: "Save changes" })).toBeDisabled();

    await user.click(screen.getByRole("button", { name: "Reset Guard Undo window" }));
    expect(undo).toHaveValue(30);
    expect(within(topBar()).queryByText(/unsaved change/)).not.toBeInTheDocument();

    await user.clear(screen.getByLabelText("Stability lock"));
    await user.type(screen.getByLabelText("Stability lock"), "800");
    await user.click(within(topBar()).getByRole("button", { name: "Discard" }));
    expect(screen.getByLabelText("Stability lock")).toHaveValue(750);
  });

  it("fr_002_nfr_005 keeps the dialog open with the server's message when a save is refused", async () => {
    signedInAs("admin", {
      "PATCH /api/settings/kiosk": {
        status: 422,
        body: { error: "validation", message: "Unknown time zone." },
      },
    });
    const { user } = renderApp("/settings");

    const zone = await screen.findByLabelText("School time zone");
    await user.clear(zone);
    await user.type(zone, "Mars/Olympus");
    await user.click(within(topBar()).getByRole("button", { name: "Save changes" }));
    await user.type(screen.getByLabelText("Reason"), "Testing");
    await user.click(within(screen.getByRole("dialog")).getByRole("button", { name: "Save changes" }));

    expect(await within(screen.getByRole("dialog")).findByRole("alert")).toHaveTextContent(
      "Unknown time zone.",
    );
    expect(screen.queryByText("Recorded in the Audit Log.")).not.toBeInTheDocument();
  });

  it("nfr_002 shows a Guard every setting disabled with no save actions", async () => {
    signedInAs("guard");
    renderApp("/settings");

    expect(await screen.findByLabelText("Scan cooldown")).toBeDisabled();
    expect(screen.getByText("You can view these settings but not change them.")).toBeInTheDocument();
    expect(screen.getByText("Only Admins can change Kiosk settings.")).toBeInTheDocument();
    for (const label of [
      "Recognition similarity threshold",
      "Anti-spoofing threshold",
      "Stability lock",
      "Guard Undo window",
      "Show enrolled photo on Kiosk",
      "Day rollover time",
      "School time zone",
      "Visitor biometrics retention",
      "Scan Event retention",
    ]) {
      expect(screen.getByLabelText(label)).toBeDisabled();
    }
    expect(screen.queryByRole("button", { name: "Save changes" })).not.toBeInTheDocument();
  });
});
