import { render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

import App from "./App.tsx";

function stubHealth(status: number, body: unknown) {
  vi.stubGlobal(
    "fetch",
    vi.fn().mockResolvedValue(
      new Response(JSON.stringify(body), {
        status,
        headers: { "Content-Type": "application/json" },
      }),
    ),
  );
}

describe("App shell", () => {
  it("nfr_007 shows the product name and an online server", async () => {
    stubHealth(200, { status: "ok", database: "ok", version: "0.1.0" });
    render(<App />);

    expect(screen.getByRole("heading", { name: "FaceRecog" })).toBeInTheDocument();
    expect(await screen.findByText("Server online")).toBeInTheDocument();
    expect(screen.getByText("v0.1.0")).toBeInTheDocument();
    expect(fetch).toHaveBeenCalledWith("/health", expect.anything());
  });

  it("nfr_007 reports a degraded server when PostgreSQL is down", async () => {
    stubHealth(503, { status: "degraded", database: "unavailable", version: "0.1.0" });
    render(<App />);

    expect(await screen.findByText("Database unavailable")).toBeInTheDocument();
  });

  it("nfr_007 reports an unreachable server when the request fails", async () => {
    vi.stubGlobal("fetch", vi.fn().mockRejectedValue(new TypeError("Failed to fetch")));
    render(<App />);

    expect(await screen.findByText("Server unreachable")).toBeInTheDocument();
  });
});
