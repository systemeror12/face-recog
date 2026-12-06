import { screen, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";

import { kioskFixture, sessionFor } from "../../test/fixtures.ts";
import { mockApi } from "../../test/mockApi.ts";
import { renderApp } from "../../test/renderApp.tsx";

const RUNNING = kioskFixture({
  active_session: {
    operator: { id: "op-1", username: "guard.one", display_name: "Gale Guard" },
    activated_at: "2026-12-06T07:02:00Z",
    expires_at: "2026-12-06T23:02:00Z",
  },
});
const IDLE = kioskFixture({ id: "10000000-0000-4000-8000-000000000002", name: "Back Gate" });

describe("KioskNav", () => {
  it("fr_001 lists Kiosks with live status and links to each launcher", async () => {
    mockApi({
      "GET /api/auth/me": { body: sessionFor("guard") },
      "GET /api/kiosks": { body: [RUNNING, IDLE] },
    });
    const { user, router } = renderApp("/");

    const nav = await screen.findByRole("navigation", { name: "Kiosks" });
    expect(await within(nav).findByText("1 of 2 running")).toBeInTheDocument();
    expect(within(nav).getByText(/Gale Guard, since/)).toBeInTheDocument();
    expect(within(nav).getByText("Not running")).toBeInTheDocument();

    await user.click(within(nav).getByRole("link", { name: /Back Gate/ }));
    expect(router.state.location.pathname).toBe(`/kiosks/${IDLE.id}`);
    expect(await screen.findByRole("heading", { name: "Back Gate", level: 1 })).toBeInTheDocument();
  });

  it("fr_001 shows an empty state when no Kiosk exists", async () => {
    mockApi({
      "GET /api/auth/me": { body: sessionFor("admin") },
      "GET /api/kiosks": { body: [] },
    });
    renderApp("/");

    expect(await screen.findByText(/No Kiosks yet/)).toBeInTheDocument();
  });

  it("fr_001 shows an error with a retry when the list fails", async () => {
    let calls = 0;
    mockApi({
      "GET /api/auth/me": { body: sessionFor("admin") },
      "GET /api/kiosks": () => {
        calls += 1;
        return calls === 1
          ? { status: 500, body: { error: "internal", message: "Internal server error." } }
          : { body: [IDLE] };
      },
    });
    const { user } = renderApp("/");

    expect(await screen.findByText("Couldn't load Kiosks.")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Try again" }));
    expect(await screen.findByRole("link", { name: /Back Gate/ })).toBeInTheDocument();
  });
});
