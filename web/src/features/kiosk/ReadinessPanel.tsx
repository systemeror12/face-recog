import { ArrowLeftRight, Check, Info, Maximize, X, type LucideIcon } from "lucide-react";

import { Button } from "../../components/Button.tsx";
import { CameraErrorOverlay } from "./CameraErrorOverlay.tsx";
import { CameraPreview } from "./CameraPreview.tsx";
import type { CameraController } from "./useCamera.ts";

export type CheckTone = "ok" | "bad" | "mid" | "neutral";

export interface ReadinessCheck {
  label: string;
  value: string;
  tone: CheckTone;
  /** Icon for `mid` checks, for example a swap arrow for a takeover. */
  icon?: LucideIcon;
}

const TONE_STYLES: Record<CheckTone, { className: string; icon: LucideIcon }> = {
  ok: { className: "text-running", icon: Check },
  bad: { className: "text-blocked", icon: X },
  mid: { className: "text-pending", icon: ArrowLeftRight },
  neutral: { className: "text-muted", icon: Info },
};

export interface ReadinessPanelProps {
  camera: CameraController;
  checks: ReadinessCheck[];
  launching: boolean;
  launchDisabled: boolean;
  onLaunch(): void;
}

/** The launcher's right column: camera preview, readiness checks, and Launch (FR-001). */
export function ReadinessPanel({ camera, checks, launching, launchDisabled, onLaunch }: ReadinessPanelProps) {
  const cameraName =
    camera.devices.find((device) => device.deviceId === camera.deviceId)?.label ?? "Camera";

  return (
    <aside
      aria-label="Readiness"
      className="self-start overflow-hidden rounded-xl border border-line bg-surface shadow-xs lg:sticky lg:top-[72px]"
    >
      {camera.status === "live" && camera.stream ? (
        <div className="relative aspect-[4/3] bg-[#0b0e12]">
          <CameraPreview stream={camera.stream} label="Camera preview" className="size-full" />
          <span className="absolute bottom-2 left-2 rounded-full bg-[#16191e]/70 px-2.5 py-1 text-xs font-medium text-[#dde1e7]">
            {cameraName}
          </span>
        </div>
      ) : camera.status === "error" && camera.error ? (
        <CameraErrorOverlay
          variant="inline"
          error={camera.error}
          devices={camera.devices}
          deviceId={camera.deviceId}
          onRetry={camera.select}
        />
      ) : (
        <div role="status" className="grid aspect-[4/3] place-items-center bg-subtle text-[13px] text-muted">
          Starting the camera…
        </div>
      )}

      <ul className="text-[13.5px]">
        {checks.map((check) => {
          const tone = TONE_STYLES[check.tone];
          const Icon = check.icon ?? tone.icon;
          return (
            <li
              key={check.label}
              className="flex items-center gap-2.5 border-t border-line px-3.5 py-2.5"
            >
              <Icon aria-hidden="true" className={`size-4 flex-none ${tone.className}`} strokeWidth={2} />
              <span className="min-w-0 truncate">{check.label}</span>
              <span className="ml-auto text-right text-[12.5px] text-muted">{check.value}</span>
            </li>
          );
        })}
      </ul>

      <div className="border-t border-line p-3.5">
        <Button variant="primary" size="lg" block onClick={onLaunch} disabled={launchDisabled || launching}>
          <Maximize aria-hidden="true" className="size-4" strokeWidth={1.75} />
          {launching ? "Launching…" : "Launch Kiosk"}
        </Button>
        <p className="mt-2 text-[12.5px] text-muted">
          Opens in fullscreen. Leaving it, or changing the mode, needs your password or PIN.
        </p>
      </div>
    </aside>
  );
}
