import { CameraOff } from "lucide-react";
import { useId, useState } from "react";

import { KIOSK_BUTTON_PRIMARY, KIOSK_GLASS } from "./kioskStyles.ts";
import type { CameraDevice, CameraErrorKind } from "./useCamera.ts";

const COPY: Record<CameraErrorKind, { title: string; detail: string }> = {
  denied: {
    title: "The browser blocked the camera",
    detail: "Allow camera access for this site, pick a camera, and try again.",
  },
  disconnected: {
    title: "The camera stopped",
    detail: "It was unplugged or turned off. Pick a camera and try again.",
  },
  not_found: {
    title: "No camera found",
    detail: "Plug in a camera or pick another one, then try again.",
  },
  in_use: {
    title: "The camera is busy",
    detail: "Another app may be using it. Close that app or pick another camera, then try again.",
  },
  unsupported: {
    title: "This browser can't use a camera",
    detail: "Open FaceRecog over HTTPS in a current browser.",
  },
  unknown: {
    title: "The camera didn't start",
    detail: "Pick a camera and try again.",
  },
};

export interface CameraErrorOverlayProps {
  error: CameraErrorKind;
  devices: CameraDevice[];
  /** The camera that failed, preselected in the picker. */
  deviceId: string | null;
  /** Starts the picked camera (`null` for the browser default). */
  onRetry(deviceId: string | null): void;
  /** `station` covers the fullscreen `Kiosk`; `inline` sits in the launcher's readiness panel. */
  variant?: "station" | "inline";
}

const STYLES = {
  station: {
    frame: "absolute inset-0 z-30 grid place-items-center bg-[#07080a]/60 p-4",
    panel: `w-full max-w-[400px] rounded-lg p-[22px] text-[#f2f4f7] ${KIOSK_GLASS}`,
    detail: "text-[#bfc5ce]",
    select: "border-white/18 bg-white/6 text-[#f2f4f7] [&>option]:text-[#15181e]",
    button: KIOSK_BUTTON_PRIMARY,
  },
  inline: {
    frame: "grid aspect-[4/3] place-items-center bg-blocked-soft p-4",
    panel: "w-full max-w-[320px] text-ink",
    detail: "text-muted",
    select: "border-line-strong bg-surface text-ink",
    button:
      "h-8 rounded-lg border border-line-strong bg-surface px-3 text-[13.5px] font-medium text-ink shadow-xs hover:bg-subtle",
  },
} as const;

/**
 * Explicit camera recovery (FR-001): says what went wrong, lets the
 * `Operator` pick another camera from `enumerateDevices`, and retries
 * `getUserMedia`. Shown instead of a frozen or blank preview.
 */
export function CameraErrorOverlay({
  error,
  devices,
  deviceId,
  onRetry,
  variant = "station",
}: CameraErrorOverlayProps) {
  const headingId = useId();
  const selectId = useId();
  const [choice, setChoice] = useState(deviceId ?? "");
  const copy = COPY[error];
  const style = STYLES[variant];
  const station = variant === "station";
  const known = devices.some((device) => device.deviceId === choice);

  return (
    <div
      className={style.frame}
      role={station ? "alertdialog" : "alert"}
      aria-modal={station ? true : undefined}
      aria-labelledby={headingId}
    >
      <div className={style.panel}>
        <CameraOff aria-hidden="true" className="mb-2 size-5 opacity-80" strokeWidth={1.75} />
        <h2 id={headingId} className={station ? "text-lg font-semibold" : "text-sm font-semibold"}>
          {copy.title}
        </h2>
        <p className={`mt-1.5 text-sm ${style.detail}`}>
          {copy.detail}
          {station && " Scanning is paused."}
        </p>
        {error !== "unsupported" && (
          <div className="mt-3.5 flex flex-wrap items-center gap-2">
            <label htmlFor={selectId} className="sr-only">
              Camera
            </label>
            <select
              id={selectId}
              value={known ? choice : ""}
              onChange={(event) => setChoice(event.target.value)}
              className={`h-9 min-w-0 flex-1 rounded-lg border px-2 text-sm ${style.select}`}
            >
              <option value="">Default camera</option>
              {devices.map((device) => (
                <option key={device.deviceId} value={device.deviceId}>
                  {device.label}
                </option>
              ))}
            </select>
            <button
              type="button"
              autoFocus={station}
              className={`cursor-pointer ${style.button}`}
              onClick={() => onRetry(known ? choice : null)}
            >
              {station ? "Try the camera again" : "Try again"}
            </button>
          </div>
        )}
      </div>
    </div>
  );
}
