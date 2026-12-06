import type { ChangeLine } from "./changes.ts";
import type {
  AttestationInput,
  ComplianceItemKey,
  ComplianceItemView,
  CompliancePatch,
  ComplianceStatus,
} from "./complianceApi.ts";

/** What one checklist row's controls hold. */
export interface ItemDraft {
  attested: boolean;
  /** `YYYY-MM-DD`, or empty. */
  date: string;
  reference: string;
}

/** Touched controls: the gate switch and any checklist rows. */
export interface ComplianceDraft {
  gate?: boolean;
  items: Partial<Record<ComplianceItemKey, ItemDraft>>;
}

export const EMPTY_COMPLIANCE_DRAFT: ComplianceDraft = { items: {} };

const MAX_REFERENCE_CHARS = 200;
const DATE = /^\d{4}-\d{2}-\d{2}$/;

export interface ItemState {
  view: ComplianceItemView;
  value: ItemDraft;
  changed: boolean;
  error: string | null;
}

export interface ComplianceState {
  gate: { value: boolean; saved: boolean; changed: boolean };
  items: ItemState[];
}

/** Today's local date as `YYYY-MM-DD`. */
export function localToday(now: Date = new Date()): string {
  const month = String(now.getMonth() + 1).padStart(2, "0");
  const day = String(now.getDate()).padStart(2, "0");
  return `${now.getFullYear()}-${month}-${day}`;
}

export function savedItemDraft(view: ComplianceItemView): ItemDraft {
  return {
    attested: view.attestation !== null,
    date: view.attestation?.date ?? "",
    reference: view.attestation?.reference ?? "",
  };
}

function itemChanged(view: ComplianceItemView, value: ItemDraft): boolean {
  const saved = view.attestation;
  if (value.attested !== (saved !== null)) {
    return true;
  }
  return saved !== null && (value.date !== saved.date || value.reference.trim() !== saved.reference);
}

function itemError(value: ItemDraft, today: string): string | null {
  if (!value.attested) {
    return null;
  }
  if (!DATE.test(value.date)) {
    return "Pick the date this item was attested.";
  }
  if (value.date > today) {
    return "The attestation date can't be in the future.";
  }
  const reference = value.reference.trim();
  if (reference === "") {
    return "Enter a reference, such as a document or registry number.";
  }
  if ([...reference].length > MAX_REFERENCE_CHARS) {
    return `Keep the reference to ${MAX_REFERENCE_CHARS} characters or fewer.`;
  }
  return null;
}

/** The gate and each row's state for the saved checklist and the draft. */
export function describeCompliance(
  saved: ComplianceStatus,
  draft: ComplianceDraft,
  today: string,
): ComplianceState {
  const gateValue = draft.gate ?? saved.gate_enforced;
  return {
    gate: { value: gateValue, saved: saved.gate_enforced, changed: gateValue !== saved.gate_enforced },
    items: saved.items.map((view) => {
      const value = draft.items[view.item] ?? savedItemDraft(view);
      const changed = itemChanged(view, value);
      return { view, value, changed, error: changed ? itemError(value, today) : null };
    }),
  };
}

export function changedCount(state: ComplianceState): number {
  return (state.gate.changed ? 1 : 0) + state.items.filter((item) => item.changed).length;
}

export function isSavable(state: ComplianceState): boolean {
  return state.items.every((item) => item.error === null);
}

function describeItem(value: ItemDraft): string {
  return value.attested ? `Attested ${value.date}, ${value.reference.trim()}` : "Not attested";
}

const onOff = (value: boolean) => (value ? "On" : "Off");

/** Old value -> new value lines for the reason dialog. */
export function complianceChanges(state: ComplianceState): ChangeLine[] {
  const lines: ChangeLine[] = [];
  if (state.gate.changed) {
    lines.push({
      label: "Enforce the DO 003 Compliance Gate",
      before: onOff(state.gate.saved),
      after: onOff(state.gate.value),
    });
  }
  for (const item of state.items.filter((entry) => entry.changed)) {
    lines.push({
      label: item.view.label,
      before: describeItem(savedItemDraft(item.view)),
      after: describeItem(item.value),
    });
  }
  return lines;
}

/** The `PATCH /api/settings/compliance/do003` body without the reason. */
export function compliancePatch(state: ComplianceState): CompliancePatch {
  const patch: CompliancePatch = {};
  if (state.gate.changed) {
    patch.gate_enforced = state.gate.value;
  }
  const items: Partial<Record<ComplianceItemKey, AttestationInput | null>> = {};
  for (const item of state.items.filter((entry) => entry.changed)) {
    items[item.view.item] = item.value.attested
      ? { date: item.value.date, reference: item.value.reference.trim() }
      : null;
  }
  if (Object.keys(items).length > 0) {
    patch.items = items;
  }
  return patch;
}
