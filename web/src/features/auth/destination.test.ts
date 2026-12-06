import { describe, expect, it } from "vitest";

import { sessionFor } from "../../test/fixtures.ts";
import { destinationAfterSignIn } from "./destination.ts";

describe("destinationAfterSignIn", () => {
  const admin = sessionFor("admin");

  it("nfr_001 returns to a same-origin app path after sign-in", () => {
    expect(destinationAfterSignIn(admin, { from: "/operators" })).toBe("/operators");
  });

  it("nfr_001 ignores unsafe or missing return paths", () => {
    expect(destinationAfterSignIn(admin, null)).toBe("/");
    expect(destinationAfterSignIn(admin, { from: "//example.com/x" })).toBe("/");
    expect(destinationAfterSignIn(admin, { from: "https://example.com" })).toBe("/");
    expect(destinationAfterSignIn(admin, { from: "/signin" })).toBe("/");
  });

  it("nfr_002 always sends a Kiosk session to the station", () => {
    expect(destinationAfterSignIn(sessionFor("guard", "kiosk"), { from: "/settings" })).toBe(
      "/kiosk",
    );
  });
});
