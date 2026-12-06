import { ScanFace } from "lucide-react";

/** FaceRecog mark and name. */
export function Brand({ subtitle = "Campus Attendance Monitoring" }: { subtitle?: string }) {
  return (
    <div className="flex min-w-0 items-center gap-2.5">
      <span className="grid size-[26px] flex-none place-items-center rounded-[7px] bg-action text-white">
        <ScanFace aria-hidden="true" className="size-[18px]" strokeWidth={2} />
      </span>
      <div className="min-w-0">
        <p className="text-sm font-semibold tracking-tight">FaceRecog</p>
        <p className="truncate text-xs text-muted">{subtitle}</p>
      </div>
    </div>
  );
}
