import { Lock, ScanFace } from "lucide-react";
import type { ReactNode } from "react";

import { CameraErrorOverlay } from "./CameraErrorOverlay.tsx";
import { CameraPreview } from "./CameraPreview.tsx";
import { readCameraDeviceId } from "./cameraStorage.ts";
import { enterFullscreen, useFullscreenLost } from "./fullscreen.ts";
import { FullscreenLostOverlay } from "./FullscreenLostOverlay.tsx";
import { GuardActionDrawer } from "./GuardActionDrawer.tsx";
import { GuardDock } from "./GuardDock.tsx";
import { useCurrentKiosk } from "./kioskApi.ts";
import { lockLabel, modeLabel } from "./kioskLabels.ts";
import { KioskShell } from "./KioskShell.tsx";
import { KIOSK_BUTTON } from "./kioskStyles.ts";
import { ModeSwitchDialog } from "./ModeSwitchDialog.tsx";
import { ReauthModal } from "./ReauthModal.tsx";
import { ScanStagePlaceholder } from "./ScanStagePlaceholder.tsx";
import { useCamera } from "./useCamera.ts";
import { reauthCopy, useStationControls } from "./useStationControls.ts";

function StationMessage({ children }: { children: ReactNode }) {
  return (
    <main className="grid min-h-dvh place-items-center bg-[#0b0e12] px-4 text-[#dde1e7]">
      <div className="grid justify-items-center gap-3 text-center">
        <ScanFace aria-hidden="true" className="size-10 text-[#2bb3bf]" strokeWidth={1.5} />
        <h1 className="text-xl font-medium">This browser is running as a Kiosk</h1>
        {children}
      </div>
    </main>
  );
}

/**
 * `/kiosk`, the fullscreen station for a `Kiosk` session (FR-001, NFR-002).
 * Wires state into the thin {@link KioskShell}: the camera and its recovery
 * overlay, fullscreen loss, the Guard dock, and re-authenticated controls.
 */
export function KioskStationPage() {
  const current = useCurrentKiosk();
  const kiosk = current.data;
  const camera = useCamera(readCameraDeviceId());
  const controls = useStationControls(kiosk);
  const fullscreen = useFullscreenLost(controls.exitingRef);

  if (!kiosk) {
    return current.isError ? (
      <StationMessage>
        <p role="alert" className="max-w-[48ch] text-sm text-[#9aa1ad]">
          The Kiosk couldn't load. Check the connection and try again.
        </p>
        <button type="button" className={KIOSK_BUTTON} onClick={() => void current.refetch()}>
          Try again
        </button>
      </StationMessage>
    ) : (
      <StationMessage>
        <p role="status" className="text-sm text-[#9aa1ad]">
          Starting the Kiosk…
        </p>
      </StationMessage>
    );
  }

  const unattended = kiosk.lock_mode === "unattended";
  const cameraLabel =
    camera.status === "live"
      ? (camera.devices.find((device) => device.deviceId === camera.deviceId)?.label ?? "Camera")
      : null;

  let overlay: ReactNode = null;
  if (camera.status === "error" && camera.error) {
    overlay = (
      <CameraErrorOverlay
        error={camera.error}
        devices={camera.devices}
        deviceId={camera.deviceId}
        onRetry={camera.select}
      />
    );
  } else if (fullscreen.lost) {
    overlay = (
      <FullscreenLostOverlay
        onReturn={() => void enterFullscreen().then((ok) => ok && fullscreen.clear())}
        onExit={controls.requestExit}
      />
    );
  }

  return (
    <>
      <KioskShell
        kioskName={kiosk.name}
        status={
          <span className="inline-flex items-center gap-1.5">
            {unattended && <Lock aria-hidden="true" className="size-3.5" strokeWidth={2} />}
            {modeLabel(kiosk.mode)} mode, {lockLabel(kiosk.lock_mode).toLowerCase()}
          </span>
        }
        headerActions={
          <>
            <button type="button" className={KIOSK_BUTTON} onClick={controls.requestModeChange}>
              Change mode
            </button>
            <button type="button" className={KIOSK_BUTTON} onClick={controls.requestExit}>
              <Lock aria-hidden="true" className="size-4" strokeWidth={1.75} />
              Exit Kiosk
            </button>
          </>
        }
        feed={
          camera.status === "live" && camera.stream ? (
            <CameraPreview stream={camera.stream} label="Camera feed" className="size-full opacity-45" />
          ) : null
        }
        stage={<ScanStagePlaceholder cameraLabel={cameraLabel} />}
        dock={<GuardDock lockMode={kiosk.lock_mode} onAction={controls.requestAction} />}
        footnote={
          unattended
            ? "Unattended. Each Guard action asks for a password or PIN."
            : "Attended. Guard actions open right away."
        }
        drawer={
          controls.openAction && (
            <GuardActionDrawer action={controls.openAction} onClose={controls.closeAction} />
          )
        }
        overlay={overlay}
      />
      {controls.picking && (
        <ModeSwitchDialog
          kiosk={kiosk}
          onContinue={controls.continueModeChange}
          onCancel={controls.cancelModeChange}
        />
      )}
      {controls.intent && (
        <ReauthModal
          {...reauthCopy(controls.intent)}
          onSubmit={controls.submitReauth}
          onCancel={controls.cancelReauth}
        />
      )}
    </>
  );
}
