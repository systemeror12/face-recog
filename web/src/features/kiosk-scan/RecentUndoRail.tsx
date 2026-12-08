import { CircleCheck, Info, Lock, Undo2 } from "lucide-react";

import type { LockMode } from "../../lib/kiosks.ts";
import { formatClockTime } from "../../lib/time.ts";
import { KIOSK_BUTTON, KIOSK_GLASS } from "../kiosk/kioskStyles.ts";
import type { UndoBanner } from "./useScanUndo.ts";
import { useNow } from "./useNow.ts";
import type { UndoWindow } from "./useUndoWindows.ts";

export interface RecentUndoRailProps {
  /** Every scan still inside its Undo window, newest first. */
  items: readonly UndoWindow[];
  lockMode: LockMode;
  onUndo(item: UndoWindow): void;
  /** A short confirmation after an Undo, or why it could not run. */
  banner: UndoBanner | null;
}

const ACTION_LABELS: Record<UndoWindow["action"], string> = {
  check_in: "Check-in",
  check_out: "Check-out",
};

/**
 * The Guard's list of recent scans that can still be undone (FR-006). Each
 * item counts down its own 30-second window and drops out when it closes.
 * On an `Unattended` `Kiosk` each Undo shows a lock: it needs a password or
 * PIN after the reason.
 */
export function RecentUndoRail({ items, lockMode, onUndo, banner }: RecentUndoRailProps) {
  const now = useNow(items.length > 0);
  const locked = lockMode === "unattended";
  if (items.length === 0 && !banner) {
    return null;
  }
  return (
    <aside
      aria-label="Recent scans"
      className={`grid w-full max-w-[340px] gap-2 rounded-md p-2.5 ${KIOSK_GLASS}`}
    >
      {banner && (
        <p
          role="status"
          className="inline-flex items-center gap-2 rounded px-2 py-1.5 text-[13px] text-[#dde1e7]"
        >
          {banner.tone === "done" ? (
            <CircleCheck aria-hidden="true" className="size-4 flex-none text-[#45c495]" strokeWidth={2} />
          ) : (
            <Info aria-hidden="true" className="size-4 flex-none text-[#8dadff]" strokeWidth={2} />
          )}
          {banner.text}
        </p>
      )}
      {items.length > 0 && (
        <>
          <h2 className="px-1 text-[12px] font-medium tracking-wide text-[#9aa1ad] uppercase">
            Undo within 30 seconds
          </h2>
          <ul className="grid gap-1.5">
            {items.map((item) => {
              const secondsLeft = Math.max(0, Math.ceil((item.deadline - now) / 1000));
              const action = ACTION_LABELS[item.action];
              return (
                <li
                  key={item.token}
                  aria-label={`${item.fullName}, ${action}`}
                  className="flex items-center gap-3 rounded border border-white/8 bg-white/4 px-3 py-2"
                >
                  <div className="min-w-0 flex-1">
                    <p className="truncate text-sm font-medium">{item.fullName}</p>
                    <p className="text-[12.5px] text-[#9aa1ad]">
                      {action} {formatClockTime(item.recordedAt)}
                    </p>
                  </div>
                  <span
                    role="timer"
                    className="text-[13px] font-medium text-[#dde1e7] tabular-nums"
                    aria-label={`${secondsLeft} seconds left`}
                  >
                    {secondsLeft}s
                  </span>
                  <button
                    type="button"
                    onClick={() => onUndo(item)}
                    aria-label={`Undo ${action.toLowerCase()} for ${item.fullName}${locked ? ", needs password or PIN" : ""}`}
                    className={`${KIOSK_BUTTON} h-9 px-3 text-[13px]`}
                  >
                    <Undo2 aria-hidden="true" className="size-4" strokeWidth={1.75} />
                    Undo
                    {locked && <Lock aria-hidden="true" className="size-3.5 opacity-70" strokeWidth={2} />}
                  </button>
                </li>
              );
            })}
          </ul>
        </>
      )}
    </aside>
  );
}
