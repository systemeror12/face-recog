import { CircleCheck, RefreshCw, TriangleAlert, WifiOff } from "lucide-react";
import { useEffect } from "react";

import { formatClockTime } from "../../lib/time.ts";
import { KIOSK_BUTTON, KIOSK_GLASS } from "../kiosk/kioskStyles.ts";
import type { ReplaySummary, UnrecordedEntry } from "./offlineReplayApi.ts";
import type { OfflineSync, ReplayPhase } from "./useOfflineSync.ts";

/** The FR-010 text. */
export const OFFLINE_TITLE = "Kiosk Offline \u2014 Reconnecting...";
/** How long a sync without problems stays on screen. */
export const SYNCED_HOLD_MS = 8_000;

export type OfflineBannerProps = Pick<
  OfflineSync,
  "offline" | "pendingCount" | "phase" | "lastReplaySummary" | "dismissSummary"
>;

function entries(count: number): string {
  return count === 1 ? "1 saved entry" : `${count} saved entries`;
}

function progressText(phase: ReplayPhase, pendingCount: number): string | null {
  if (pendingCount === 0) {
    return null;
  }
  switch (phase) {
    case "syncing":
      return `Sending ${entries(pendingCount)}…`;
    case "retrying":
      return `${entries(pendingCount)} not sent yet. Trying again…`;
    case "forbidden":
      return `This Operator can't send ${entries(pendingCount)}. Ask an Admin to allow Manual Check-In and Visitor registration.`;
    case "idle":
      return null;
  }
}

/**
 * The offline state of the `Kiosk` and the result of the last sync (FR-010).
 * It sits above the scanning stage, or beside it opposite the Undo rail on a
 * wide screen. It covers nothing and never pushes the Guard dock off a wide
 * screen, so the dock and the open drawer stay usable.
 */
export function OfflineBanner({
  offline,
  pendingCount,
  phase,
  lastReplaySummary: summary,
  dismissSummary,
}: OfflineBannerProps) {
  const clean = summary !== null && summary.parked.length + summary.rejected.length === 0;
  useEffect(() => {
    if (!clean) {
      return;
    }
    const timer = window.setTimeout(dismissSummary, SYNCED_HOLD_MS);
    return () => window.clearTimeout(timer);
  }, [clean, dismissSummary, summary]);

  const progress = offline ? null : progressText(phase, pendingCount);
  if (!offline && !progress && !summary) {
    return null;
  }
  return (
    <section
      aria-label="Kiosk connection"
      className="relative z-10 mb-5 grid w-full max-w-[520px] gap-2 lg:absolute lg:top-3 lg:left-5 lg:mb-0 lg:max-w-[320px]"
    >
      {offline && (
        <div className="flex items-start gap-3 rounded-lg border border-[#a35b00] bg-[#a35b00] px-4 py-3.5 text-white">
          <WifiOff aria-hidden="true" className="mt-0.5 size-5 flex-none" strokeWidth={1.75} />
          <div className="grid min-w-0 gap-1 text-sm">
            <p role="alert" className="text-lg leading-snug font-semibold">
              {OFFLINE_TITLE}
            </p>
            <p>
              Face scanning has stopped. Manual Check-In and Walk-in Visitor still work and are saved
              on this Kiosk.
            </p>
            <p role="status" className="font-semibold tabular-nums">
              {pendingCount > 0 && `${entries(pendingCount)} waiting to be sent`}
            </p>
          </div>
        </div>
      )}
      {progress && (
        <p
          role="status"
          className={`flex items-center gap-2.5 rounded-lg px-4 py-3 text-sm tabular-nums ${KIOSK_GLASS}`}
        >
          <RefreshCw aria-hidden="true" className="size-4 flex-none" strokeWidth={1.75} />
          {progress}
        </p>
      )}
      {summary && <SyncSummary summary={summary} clean={clean} onDismiss={dismissSummary} />}
    </section>
  );
}

function rejectedText({ identifier, queuedAt, message }: UnrecordedEntry): string {
  const what = identifier ?? "An entry";
  return `${what}, saved at ${formatClockTime(queuedAt)}: ${message ?? "The server refused it."}`;
}

function SyncSummary({
  summary: { synced, parked, rejected },
  clean,
  onDismiss,
}: {
  summary: ReplaySummary;
  clean: boolean;
  onDismiss(): void;
}) {
  const Icon = clean ? CircleCheck : TriangleAlert;
  return (
    <div
      className={`flex items-start gap-3 rounded-lg border bg-[#16191e] px-4 py-3 text-sm ${clean ? "border-[#14805e]" : "border-[#a35b00]"}`}
    >
      <Icon
        aria-hidden="true"
        className={`mt-0.5 size-4 flex-none ${clean ? "text-[#45c495]" : "text-[#f3d49b]"}`}
        strokeWidth={2}
      />
      <div role={clean ? "status" : "alert"} className="grid min-w-0 flex-1 gap-1.5">
        {synced > 0 && <p>{entries(synced)} recorded.</p>}
        {parked.length > 0 && (
          <p>
            {entries(parked.length)} not recorded. Check Offline Sync Exceptions to fix{" "}
            {parked.length === 1 ? "it" : "them"}.
          </p>
        )}
        {rejected.length > 0 && (
          <>
            <p>{entries(rejected.length)} refused and not kept. Record again:</p>
            <ul className="grid max-h-32 list-disc gap-1 overflow-y-auto pl-4 break-words">
              {rejected.map((entry) => (
                <li key={entry.clientEntryId}>{rejectedText(entry)}</li>
              ))}
            </ul>
          </>
        )}
      </div>
      <button type="button" className={KIOSK_BUTTON} onClick={onDismiss}>
        Dismiss
      </button>
    </div>
  );
}
