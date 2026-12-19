import { MANUAL_REASONS } from "../manual-checkin/manualCheckInApi.ts";
import { IDENTIFIER_TYPES, isMasked, maskLrn } from "./labels.ts";
import type { EntryEdit, EntryView } from "./syncExceptionsApi.ts";

type FieldValue = string | boolean;

/** One editable field of a queued entry. */
export interface EditField {
  name: string;
  label: string;
  kind: "text" | "id" | "select" | "check";
  /** What the form starts with. Blank when the queued value is hidden. */
  initial: FieldValue;
  hint?: string;
  maxLength?: number;
  /** Where the cursor starts. */
  autoFocus?: boolean;
  /** May be cleared. */
  optional?: boolean;
  options?: ReadonlyArray<{ value: string; label: string }>;
}

/** Starts a text field from the queued value, or blank when that is masked. */
function textField(
  name: string,
  label: string,
  current: string | null,
  extra: Partial<EditField> = {},
): EditField {
  const shown = maskLrn(current ?? "");
  return {
    name,
    label,
    kind: "text",
    ...extra,
    ...(isMasked(shown) ? { initial: "", hint: `Now ${shown}. Leave blank to keep it.` } : { initial: shown }),
  };
}

/** The fields the server lets an `Operator` edit. Captured time and mode stay (FR-3 D3). */
export function editFields(entry: EntryView): EditField[] {
  if (entry.kind === "manual_check_in") {
    return [
      {
        name: "identifier_type",
        label: "ID type",
        kind: "select",
        initial: entry.identifier_type ?? "",
        options: IDENTIFIER_TYPES,
      },
      textField("identifier_value", "ID", entry.identifier_value, { kind: "id", maxLength: 200, autoFocus: true }),
      {
        name: "reason",
        label: "Manual Check-In reason",
        kind: "select",
        initial: entry.reason,
        options: MANUAL_REASONS,
      },
      textField("note", "Manual Check-In note", entry.note, { optional: true, maxLength: 1000 }),
    ];
  }
  const contact = entry.contact_last_four;
  return [
    textField("given_name", "Given name", entry.given_name, { maxLength: 100, autoFocus: true }),
    textField("middle_name", "Middle name", entry.middle_name, { optional: true, maxLength: 100 }),
    textField("family_name", "Family name", entry.family_name, { maxLength: 100 }),
    textField("name_suffix", "Name suffix", entry.name_suffix, { optional: true, maxLength: 100 }),
    {
      name: "contact_number",
      label: "Contact number",
      kind: "text",
      initial: "",
      maxLength: 40,
      hint: contact
        ? `Now ends in ${contact}. Leave blank to keep it.`
        : "The saved number is not valid. Type it again.",
    },
    textField("visit_purpose", "Purpose of visit", entry.visit_purpose, { maxLength: 200 }),
    textField("visit_host", "Person or office to visit", entry.visit_host, { maxLength: 200 }),
    textField("pass_no", "Pass No.", entry.pass_no, { kind: "id", maxLength: 64 }),
    { name: "is_minor", label: "Under 18", kind: "check", initial: entry.is_minor },
  ];
}

export type EditResult = { edit: EntryEdit } | { problem: string };

/**
 * Only the fields that changed. A hidden value that was left blank is not a
 * change, so a masked one never goes back to the server (NFR-003).
 */
export function buildEdit(fields: readonly EditField[], values: Record<string, FieldValue>): EditResult {
  const edit: EntryEdit = {};
  for (const { name, label, initial, optional } of fields) {
    const typed = values[name] ?? initial;
    const value = typeof typed === "string" ? typed.trim() : typed;
    if (value === (typeof initial === "string" ? initial.trim() : initial)) {
      continue;
    }
    if (value === "" && !optional) {
      return { problem: `${label} can't be blank.` };
    }
    edit[name] = value === "" ? null : value;
  }
  return { edit };
}
