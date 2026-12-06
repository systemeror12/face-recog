import type { LucideIcon } from "lucide-react";
import type { ReactNode } from "react";

export interface EmptyStateProps {
  icon?: LucideIcon;
  title: string;
  children?: ReactNode;
  /** A way forward, such as a link back home. */
  action?: ReactNode;
}

/** FR-1 empty state inside a surface group. Never a blank page. */
export function EmptyState({ icon: Icon, title, children, action }: EmptyStateProps) {
  return (
    <div className="rounded-xl border border-line bg-surface shadow-xs">
      <div className="grid justify-items-start gap-2 px-5 py-7">
        {Icon && <Icon aria-hidden="true" className="size-5 text-muted" strokeWidth={1.75} />}
        <h2 className="text-[15px] font-semibold">{title}</h2>
        {children && <div className="max-w-[52ch] text-[13.5px] text-muted">{children}</div>}
        {action && <div className="mt-1">{action}</div>}
      </div>
    </div>
  );
}
