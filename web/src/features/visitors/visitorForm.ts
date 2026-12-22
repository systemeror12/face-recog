import { holdsLrn } from "../manual-checkin/lrn.ts";
import type { NewVisitorDetails, Sex, VisitDetails, VisitorMatch } from "./visitorsApi.ts";
import type { VisitorEntry } from "./visitorSource.ts";

/** Server limits (`src/visitors/mod.rs`, `src/visitors/register_walkin.rs`). */
export const MAX_NAME_CHARS = 100;
export const MAX_VISIT_TEXT_CHARS = 200;
export const MAX_PASS_NO_CHARS = 64;

/** What the `Guard` typed, not yet checked. The drawer keeps it between steps. */
export interface VisitorFormValues {
  given_name: string;
  middle_name: string;
  family_name: string;
  name_suffix: string;
  contact_number: string;
  /** `null` until the `Guard` picks. There is no default (FR-4 D2). */
  is_minor: boolean | null;
  sex: Sex | "";
  visit_purpose: string;
  visit_host: string;
  pass_no: string;
}

export const EMPTY_VISITOR_FORM: VisitorFormValues = {
  given_name: "",
  middle_name: "",
  family_name: "",
  name_suffix: "",
  contact_number: "",
  is_minor: null,
  sex: "",
  visit_purpose: "",
  visit_host: "",
  pass_no: "",
};

export type VisitorField = keyof VisitorFormValues;
export type VisitorFormErrors = Partial<Record<VisitorField, string>>;

/** Who the visit is for. */
export type VisitorSubject = { kind: "new" } | { kind: "returning"; person: VisitorMatch };

const LRN_REFUSED = "Leave the LRN, or any 12-digit number, out of this field.";
const PASS_NO_INVALID = `Enter or scan the pass number, at most ${MAX_PASS_NO_CHARS} characters.`;

/**
 * A contact number as the server stores it: 7 to 15 digits with an optional
 * leading `+`, without separators. It stays text, so `09171234567` keeps its
 * zero (FR-012). `null` when it isn't one.
 */
export function parseContactNumber(text: string): string | null {
  const number = text.trim().replace(/[ .()-]/g, "");
  return /^\+?\d{7,15}$/.test(number) ? number : null;
}

/** A typed or scanned pass. `PASS_NO:V-014` reads as `V-014`. `null` for another kind of ID. */
function parsePassNo(text: string): string | null {
  const [, prefix, rest] = /^([^:]*):(.*)$/s.exec(text.trim()) ?? [];
  switch (prefix?.trim().toUpperCase()) {
    case "PASS_NO":
      return rest?.trim() ?? null;
    case "LRN":
    case "STUDENT_NO":
    case "EMPLOYEE_NO":
      return null;
    default:
      return text.trim();
  }
}

function fits(text: string, max: number): boolean {
  return text !== "" && [...text].length <= max && !/\p{Cc}/u.test(text);
}

/**
 * Checks the form by the server's rules, so an entry saved offline can't be
 * refused later for its shape (FR-010, FR-012). An `LRN` is refused in every
 * free text, because the replay drops an entry that names one (NFR-004). No
 * message repeats what was typed.
 */
export function checkVisitorForm(
  subject: VisitorSubject,
  values: VisitorFormValues,
  confirmDuplicate = false,
): { entry: VisitorEntry; errors: null } | { entry: null; errors: VisitorFormErrors } {
  const errors: VisitorFormErrors = {};
  const text = (field: VisitorField, value: string, max: number, message: string): string => {
    if (!fits(value, max)) {
      errors[field] = message;
    } else if (holdsLrn(value)) {
      errors[field] = LRN_REFUSED;
    }
    return value;
  };
  const name = (
    field: "given_name" | "middle_name" | "family_name" | "name_suffix",
    label: string,
  ) =>
    text(
      field,
      values[field].trim().replace(/\s+/g, " "),
      MAX_NAME_CHARS,
      `Enter the ${label}, at most ${MAX_NAME_CHARS} characters.`,
    );

  let visitor: NewVisitorDetails | null = null;
  if (subject.kind === "new") {
    const contact = parseContactNumber(values.contact_number);
    if (contact === null) {
      errors.contact_number = "Enter a contact number with 7 to 15 digits, such as 09171234567.";
    }
    if (values.is_minor === null) {
      errors.is_minor = "Pick adult or minor.";
    }
    visitor = {
      given_name: name("given_name", "given name"),
      ...(values.middle_name.trim() && { middle_name: name("middle_name", "middle name") }),
      family_name: name("family_name", "family name"),
      ...(values.name_suffix.trim() && { name_suffix: name("name_suffix", "suffix") }),
      contact_number: contact ?? "",
      is_minor: values.is_minor ?? false,
      ...(values.sex && { sex: values.sex }),
    };
  }

  const visit: VisitDetails = {
    visit_purpose: text(
      "visit_purpose",
      values.visit_purpose.trim(),
      MAX_VISIT_TEXT_CHARS,
      `Enter the visit purpose, at most ${MAX_VISIT_TEXT_CHARS} characters.`,
    ),
    visit_host: text(
      "visit_host",
      values.visit_host.trim(),
      MAX_VISIT_TEXT_CHARS,
      `Enter who the visit is for, at most ${MAX_VISIT_TEXT_CHARS} characters.`,
    ),
    pass_no: text(
      "pass_no",
      parsePassNo(values.pass_no) ?? "",
      MAX_PASS_NO_CHARS,
      PASS_NO_INVALID,
    ),
  };
  if (/(^|:)\s*lrn\s*:/i.test(values.pass_no)) {
    errors.pass_no = LRN_REFUSED;
  }

  if (Object.keys(errors).length > 0) {
    return { entry: null, errors };
  }
  return {
    entry: visitor
      ? { kind: "new", visitor, visit }
      : {
          kind: "returning",
          person: (subject as Extract<VisitorSubject, { kind: "returning" }>).person,
          visit,
          confirmDuplicate,
        },
    errors: null,
  };
}
