import { useId } from "react";

import { KIOSK_BUTTON, KIOSK_BUTTON_PRIMARY, KIOSK_GLASS } from "./kioskStyles.ts";

export interface FullscreenLostOverlayProps {
  onReturn(): void;
  onExit(): void;
}

/** Shown when the browser leaves fullscreen while the `Kiosk` runs (NFR-002). */
export function FullscreenLostOverlay({ onReturn, onExit }: FullscreenLostOverlayProps) {
  const headingId = useId();
  return (
    <div
      role="alertdialog"
      aria-modal="true"
      aria-labelledby={headingId}
      className="absolute inset-0 z-30 grid place-items-center bg-[#07080a]/55 p-4"
    >
      <div className={`w-full max-w-[400px] rounded-lg p-[22px] ${KIOSK_GLASS}`}>
        <h2 id={headingId} className="text-lg font-semibold">
          Fullscreen was closed
        </h2>
        <p className="mt-1.5 text-sm text-[#bfc5ce]">
          Scanning is paused. Go back to fullscreen, or exit the Kiosk with your password or PIN.
        </p>
        <div className="mt-[18px] flex flex-wrap gap-2">
          <button type="button" autoFocus className={KIOSK_BUTTON_PRIMARY} onClick={onReturn}>
            Back to fullscreen
          </button>
          <button type="button" className={KIOSK_BUTTON} onClick={onExit}>
            Exit Kiosk
          </button>
        </div>
      </div>
    </div>
  );
}
