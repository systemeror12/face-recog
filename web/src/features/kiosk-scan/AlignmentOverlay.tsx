import type { TrackingStatus } from "./scanProtocol.ts";

export interface AlignmentOverlayProps {
  /** The latest tracking status, or `null` before the first frame and after a reset. */
  status: TrackingStatus | null;
  /** Stability lock progress from 0 to 1. */
  progress: number;
}

const FRAME_TONE: Record<"idle" | "steady" | "locked" | "paused", string> = {
  idle: "border-[#2bb3bf]",
  steady: "border-[#2bb3bf]",
  locked: "border-[#45c495]",
  paused: "border-[#e0a43a]",
};

function toneOf(status: TrackingStatus | null): keyof typeof FRAME_TONE {
  switch (status) {
    case "multi_face":
      return "paused";
    case "steadying":
      return "steady";
    case "locked":
    case "cooldown":
      return "locked";
    default:
      return "idle";
  }
}

/**
 * The teal face guide with the stability lock progress under it (FR-004).
 * Turns amber and drops to zero while more than one face is in view, and
 * green once the face locks.
 */
export function AlignmentOverlay({ status, progress }: AlignmentOverlayProps) {
  const tone = toneOf(status);
  const clamped = tone === "paused" ? 0 : Math.max(0, Math.min(1, progress));
  const percent = Math.round(clamped * 100);
  return (
    <div className="grid justify-items-center gap-4">
      <div
        role="img"
        aria-label="Face guide"
        data-status={status ?? "idle"}
        className={`aspect-[3/4] w-[min(300px,56vw)] rounded-[32px] border-2 shadow-[0_0_0_100vmax_rgb(7_8_10/0.38)] transition-colors duration-200 ${FRAME_TONE[tone]}`}
      />
      <div
        role="progressbar"
        aria-label="Hold still to scan"
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={percent}
        className="relative h-1.5 w-[min(220px,44vw)] overflow-hidden rounded-full bg-white/14"
      >
        <div
          className={`h-full rounded-full transition-[width] duration-150 ${tone === "locked" ? "bg-[#45c495]" : "bg-[#2bb3bf]"}`}
          style={{ width: `${percent}%` }}
        />
      </div>
    </div>
  );
}
