import { screen, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";

import { sessionFor } from "../../test/fixtures.ts";
import { callsTo, mockApi } from "../../test/mockApi.ts";
import { renderApp } from "../../test/renderApp.tsx";

const EXPIRED = { status: 401, body: { error: "unauthorized", message: "Sign in to continue." } };

describe("Session expiry", () => {
  it("nfr_001 returns to sign-in with a notice when an API call answers 401, then back to the page", async () => {
    let signedIn = true;
    mockApi({
      "GET /api/auth/me": () => (signedIn ? { body: sessionFor("admin") } : EXPIRED),
      "GET /api/kiosks": () => {
        signedIn = false;
        return EXPIRED;
      },
      "POST /api/auth/login": () => {
        signedIn = true;
        return { body: sessionFor("admin") };
      },
    });
    const { user, router } = renderApp("/operators");

    expect(await screen.findByText("Your session ended.")).toBeInTheDocument();
    expect(router.state.location.pathname).toBe("/signin");
    // The intended page rides in router state, not in the URL.
    expect(router.state.location.search).toBe("");

    await user.type(screen.getByLabelText("Username"), "admin.one");
    await user.type(screen.getByLabelText("Password"), "correct horse battery");
    await user.click(screen.getByRole("button", { name: "Sign in" }));

    expect(await screen.findByRole("heading", { name: "Operators", level: 1 })).toBeInTheDocument();
    expect(router.state.location.pathname).toBe("/operators");
  });

  it("nfr_001 signs out without an expiry notice or a saved destination", async () => {
    const fetchMock = mockApi({
      "GET /api/auth/me": { body: sessionFor("guard") },
      "GET /api/kiosks": { body: [] },
      "POST /api/auth/logout": { status: 204 },
    });
    const { user, router } = renderApp("/settings");

    const sidebar = await screen.findByRole("complementary", { name: "Sidebar" });
    await user.click(within(sidebar).getByRole("button", { name: "Sign out" }));

    expect(await screen.findByRole("heading", { name: "Sign in" })).toBeInTheDocument();
    expect(screen.queryByText("Your session ended.")).not.toBeInTheDocument();
    expect(router.state.location.state).toEqual({ from: undefined });
    expect(callsTo(fetchMock, "POST", "/api/auth/logout")).toHaveLength(1);
  });
});
