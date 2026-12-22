import { describe, expect, it } from "vitest";

import { FAKE_LRN } from "../manual-checkin/testing/fixtures.ts";
import { NEW_VISITOR, VISIT, visitorFixture } from "./testing/fixtures.ts";
import {
  checkVisitorForm,
  EMPTY_VISITOR_FORM,
  parseContactNumber,
  type VisitorField,
  type VisitorFormValues,
} from "./visitorForm.ts";

const FILLED: VisitorFormValues = { ...EMPTY_VISITOR_FORM, ...NEW_VISITOR, ...VISIT };
const checkNew = (changes: Partial<VisitorFormValues> = {}) =>
  checkVisitorForm({ kind: "new" }, { ...FILLED, ...changes });

describe("visitorForm", () => {
  it.each([
    ["09171234567", "09171234567"],
    ["9171234567", "9171234567"],
    [" +63 917 123 4567 ", "+639171234567"],
    ["0917-123-4567", "09171234567"],
    ["(02) 8123 4567", "0281234567"],
    ["123456", null],
    ["1234567890123456", null],
    ["0917123456x", null],
    ["91+71234567", null],
    ["", null],
  ])("fr_012 reads the contact number %j as the text %j, like the server", (typed, stored) => {
    expect(parseContactNumber(typed)).toBe(stored);
  });

  it("fr_012 builds a new Visitor without the optional fields left empty", () => {
    expect(checkNew({ given_name: " Cara  Mae ", middle_name: "  " })).toEqual({
      errors: null,
      entry: { kind: "new", visitor: { ...NEW_VISITOR, given_name: "Cara Mae" }, visit: VISIT },
    });
    expect(checkNew({ middle_name: "Cruz", name_suffix: "Jr.", sex: "female", is_minor: true }).entry).toMatchObject({
      visitor: { middle_name: "Cruz", name_suffix: "Jr.", sex: "female", is_minor: true },
    });
  });

  it("fr_012 asks a returning Visitor for visit details only", () => {
    const person = visitorFixture();
    const subject = { kind: "returning" as const, person };
    expect(checkVisitorForm(subject, { ...EMPTY_VISITOR_FORM, ...VISIT }, true).entry).toEqual({
      kind: "returning",
      person,
      visit: VISIT,
      confirmDuplicate: true,
    });
    expect(Object.keys(checkVisitorForm(subject, EMPTY_VISITOR_FORM).errors ?? {})).toEqual([
      "visit_purpose",
      "visit_host",
      "pass_no",
    ]);
  });

  it.each(["V-014", " V-014 ", "PASS_NO:V-014", "pass_no: V-014"])(
    "fr_012 reads the typed or scanned pass %j as V-014",
    (pass_no) => {
      expect(checkNew({ pass_no }).entry).toMatchObject({ visit: { pass_no: "V-014" } });
    },
  );

  it.each<[VisitorField, string]>([
    ["given_name", " "],
    ["family_name", "x".repeat(101)],
    ["visit_purpose", ""],
    ["visit_host", "x".repeat(201)],
    ["pass_no", "PASS_NO:"],
    ["pass_no", "STUDENT_NO:2026-00142"],
    ["pass_no", "x".repeat(65)],
    ["pass_no", "V\u{0}14"],
  ])("fr_012 refuses %s %j", (field, value) => {
    expect(Object.keys(checkNew({ [field]: value }).errors ?? {})).toEqual([field]);
  });

  it.each<[VisitorField, string]>([
    ["pass_no", `LRN:${FAKE_LRN}`],
    ["pass_no", FAKE_LRN],
    ["pass_no", "V:LRN:ABC"],
    ["visit_purpose", "Fix LRN 1234"],
    ["visit_host", `Student ${FAKE_LRN}`],
    ["given_name", "LRN 12"],
  ])("nfr_004 refuses an LRN in %s (%j) and never repeats it", (field, value) => {
    const { errors } = checkNew({ [field]: value });
    expect(errors?.[field]).toMatch(/Leave the LRN/);
    expect(JSON.stringify(errors)).not.toContain(value);
  });
});
