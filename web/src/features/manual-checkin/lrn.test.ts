import { describe, expect, it } from "vitest";

import { containsLrn, shouldConceal } from "./lrn.ts";

describe("LRN detection", () => {
  it.each(["000000000001", "0000 0000 0001", "LRN:000000000001", "STUDENT_NO:000000000001", "lrn: 1", "LRN", "00000000"])(
    "nfr_003 hides %j while typing",
    (text) => expect(shouldConceal(text)).toBe(true),
  );

  it.each(["", "2026-00142", "STUDENT_NO:2026-00142", "PASS_NO:V-014", "1234567", "Ana Santos", "Lrnard"])(
    "fr_009 keeps %j readable",
    (text) => expect(shouldConceal(text)).toBe(false),
  );

  it("nfr_003 finds 12 digits inside other text", () => {
    expect(containsLrn("ID 0000-0000-0001")).toBe(true);
    expect(containsLrn("2026-00142")).toBe(false);
  });
});
