import { render, screen, within } from "@testing-library/react";
import { createMemoryRouter, RouterProvider } from "react-router";
import { describe, expect, it } from "vitest";

import { AppProviders } from "../../AppProviders.tsx";
import { createQueryClient } from "../../lib/queryClient.ts";
import { sessionFor } from "../../test/fixtures.ts";
import { callsTo, mockApi } from "../../test/mockApi.ts";
import { renderApp } from "../../test/renderApp.tsx";
import { RequireSession } from "./RequireSession.tsx";
import { RouteGuard } from "./RouteGuard.tsx";

function signedInAs(role: "admin" | "registrar" | "guard", kind: "dashboard" | "kiosk" = "dashboard") {
  return mockApi({
    "GET /api/auth/me": { body: sessionFor(role, kind) },
    "GET /api/kiosks": { body: [] },
  });
}

describe("RouteGuard", () => {
  it.each(["/compliance", "/operators", "/audit"])(
    "nfr_002 refuses a Guard on the Admin-only page %s with a way back",
    async (path) => {
      signedInAs("guard");
      const { user, router } = renderApp(path);

      expect(
        await screen.findByRole("heading", { name: "Only Admins can open this page" }),
      ).toBeInTheDocument();
      expect(screen.getByText(/You're signed in as Guard/)).toBeInTheDocument();

      await user.click(screen.getByRole("link", { name: "Back to home" }));
      expect(router.state.location.pathname).toBe("/");
      expect(await screen.findByRole("heading", { name: /Welcome/ })).toBeInTheDocument();
    },
  );

  it("nfr_002 hides Admin-only links from a Guard and shows Kiosk settings read-only", async () => {
    signedInAs("guard");
    const { user } = renderApp("/");

    const manage = await screen.findByRole("navigation", { name: "Manage" });
    expect(within(manage).getByRole("link", { name: "Kiosk settings" })).toBeInTheDocument();
    for (const label of ["DO 003 checklist", "Operators", "Audit Log"]) {
      expect(within(manage).queryByRole("link", { name: label })).not.toBeInTheDocument();
    }

    await user.click(within(manage).getByRole("link", { name: "Kiosk settings" }));
    expect(
      await screen.findByText("You can view these settings but not change them."),
    ).toBeInTheDocument();
  });

  it("nfr_002 lets an Admin see every admin link and open the Operators page", async () => {
    signedInAs("admin");
    renderApp("/operators");

    expect(await screen.findByRole("heading", { name: "Operators", level: 1 })).toBeInTheDocument();
    const manage = screen.getByRole("navigation", { name: "Manage" });
    expect(within(manage).getAllByRole("link").map((link) => link.textContent)).toEqual([
      "Live attendance",
      "Sync Exceptions",
      "Kiosk settings",
      "DO 003 checklist",
      "Operators",
      "Audit Log",
    ]);
    expect(screen.queryByText("Only Admins can open this page")).not.toBeInTheDocument();
  });

  it("nfr_002 refuses a Registrar on Kiosk settings and never asks for the Kiosk list", async () => {
    const fetchMock = signedInAs("registrar");
    renderApp("/settings");

    expect(
      await screen.findByRole("heading", { name: "Your account can't open this page" }),
    ).toBeInTheDocument();
    expect(screen.queryByRole("navigation", { name: "Kiosks" })).not.toBeInTheDocument();
    expect(screen.queryByRole("navigation", { name: "Manage" })).not.toBeInTheDocument();
    expect(callsTo(fetchMock, "GET", "/api/kiosks")).toHaveLength(0);
  });

  it("nfr_002 keeps a Kiosk session on the station and off the dashboard", async () => {
    signedInAs("guard", "kiosk");
    const { router } = renderApp("/settings");

    expect(
      await screen.findByRole("heading", { name: "This browser is running as a Kiosk" }),
    ).toBeInTheDocument();
    expect(router.state.location.pathname).toBe("/kiosk");
    expect(screen.queryByRole("complementary", { name: "Sidebar" })).not.toBeInTheDocument();
  });

  it("nfr_002 sends a dashboard session away from the Kiosk station", async () => {
    signedInAs("guard");
    const { router } = renderApp("/kiosk");

    await screen.findByRole("complementary", { name: "Sidebar" });
    expect(router.state.location.pathname).toBe("/");
  });

  it("nfr_002 can redirect instead of refusing", async () => {
    signedInAs("guard");
    const router = createMemoryRouter(
      [
        {
          path: "/audit",
          element: (
            <RequireSession kind="dashboard">
              <RouteGuard permission="audit.view" title="Audit Log" fallback="redirect" redirectTo="/home">
                <p>secret audit content</p>
              </RouteGuard>
            </RequireSession>
          ),
        },
        { path: "/home", element: <p>home page</p> },
      ],
      { initialEntries: ["/audit"] },
    );
    render(
      <AppProviders queryClient={createQueryClient({ retry: false })}>
        <RouterProvider router={router} />
      </AppProviders>,
    );

    expect(await screen.findByText("home page")).toBeInTheDocument();
    expect(screen.queryByText("secret audit content")).not.toBeInTheDocument();
  });
});
