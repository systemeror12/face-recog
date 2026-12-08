import { ClipboardList } from "lucide-react";
import { useState } from "react";

import { Button } from "../../components/Button.tsx";
import { EmptyState } from "../../components/EmptyState.tsx";
import { AttendanceRow } from "./AttendanceRow.tsx";
import type { AttendanceRecordView } from "./realtimeApi.ts";

/** Rows shown at first and added by each "Show more". */
export const PAGE_SIZE = 100;

const HEAD = "px-4 py-2 text-left text-[12px] font-medium text-muted";

export interface AttendanceTableProps {
  /** Newest `time_in` first. */
  records: AttendanceRecordView[];
  timeZone: string;
  /** The server held back older records past its limit. */
  truncated: boolean;
}

/** Today's `Attendance Records`, newest check-in first (FR-008). */
export function AttendanceTable({ records, timeZone, truncated }: AttendanceTableProps) {
  const [limit, setLimit] = useState(PAGE_SIZE);

  if (records.length === 0) {
    return (
      <EmptyState icon={ClipboardList} title="No check-ins yet today">
        <p>Attendance Records appear here the moment someone checks in at a Kiosk.</p>
      </EmptyState>
    );
  }

  const shown = records.slice(0, limit);
  const more = records.length - shown.length;

  return (
    <section aria-label="Today's Attendance Records">
      <div className="mb-2.5 flex items-baseline justify-between gap-3 px-0.5">
        <h2 className="text-[15px] font-semibold">Today's Attendance Records</h2>
        <p className="text-[12.5px] text-muted tabular-nums">
          {records.length.toLocaleString()} {records.length === 1 ? "record" : "records"}
          {truncated && ", newest only"}
        </p>
      </div>
      <div className="overflow-x-auto rounded-xl border border-line bg-surface shadow-xs">
        <table className="w-full min-w-[560px] text-[13.5px]">
          <thead className="border-b border-line">
            <tr>
              <th scope="col" className={HEAD}>
                Person
              </th>
              <th scope="col" className={HEAD}>
                Time in
              </th>
              <th scope="col" className={HEAD}>
                Time out
              </th>
              <th scope="col" className={HEAD}>
                Status
              </th>
            </tr>
          </thead>
          <tbody className="divide-y divide-line">
            {shown.map((record) => (
              <AttendanceRow key={record.id} record={record} timeZone={timeZone} />
            ))}
          </tbody>
        </table>
      </div>
      {more > 0 && (
        <div className="mt-3 flex items-center gap-3">
          <Button size="sm" onClick={() => setLimit((current) => current + PAGE_SIZE)}>
            Show {Math.min(more, PAGE_SIZE)} more
          </Button>
          <span className="text-[12.5px] text-muted">{more.toLocaleString()} older not shown</span>
        </div>
      )}
    </section>
  );
}
