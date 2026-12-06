import { render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

import App from "./App.tsx";
import { callsTo, mockApi } from "./test/mockApi.ts";

describe("App", () => {
  it("nfr_007 opens sign-in with the product name and an online server", async () => {
    const fetchMock = mockApi();
    render(<App />);

    expect(await screen.findByRole("heading", { name: "Sign in" })).toBeInTheDocument();
    expect(screen.getByText("FaceRecog")).toBeInTheDocument();
    expect(await screen.findByText("Server online")).toBeInTheDocument();
    expect(screen.getByText("v0.1.0")).toBeInTheDocument();
    expect(callsTo(fetchMock, "GET", "/health")).toHaveLength(1);
  });

  it("nfr_007 reports a degraded server when PostgreSQL is down", async () => {
    mockApi({
      "GET /health": {
        status: 503,
        body: { status: "degraded", database: "unavailable", version: "0.1.0" },
      },
    });
    render(<App />);

    expect(await screen.findByText("Database unavailable")).toBeInTheDocument();
  });

  it("nfr_007 reports an unreachable server when the request fails", async () => {
    vi.stubGlobal("fetch", vi.fn().mockRejectedValue(new TypeError("Failed to fetch")));
    render(<App />);

    expect(await screen.findByText("Server unreachable")).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "Sign in" })).toBeInTheDocument();
  });
});
