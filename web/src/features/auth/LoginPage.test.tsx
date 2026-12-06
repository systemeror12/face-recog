import { act, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { sessionFor } from "../../test/fixtures.ts";
import { callsTo, mockApi } from "../../test/mockApi.ts";
import { renderApp } from "../../test/renderApp.tsx";

const INVALID = {
  status: 401,
  body: { error: "invalid_credentials", message: "Invalid username or password." },
};

function lockedOut(retryAfter: string) {
  return {
    status: 429,
    body: { error: "locked_out", message: "Too many failed sign-ins. Try again later." },
    headers: { "Retry-After": retryAfter },
  };
}

async function fillAndSubmit(
  user: ReturnType<typeof renderApp>["user"],
  username: string,
  password: string,
) {
  await user.clear(screen.getByLabelText("Username"));
  await user.type(screen.getByLabelText("Username"), username);
  await user.type(screen.getByLabelText("Password"), password);
  await user.click(screen.getByRole("button", { name: "Sign in" }));
}

describe("LoginPage", () => {
  afterEach(() => {
    vi.useRealTimers();
  });

  it("nfr_001 signs an Operator in and opens the dashboard shell", async () => {
    const fetchMock = mockApi({ "POST /api/auth/login": { body: sessionFor("admin") } });
    const { user, router } = renderApp("/signin");

    await screen.findByRole("heading", { name: "Sign in" });
    await fillAndSubmit(user, "admin.one", "correct horse battery");

    const sidebar = await screen.findByRole("complementary", { name: "Sidebar" });
    expect(within(sidebar).getByText("Avery Admin")).toBeInTheDocument();
    expect(within(sidebar).getByText("Admin")).toBeInTheDocument();
    expect(router.state.location.pathname).toBe("/");

    const [, init] = callsTo(fetchMock, "POST", "/api/auth/login")[0] ?? [];
    expect(JSON.parse(String(init?.body))).toEqual({
      username: "admin.one",
      password: "correct horse battery",
    });
  });

  it("nfr_001 shows no default account, no setup route, and points to bootstrap", async () => {
    mockApi();
    renderApp("/signin");

    expect(await screen.findByLabelText("Username")).toHaveValue("");
    expect(screen.getByLabelText("Password")).toHaveValue("");
    expect(screen.getByText("facerecog admin bootstrap")).toBeInTheDocument();
    expect(screen.queryByRole("link", { name: /set ?up/i })).not.toBeInTheDocument();
  });

  it("nfr_001 gives the same message for an unknown username and a wrong password", async () => {
    mockApi({ "POST /api/auth/login": INVALID });
    const { user } = renderApp("/signin");
    await screen.findByLabelText("Username");

    await fillAndSubmit(user, "nobody.here", "whatever");
    const first = (await screen.findByRole("alert")).textContent;

    await fillAndSubmit(user, "guard.one", "wrong password");
    const second = (await screen.findByRole("alert")).textContent;

    expect(first).toBe("Invalid username or password.");
    expect(second).toBe(first);
    expect(screen.getByLabelText("Password")).toHaveValue("");
  });

  it("nfr_001 shows the lockout banner with a live countdown and disables the form", async () => {
    vi.useFakeTimers({ toFake: ["setInterval", "clearInterval", "Date"], shouldAdvanceTime: true });
    mockApi({ "POST /api/auth/login": lockedOut("110") });
    const { user } = renderApp("/signin");
    await screen.findByLabelText("Username");

    await fillAndSubmit(user, "guard.one", "wrong password");

    const banner = await screen.findByRole("alert");
    expect(banner).toHaveTextContent("Sign-in is on hold");
    expect(within(banner).getByRole("timer")).toHaveTextContent("1:50");
    expect(banner).toHaveTextContent("30 seconds, then 2, 5, and 15 minutes");
    // Never says whether the account exists, and never echoes the username.
    expect(banner.textContent).not.toMatch(/guard\.one|account|not found|exist/i);
    expect(screen.getByLabelText("Username")).toBeDisabled();
    expect(screen.getByLabelText("Password")).toBeDisabled();
    expect(screen.getByRole("button", { name: "Sign in" })).toBeDisabled();

    act(() => {
      vi.advanceTimersByTime(10_000);
    });
    expect(within(banner).getByRole("timer")).toHaveTextContent("1:40");

    act(() => {
      vi.advanceTimersByTime(100_000);
    });
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    expect(screen.getByLabelText("Username")).toBeEnabled();
  });

  it("nfr_001 falls back to the first hold step when Retry-After is missing", async () => {
    mockApi({
      "POST /api/auth/login": {
        status: 429,
        body: { error: "locked_out", message: "Too many failed sign-ins. Try again later." },
      },
    });
    const { user } = renderApp("/signin");
    await screen.findByLabelText("Username");

    await fillAndSubmit(user, "guard.one", "wrong password");

    expect(await screen.findByRole("timer")).toHaveTextContent("0:30");
  });

  it("nfr_001 skips sign-in when a session is already live", async () => {
    mockApi({ "GET /api/auth/me": { body: sessionFor("guard") } });
    const { router } = renderApp("/signin");

    await screen.findByRole("complementary", { name: "Sidebar" });
    expect(router.state.location.pathname).toBe("/");
  });
});
