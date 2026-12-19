import { Ban, CircleCheck, Info, TriangleAlert, type LucideIcon } from "lucide-react";
import type { ReactNode } from "react";

export type NoticeTone = "ok" | "warning" | "blocked" | "info";

/** Status hues #14805E, #A35B00, and #C0352B, with text light enough for the slate drawer. */
const TONES: Record<NoticeTone, { icon: LucideIcon; className: string }> = {
  ok: { icon: CircleCheck, className: "border-[#14805e] bg-[#14805e]/20 text-[#a5ecd0]" },
  warning: { icon: TriangleAlert, className: "border-[#a35b00] bg-[#a35b00]/20 text-[#f3d49b]" },
  blocked: { icon: Ban, className: "border-[#c0352b] bg-[#c0352b]/20 text-[#ffc2bb]" },
  info: { icon: Info, className: "border-white/12 bg-white/4 text-[#dde1e7]" },
};

export interface NoticeProps {
  tone: NoticeTone;
  /** `alert` interrupts a screen reader, `status` waits. */
  role?: "alert" | "status" | "note";
  children: ReactNode;
}

/** A bordered status message inside the `Manual Check-In` drawer. */
export function Notice({ tone, role, children }: NoticeProps) {
  const { icon: Icon, className } = TONES[tone];
  return (
    <div
      role={role}
      className={`flex items-start gap-2.5 rounded border px-3 py-2.5 text-[13.5px] ${className}`}
    >
      <Icon aria-hidden="true" className="mt-0.5 size-4 flex-none" strokeWidth={1.75} />
      <div className="grid min-w-0 flex-1 gap-1">{children}</div>
    </div>
  );
}
