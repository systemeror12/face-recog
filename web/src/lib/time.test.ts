import { describe, expect, it } from "vitest";

import { formatCountdown } from "./time.ts";

describe("formatCountdown", () => {
  it("nfr_001 formats lockout countdowns as m:ss", () => {
    expect(formatCountdown(110)).toBe("1:50");
    expect(formatCountdown(30)).toBe("0:30");
    expect(formatCountdown(900)).toBe("15:00");
    expect(formatCountdown(-5)).toBe("0:00");
  });
});
