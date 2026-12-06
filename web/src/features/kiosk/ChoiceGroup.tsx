import { useId } from "react";

import type { Choice } from "./kioskLabels.ts";

export interface ChoiceGroupProps<T extends string> {
  legend: string;
  help: string;
  choices: readonly Choice<T>[];
  value: NoInfer<T>;
  onChange: (value: T) => void;
  disabled?: boolean;
}

/** A settings section of radio rows, matching the FR-1 grouped rows. */
export function ChoiceGroup<T extends string>({
  legend,
  help,
  choices,
  value,
  onChange,
  disabled = false,
}: ChoiceGroupProps<T>) {
  const name = useId();
  return (
    <fieldset disabled={disabled} className="min-w-0">
      <legend className="text-[15px] font-semibold">{legend}</legend>
      <p className="mt-0.5 mb-2.5 text-[13px] text-muted">{help}</p>
      <div className="overflow-hidden rounded-xl border border-line bg-surface shadow-xs">
        {choices.map((choice) => (
          <label
            key={choice.value}
            className="flex cursor-pointer items-start gap-3 px-4 py-3 not-first:border-t not-first:border-line has-checked:bg-action-soft"
          >
            <input
              type="radio"
              name={name}
              value={choice.value}
              checked={value === choice.value}
              onChange={() => onChange(choice.value)}
              className="mt-1 accent-[var(--fr-action)]"
            />
            <span>
              <span className="block text-[13.5px] font-medium">{choice.label}</span>
              <span className="block text-[12.5px] text-muted">{choice.help}</span>
            </span>
          </label>
        ))}
      </div>
    </fieldset>
  );
}
