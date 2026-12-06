import { RotateCcw } from "lucide-react";

import { INPUT_CLASS } from "./inputStyles.ts";
import type { ItemDraft, ItemState } from "./complianceDraft.ts";
import { Switch } from "./Switch.tsx";

export interface ComplianceItemRowProps {
  state: ItemState;
  /** Latest date the date field accepts. */
  today: string;
  onChange: (value: ItemDraft) => void;
  onReset: () => void;
}

/** One DO 003 item: attested switch, date, reference, and its saved badge. */
export function ComplianceItemRow({ state, today, onChange, onReset }: ComplianceItemRowProps) {
  const { view, value, changed, error } = state;
  const base = `do003-${view.item}`;
  const attestedSaved = view.attestation !== null;

  function toggle(attested: boolean) {
    onChange({ ...value, attested, date: attested && value.date === "" ? today : value.date });
  }

  return (
    <div
      data-changed={changed || undefined}
      className={`flex items-start gap-3 px-4 py-3.5 ${changed ? "shadow-[inset_2px_0_0_var(--fr-pending)]" : ""}`}
    >
      <Switch
        id={`${base}-attested`}
        checked={value.attested}
        onChange={(event) => toggle(event.target.checked)}
        className="mt-px"
      />
      <div className="min-w-0 flex-1">
        <div className="flex flex-wrap items-center gap-2">
          <h3 className="text-sm leading-snug font-medium">
            <label htmlFor={`${base}-attested`}>{view.label}</label>
          </h3>
          <span
            className={`inline-flex h-[22px] items-center rounded-md px-2 text-xs font-medium whitespace-nowrap ${attestedSaved ? "bg-running-soft text-running" : "bg-blocked-soft text-blocked"}`}
          >
            {attestedSaved ? "Attested" : "Not attested"}
          </span>
        </div>
        <div className="mt-2.5 grid max-w-[520px] gap-2.5 sm:grid-cols-[160px_minmax(0,1fr)]">
          <div>
            <label htmlFor={`${base}-date`} className="mb-1.5 block text-[13px] font-medium">
              Date
            </label>
            <input
              id={`${base}-date`}
              type="date"
              max={today}
              value={value.date}
              disabled={!value.attested}
              aria-invalid={error !== null || undefined}
              onChange={(event) => onChange({ ...value, date: event.target.value })}
              className={`${INPUT_CLASS} w-full tabular-nums`}
            />
          </div>
          <div>
            <label htmlFor={`${base}-reference`} className="mb-1.5 block text-[13px] font-medium">
              Reference
            </label>
            <input
              id={`${base}-reference`}
              type="text"
              maxLength={200}
              value={value.reference}
              disabled={!value.attested}
              aria-invalid={error !== null || undefined}
              onChange={(event) => onChange({ ...value, reference: event.target.value })}
              className={`${INPUT_CLASS} w-full`}
            />
          </div>
        </div>
        {error && (
          <p role="alert" className="mt-1.5 text-[12.5px] font-medium text-blocked">
            {error}
          </p>
        )}
        {changed && (
          <button
            type="button"
            onClick={onReset}
            aria-label={`Reset ${view.label}`}
            className="mt-1.5 inline-flex h-[22px] cursor-pointer items-center gap-1 rounded-md px-1.5 text-xs font-medium text-pending hover:bg-pending-soft"
          >
            <RotateCcw aria-hidden="true" className="size-3" strokeWidth={2} />
            Reset
          </button>
        )}
      </div>
    </div>
  );
}
