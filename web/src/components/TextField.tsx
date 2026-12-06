import { type InputHTMLAttributes, useId } from "react";

export interface TextFieldProps extends InputHTMLAttributes<HTMLInputElement> {
  label: string;
}

/** Labeled single-line input matching the FR-1 field style. */
export function TextField({ label, id, className = "", ...props }: TextFieldProps) {
  const generatedId = useId();
  const inputId = id ?? generatedId;
  return (
    <div className={className}>
      <label htmlFor={inputId} className="mb-1.5 block text-[13px] font-medium">
        {label}
      </label>
      <input
        id={inputId}
        className="block h-[34px] w-full rounded-lg border border-line-strong bg-surface px-2.5 text-sm text-ink shadow-xs focus-visible:border-action focus-visible:outline-offset-0 disabled:cursor-not-allowed disabled:opacity-60"
        {...props}
      />
    </div>
  );
}
