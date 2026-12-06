import type { InputHTMLAttributes } from "react";

export type SwitchProps = Omit<InputHTMLAttributes<HTMLInputElement>, "type" | "role">;

/** FR-1 on/off switch: a checkbox with the `switch` role. */
export function Switch({ className = "", ...props }: SwitchProps) {
  return (
    <input
      type="checkbox"
      role="switch"
      className={`relative h-5 w-[34px] flex-none cursor-pointer appearance-none rounded-full bg-line-strong transition-colors before:absolute before:top-0.5 before:left-0.5 before:size-4 before:rounded-full before:bg-white before:shadow-[0_1px_2px_rgb(0_0_0/0.25)] before:transition-transform checked:bg-action checked:before:translate-x-3.5 disabled:cursor-not-allowed disabled:opacity-50 ${className}`}
      {...props}
    />
  );
}
