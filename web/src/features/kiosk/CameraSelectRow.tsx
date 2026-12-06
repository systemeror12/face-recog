import { useId } from "react";

import type { CameraController } from "./useCamera.ts";

/** The launcher's camera picker, listing `enumerateDevices` video inputs (FR-001). */
export function CameraSelectRow({ camera }: { camera: CameraController }) {
  const selectId = useId();
  const value = camera.devices.some((device) => device.deviceId === camera.deviceId)
    ? (camera.deviceId ?? "")
    : "";

  return (
    <section>
      <h2 className="mb-2.5 text-[15px] font-semibold">Camera</h2>
      <div className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-line bg-surface px-4 py-3 shadow-xs">
        <div>
          <label htmlFor={selectId} className="block text-[13.5px] font-medium">
            Camera
          </label>
          <p className="text-[12.5px] text-muted">Pick the camera that faces the entrance.</p>
        </div>
        <select
          id={selectId}
          value={value}
          onChange={(event) => camera.select(event.target.value || null)}
          className="h-[34px] w-full max-w-[240px] rounded-lg border border-line-strong bg-surface px-2 text-sm text-ink shadow-xs"
        >
          <option value="">Default camera</option>
          {camera.devices.map((device) => (
            <option key={device.deviceId} value={device.deviceId}>
              {device.label}
            </option>
          ))}
        </select>
      </div>
    </section>
  );
}
