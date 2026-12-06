import type { ButtonHTMLAttributes } from "react";

export type ButtonVariant = "default" | "primary" | "ghost";
export type ButtonSize = "sm" | "md" | "lg";

const VARIANTS: Record<ButtonVariant, string> = {
  default: "border-line-strong bg-surface text-ink shadow-xs hover:bg-subtle",
  primary: "border-action bg-action text-white shadow-xs hover:border-action-hover hover:bg-action-hover",
  ghost: "border-transparent bg-transparent text-muted hover:bg-subtle hover:text-ink",
};

const SIZES: Record<ButtonSize, string> = {
  sm: "h-7 gap-1.5 px-2.5 text-[12.5px]",
  md: "h-8 gap-1.5 px-3 text-[13.5px]",
  lg: "h-10 gap-2 px-4 text-sm",
};

export interface ButtonProps extends ButtonHTMLAttributes<HTMLButtonElement> {
  variant?: ButtonVariant;
  size?: ButtonSize;
  block?: boolean;
}

/** FR-1 button: neutral, primary action blue, or ghost. */
export function Button({
  variant = "default",
  size = "md",
  block = false,
  className = "",
  type = "button",
  ...props
}: ButtonProps) {
  return (
    <button
      type={type}
      className={[
        "inline-flex cursor-pointer items-center justify-center rounded-lg border font-medium leading-none whitespace-nowrap transition-colors active:scale-[.98] disabled:cursor-not-allowed disabled:opacity-50 disabled:active:scale-100",
        VARIANTS[variant],
        SIZES[size],
        block ? "w-full" : "",
        className,
      ].join(" ")}
      {...props}
    />
  );
}
