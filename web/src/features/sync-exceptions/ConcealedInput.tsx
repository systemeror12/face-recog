import { type InputHTMLAttributes, useId, useState } from "react";

import { INPUT_CLASS } from "../admin-settings/inputStyles.ts";
import { shouldConceal } from "../manual-checkin/lrn.ts";

export interface ConcealedInputProps
  extends Omit<InputHTMLAttributes<HTMLInputElement>, "type" | "onChange" | "value"> {
  label: string;
  hint?: string;
  value: string;
  onChange(value: string): void;
}

/**
 * Text field for an ID or a search. Text that may be an `LRN` turns into dots
 * and stays hidden until the field is empty again, as in `QrLookupInput`
 * (NFR-003, FR-3 D1).
 */
export function ConcealedInput({ label, hint, value, onChange, className = "", ...props }: ConcealedInputProps) {
  const inputId = useId();
  const hintId = useId();
  const [hidden, setHidden] = useState(false);
  const concealed = value !== "" && (hidden || shouldConceal(value));
  const help = concealed ? "Hidden because this may be an LRN." : hint;
  return (
    <div className={className}>
      <label htmlFor={inputId} className="mb-1.5 block text-[13px] font-medium">
        {label}
      </label>
      <input
        id={inputId}
        type={concealed ? "password" : "text"}
        // Not "off": browsers ignore it here and may offer to save the LRN as a password.
        autoComplete="one-time-code"
        autoCapitalize="off"
        spellCheck={false}
        aria-describedby={help ? hintId : undefined}
        value={value}
        onChange={(event) => {
          const next = event.target.value;
          setHidden(next !== "" && (concealed || shouldConceal(next)));
          onChange(next);
        }}
        className={`${INPUT_CLASS} w-full`}
        {...props}
      />
      {help && (
        <p id={hintId} className="mt-1 text-[12.5px] text-muted">
          {help}
        </p>
      )}
    </div>
  );
}
