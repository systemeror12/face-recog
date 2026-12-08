import { StatusDot, type StatusTone } from "../../components/StatusDot.tsx";
import type { FeedStatus } from "./useRealtimeFeed.ts";

const STATES: Record<FeedStatus, { label: string; tone: StatusTone }> = {
  connecting: { label: "Connecting…", tone: "pending" },
  live: { label: "Live", tone: "running" },
  reconnecting: { label: "Reconnecting…", tone: "pending" },
  ended: { label: "Stopped", tone: "blocked" },
};

/** Top-bar pill showing whether live updates are flowing. */
export function FeedStatusBadge({ status }: { status: FeedStatus }) {
  const { label, tone } = STATES[status];
  return (
    <span
      role="status"
      aria-label={`Live updates: ${label}`}
      className="inline-flex h-[22px] items-center gap-2 rounded-md bg-subtle px-2 text-xs font-medium"
    >
      <StatusDot tone={tone} />
      {label}
    </span>
  );
}
