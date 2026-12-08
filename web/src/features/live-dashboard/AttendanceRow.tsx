import { memo } from "react";

import { StatusDot } from "../../components/StatusDot.tsx";
import { formatSchoolTime, personTypeLabel, STATUS_LABELS } from "./labels.ts";
import type { AttendanceRecordView } from "./realtimeApi.ts";

const CELL = "px-4 py-2.5 align-top";
const TAG = "inline-flex h-[18px] items-center rounded bg-subtle px-1.5 text-[11px] font-medium text-muted";

function TimeCell({ at, kiosk, timeZone }: { at: string | null; kiosk: string | null; timeZone: string }) {
  if (!at) {
    return <span className="text-faint">Not yet</span>;
  }
  return (
    <>
      <span className="tabular-nums">{formatSchoolTime(at, timeZone)}</span>
      {kiosk && <span className="block text-[12px] text-muted">{kiosk}</span>}
    </>
  );
}

/** One `Attendance Record` row. Memoized so a live update re-renders only its row. */
export const AttendanceRow = memo(function AttendanceRow({
  record,
  timeZone,
}: {
  record: AttendanceRecordView;
  timeZone: string;
}) {
  const status = STATUS_LABELS[record.status];
  const voided = record.status === "voided";
  return (
    <tr className={voided ? "text-muted" : undefined}>
      <td className={CELL}>
        <span className={`font-medium ${voided ? "line-through" : ""}`}>{record.full_name}</span>
        <span className="block text-[12px] text-muted">{personTypeLabel(record)}</span>
      </td>
      <td className={CELL}>
        <TimeCell at={record.time_in} kiosk={record.check_in_kiosk_name} timeZone={timeZone} />
      </td>
      <td className={CELL}>
        <TimeCell at={record.time_out} kiosk={record.check_out_kiosk_name} timeZone={timeZone} />
      </td>
      <td className={CELL}>
        <span className="inline-flex items-center gap-2 whitespace-nowrap">
          <StatusDot tone={status.tone} />
          {status.label}
        </span>
        <span className="mt-1 flex flex-wrap gap-1">
          {(record.check_in_method === "manual" || record.check_out_method === "manual") && (
            <span className={TAG}>Manual</span>
          )}
          {record.offline_queued && <span className={TAG}>Synced offline</span>}
        </span>
      </td>
    </tr>
  );
});
