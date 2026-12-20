import { describe, expect, it } from "vitest";

import { NEW_VISITOR, VISIT, visitorFixture } from "./testing/fixtures.ts";
import { ageOn, type BiometricsDraft, checkConsent, EMPTY_BIOMETRICS, localToday, needsGuardian } from "./visitorBiometrics.ts";
import type { VisitorEntry } from "./visitorSource.ts";

const TODAY = "2026-12-20";

const newcomer = (is_minor = false): VisitorEntry => ({
  kind: "new",
  visitor: { ...NEW_VISITOR, is_minor },
  visit: VISIT,
});
const returning = (is_minor: boolean | null): VisitorEntry => ({
  kind: "returning",
  person: visitorFixture({ is_minor }),
  visit: VISIT,
  confirmDuplicate: false,
});
const yes = (changes: Partial<BiometricsDraft> = {}): BiometricsDraft => ({
  ...EMPTY_BIOMETRICS,
  consent: true,
  date_of_birth: "1990-05-17",
  ...changes,
});

describe("visitorBiometrics", () => {
  it("fr_011 starts without consent and refuses to go on without it", () => {
    expect(EMPTY_BIOMETRICS.consent).toBe(false);
    expect(checkConsent(newcomer(), EMPTY_BIOMETRICS, TODAY).errors).toHaveProperty("consent");
  });

  it("nfr_003 counts full years, with the birthday itself as 18", () => {
    expect(ageOn("2008-12-20", TODAY)).toBe(18);
    expect(ageOn("2008-12-21", TODAY)).toBe(17);
    expect(ageOn("2026-12-20", TODAY)).toBe(0);
    expect(ageOn("2026-12-21", TODAY)).toBeNull();
    expect(ageOn("1906-12-20", TODAY)).toBe(120);
    expect(ageOn("1905-12-20", TODAY)).toBeNull();
    expect(ageOn("", TODAY)).toBeNull();
    expect(localToday(new Date(2026, 0, 5, 23, 59))).toBe("2026-01-05");
  });

  it("nfr_003 asks for a guardian by date of birth, by the Guard's answer, or by the server's", () => {
    expect(needsGuardian(newcomer(), yes(), TODAY)).toBe(false);
    expect(needsGuardian(newcomer(), yes({ date_of_birth: "2010-05-17" }), TODAY)).toBe(true);
    // The Guard ticked "Minor", so an adult date of birth may be a typo.
    expect(needsGuardian(newcomer(true), yes(), TODAY)).toBe(true);
    expect(needsGuardian(newcomer(), yes({ guardianAsked: true }), TODAY)).toBe(true);
    // Registered as a minor, and 18 since.
    expect(needsGuardian(returning(true), yes({ date_of_birth: "" }), TODAY)).toBe(true);
    expect(needsGuardian(returning(true), yes({ date_of_birth: "2008-06-01" }), TODAY)).toBe(false);
    expect(needsGuardian(returning(null), yes({ date_of_birth: "" }), TODAY)).toBe(false);
  });

  it("fr_011 nfr_003 needs both guardian answers for a minor and sends none for an adult", () => {
    const minor = yes({ date_of_birth: "2010-05-17", guardian_name: "  Lito   Reyes " });
    expect(checkConsent(newcomer(), minor, TODAY)).toEqual({
      answers: null,
      errors: { guardian_relationship: expect.stringContaining("Enter how the guardian") },
    });
    const complete = { ...minor, guardian_relationship: "Father" };
    expect(checkConsent(newcomer(), complete, TODAY).answers).toEqual({
      consent: true,
      date_of_birth: "2010-05-17",
      guardian_name: "Lito Reyes",
      guardian_relationship: "Father",
    });
    expect(checkConsent(newcomer(), { ...complete, date_of_birth: "1990-05-17" }, TODAY).answers).toEqual({
      consent: true,
      date_of_birth: "1990-05-17",
      guardian_name: null,
      guardian_relationship: null,
    });
    const tooLong = { ...complete, guardian_name: "a".repeat(201), guardian_relationship: "b".repeat(101) };
    expect(Object.keys(checkConsent(newcomer(), tooLong, TODAY).errors ?? {})).toEqual([
      "guardian_name",
      "guardian_relationship",
    ]);
  });
});
