import type { LucideIcon } from "lucide-react";
import type { ReactNode } from "react";

export type NoticeTone = "info" | "warn" | "stop" | "neutral";

const TONES: Record<NoticeTone, string> = {
  neutral: "border-line bg-subtle text-ink",
  info: "border-transparent bg-action-soft text-ink [&>svg]:text-link",
  warn: "border-transparent bg-pending-soft text-ink [&>svg]:text-pending",
  stop: "border-transparent bg-blocked-soft text-ink [&>svg]:text-blocked",
};

export interface NoticeProps {
  tone?: NoticeTone;
  icon?: LucideIcon;
  title: ReactNode;
  children?: ReactNode;
  /** `alert` for urgent blocking states, `status` for polite updates. */
  role?: "alert" | "status";
  className?: string;
}

/** FR-1 callout: an icon, a bold first line, and optional detail. */
export function Notice({
  tone = "neutral",
  icon: Icon,
  title,
  children,
  role,
  className = "",
}: NoticeProps) {
  return (
    <div
      role={role}
      className={`flex items-start gap-2.5 rounded-[10px] border px-3.5 py-3 text-[13.5px] ${TONES[tone]} ${className}`}
    >
      {Icon && <Icon aria-hidden="true" className="mt-0.5 size-4 flex-none" strokeWidth={1.75} />}
      <div className="flex min-w-0 flex-col gap-1.5">
        <p className="font-semibold">{title}</p>
        {children}
      </div>
    </div>
  );
}
