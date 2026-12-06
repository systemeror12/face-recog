import { RotateCcw } from "lucide-react";
import type { ReactNode } from "react";

export interface SettingRowProps {
  /** Id of the control, so the label names it. */
  controlId: string;
  label: string;
  help?: string;
  /** The control, shown on the right. */
  children: ReactNode;
  /** Whether the draft differs from the saved value. */
  changed?: boolean;
  /** Saved value shown on a changed row. */
  savedValue?: string;
  /** Puts the draft back to the saved value. Hidden when read-only. */
  onReset?: () => void;
  /** Why the draft can't be saved yet. */
  error?: string | null;
}

/**
 * One grouped settings row: label and help on the left, control on the
 * right. A changed row gets an amber edge, its saved value, and a reset.
 */
export function SettingRow({
  controlId,
  label,
  help,
  children,
  changed = false,
  savedValue,
  onReset,
  error,
}: SettingRowProps) {
  const errorId = `${controlId}-error`;
  return (
    <div
      data-changed={changed || undefined}
      className={`grid gap-x-6 gap-y-2 px-4 py-3.5 sm:grid-cols-[minmax(0,1fr)_auto] sm:items-center ${changed ? "shadow-[inset_2px_0_0_var(--fr-pending)]" : ""}`}
    >
      <div className="min-w-0">
        <h3 className="text-sm leading-snug font-medium">
          <label htmlFor={controlId}>{label}</label>
        </h3>
        {help && <p className="mt-0.5 max-w-[62ch] text-[13px] text-muted">{help}</p>}
        {changed && savedValue !== undefined && (
          <p className="mt-1.5 flex items-center gap-1 text-[12.5px] font-medium text-pending">
            <span>Saved value: {savedValue}</span>
            {onReset && (
              <button
                type="button"
                onClick={onReset}
                aria-label={`Reset ${label}`}
                className="inline-flex h-[22px] cursor-pointer items-center gap-1 rounded-md px-1.5 text-xs hover:bg-pending-soft"
              >
                <RotateCcw aria-hidden="true" className="size-3" strokeWidth={2} />
                Reset
              </button>
            )}
          </p>
        )}
        {error && (
          <p id={errorId} role="alert" className="mt-1.5 text-[12.5px] font-medium text-blocked">
            {error}
          </p>
        )}
      </div>
      <div className="flex flex-wrap items-center gap-2.5 sm:justify-end">{children}</div>
    </div>
  );
}
