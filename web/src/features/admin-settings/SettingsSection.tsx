import type { ReactNode } from "react";

export interface SettingsSectionProps {
  title?: string;
  description?: string;
  children: ReactNode;
}

/** A titled group of settings rows, divided by hairlines. */
export function SettingsSection({ title, description, children }: SettingsSectionProps) {
  return (
    <section className="mb-7" aria-label={title}>
      {title && (
        <div className="mb-2.5 px-0.5">
          <h2 className="text-[15px] font-semibold">{title}</h2>
          {description && <p className="mt-0.5 text-[13px] text-muted">{description}</p>}
        </div>
      )}
      <div className="divide-y divide-line rounded-xl border border-line bg-surface shadow-xs">
        {children}
      </div>
    </section>
  );
}
