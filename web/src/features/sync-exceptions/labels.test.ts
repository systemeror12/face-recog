import { describe, expect, it } from "vitest";

import { buildEdit, editFields } from "./entryEdit.ts";
import {
  dismissOnlyReason,
  EDIT_HOLDS_LRN,
  failureLabel,
  maskLrn,
  NOTE_HOLDS_LRN,
  REASON_REQUIRED,
  resolutionProblem,
} from "./labels.ts";
import { exceptionFixture, manualEntry, walkInEntry } from "./testing/fixtures.ts";

describe("Offline Sync Exception rules", () => {
  it("nfr_003 masks anything shaped like an LRN and leaves other numbers alone", () => {
    expect(maskLrn("ID 000000000142, maybe")).toBe("ID ********0142, maybe");
    expect(maskLrn("0000-0000-0142")).toBe("********0142");
    for (const text of ["2026-00142", "0000000001423", "2026-12-08 to 2026-12-09", "********0142"]) {
      expect(maskLrn(text)).toBe(text);
    }
  });

  it("nfr_005 needs a dismissal reason and keeps an LRN out of the Audit Log", () => {
    const dismiss = (reason: string) => resolutionProblem({ action: "dismiss", reason });
    expect(dismiss("  ")).toBe(REASON_REQUIRED);
    expect(dismiss("was LRN 1234")).toBe(NOTE_HOLDS_LRN);
    expect(dismiss("really 000000000142")).toBe(NOTE_HOLDS_LRN);
    expect(dismiss("Typed twice on 2026-12-08")).toBeNull();
    expect(resolutionProblem({ action: "match", personId: "p", note: "" })).toBeNull();
    expect(resolutionProblem({ action: "match", personId: "p", note: "000000000142" })).toBe(NOTE_HOLDS_LRN);
  });

  it("nfr_003 refuses an LRN as an edited ID but not a 12-digit contact number", () => {
    const retry = (edit: Record<string, string>) => resolutionProblem({ action: "retry", edit, note: "" });
    for (const value of ["000000000142", "LRN:000000000142", "STUDENT_NO:LRN:7", "000-000-000-142"]) {
      expect(retry({ identifier_value: value })).toBe(EDIT_HOLDS_LRN);
      expect(retry({ pass_no: value })).toBe(EDIT_HOLDS_LRN);
    }
    expect(retry({ identifier_value: "PASS_NO:V-014" })).toBeNull();
    expect(retry({ contact_number: "639170000000" })).toBeNull();
  });

  it("fr_010 nfr_003 sends only changed fields and never a masked value", () => {
    const masked = editFields(manualEntry({ identifier_value: "********0142" }));
    expect(masked.find(({ name }) => name === "identifier_value")).toMatchObject({
      initial: "",
      hint: "Now ********0142. Leave blank to keep it.",
    });
    expect(buildEdit(masked, { identifier_type: "PASS_NO", identifier_value: " " })).toEqual({
      edit: { identifier_type: "PASS_NO" },
    });

    const walkIn = editFields(walkInEntry({ middle_name: "Lim" }));
    expect(
      buildEdit(walkIn, { pass_no: " V-015 ", middle_name: "", given_name: "Cara ", is_minor: true }),
    ).toEqual({ edit: { pass_no: "V-015", middle_name: null, is_minor: true } });
    expect(buildEdit(walkIn, { visit_host: "" })).toEqual({ problem: "Person or office to visit can't be blank." });
  });

  it("fr_010 allows only a dismissal for an impossible time or an unreadable entry", () => {
    const at = (queued_at: string) => dismissOnlyReason(exceptionFixture({ queued_at }));
    // Received at 2026-12-08T01:20:00Z. The limits themselves are accepted.
    expect(at("2026-12-08T01:25:00Z")).toBeNull();
    expect(at("2026-12-08T01:25:01Z")).toMatch(/more than 5 minutes after/);
    expect(at("2026-12-01T01:20:00Z")).toBeNull();
    expect(at("2026-12-01T01:19:59Z")).toMatch(/more than 7 days before/);
    expect(dismissOnlyReason(exceptionFixture({ entry: null }))).toMatch(/can't be read/);
  });

  it("fr_010 names every failure the server can report", () => {
    expect(failureLabel("person_not_found")).toBe("Unknown ID");
    expect(failureLabel("clock_skew")).toBe("Clock skew");
    expect(failureLabel("open_session_elsewhere")).toBe("Session conflict");
    expect(failureLabel("pass_no_in_use")).toBe("Pass in use");
    expect(failureLabel("something_new")).toBe("Could not be recorded");
  });
});
