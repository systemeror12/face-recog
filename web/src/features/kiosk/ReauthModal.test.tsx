import { screen, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import { kioskFixture, sessionFor } from "../../test/fixtures.ts";
import { callsTo, mockApi, type MockHandler } from "../../test/mockApi.ts";
import { renderApp } from "../../test/renderApp.tsx";
import { installFakeCamera, uninstallFakeBrowser } from "./testing/fakeBrowser.ts";

function stationWithExit(exitReply: MockHandler, hasPin = true) {
  return mockApi({
    "GET /api/auth/me": { body: { ...sessionFor("guard", "kiosk"), has_pin: hasPin } },
    "GET /api/kiosks/current": { body: kioskFixture() },
    "POST /api/kiosks/current/exit": exitReply,
  });
}

async function openExit() {
  const view = renderApp("/kiosk");
  await view.user.click(await screen.findByRole("button", { name: "Exit Kiosk" }));
  return { ...view, dialog: screen.getByRole("dialog", { name: "Exit Kiosk" }) };
}

describe("ReauthModal", () => {
  beforeEach(() => {
    installFakeCamera();
  });
  afterEach(() => {
    uninstallFakeBrowser();
  });

  it("nfr_002 defaults to the PIN when the Operator has one and falls back to the password", async () => {
    const fetchMock = stationWithExit({
      status: 401,
      body: { error: "reauth_failed", message: "Incorrect password or PIN." },
    });
    const { user, dialog } = await openExit();

    const pin = within(dialog).getByLabelText("6-digit PIN");
    expect(pin).toHaveFocus();
    expect(within(dialog).getByRole("button", { name: "Exit Kiosk" })).toBeDisabled();
    await user.type(pin, "00000");
    expect(within(dialog).getByRole("button", { name: "Exit Kiosk" })).toBeDisabled();
    await user.type(pin, "0");
    await user.click(within(dialog).getByRole("button", { name: "Exit Kiosk" }));
    expect(await within(dialog).findByRole("alert")).toHaveTextContent("That PIN is wrong.");

    await user.click(within(dialog).getByRole("button", { name: "Password" }));
    expect(within(dialog).queryByLabelText("6-digit PIN")).not.toBeInTheDocument();
    await user.type(within(dialog).getByLabelText("Password"), "a password");
    await user.click(within(dialog).getByRole("button", { name: "Exit Kiosk" }));
    expect(await within(dialog).findByText("That password is wrong.")).toBeInTheDocument();

    expect(
      callsTo(fetchMock, "POST", "/api/kiosks/current/exit").map(([, init]) =>
        JSON.parse(String(init?.body)),
      ),
    ).toEqual([{ pin: "000000" }, { password: "a password" }]);
  });

  it("nfr_002 shows the server lockout countdown and blocks more tries", async () => {
    stationWithExit(
      {
        status: 429,
        headers: { "Retry-After": "90" },
        body: { error: "locked_out", message: "Too many failed sign-ins. Try again later." },
      },
      false,
    );
    const { user, dialog } = await openExit();

    await user.type(within(dialog).getByLabelText("Password"), "a password");
    await user.click(within(dialog).getByRole("button", { name: "Exit Kiosk" }));

    const notice = await within(dialog).findByRole("alert");
    expect(notice).toHaveTextContent("This account is on hold");
    expect(within(notice).getByRole("timer")).toHaveTextContent(/^1:(30|29)$/);
    expect(within(dialog).queryByLabelText("Password")).not.toBeInTheDocument();
    expect(within(dialog).getByRole("button", { name: "Exit Kiosk" })).toBeDisabled();
  });

  it("nfr_002 keeps the Kiosk running when re-authentication is cancelled", async () => {
    const fetchMock = stationWithExit({ status: 500, body: { error: "internal", message: "x" } });
    const { user, dialog, router } = await openExit();

    await user.click(within(dialog).getByRole("button", { name: "Cancel" }));

    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(router.state.location.pathname).toBe("/kiosk");
    expect(callsTo(fetchMock, "POST", "/api/kiosks/current/exit")).toHaveLength(0);
  });
});
