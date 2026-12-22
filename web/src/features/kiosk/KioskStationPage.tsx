import { Lock, ScanFace } from "lucide-react";
import { type ReactNode, useMemo, useState } from "react";

import { useAuth } from "../auth/index.ts";
import {
  BiometricScanView,
  RecentUndoRail,
  ScanUndoDialogs,
  useScanUndo,
} from "../kiosk-scan/index.ts";
import { ManualCheckInDrawer, onlineManualCheckIn } from "../manual-checkin/index.ts";
import { Notice } from "../manual-checkin/Notice.tsx";
import {
  createOfflineVisitorSource,
  OfflineBanner,
  OfflineManualCheckIn,
  useOfflineSync,
  withConnectionCheck,
  withVisitorConnectionCheck,
} from "../offline/index.ts";
import {
  GuardSyncExceptions,
  usePendingExceptionCount,
  useRefreshSyncExceptions,
} from "../sync-exceptions/index.ts";
import { onlineVisitors, VisitorDrawer } from "../visitors/index.ts";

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
import { useCamera } from "./useCamera.ts";
import type { GuardAction } from "./kioskApi.ts";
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
 * overlay, fullscreen loss, the Guard dock, re-authenticated controls, and
 * the biometric scanning stage with its Undo rail (`T28`, FR-004, FR-006),
 * the `Manual Check-In` drawer (`T29`, FR-009), offline mode with its queue
 * and replay (`T30`, FR-010), Offline Sync Exceptions (`T31`, FR-010), and the
 * Walk-in `Visitor` drawer (`T32`, FR-012).
 */
export function KioskStationPage() {
  const current = useCurrentKiosk();
  const kiosk = current.data;
  const camera = useCamera(readCameraDeviceId());
  const { can } = useAuth();
  const refreshExceptions = useRefreshSyncExceptions();
  const offline = useOfflineSync({
    kioskId: kiosk?.id,
    onExceptionsParked: () => void refreshExceptions(),
  });
  const pendingExceptions = usePendingExceptionCount(
    kiosk?.id,
    !offline.offline && can("kiosk.manual_check_in"),
  );
  const { checkConnection, enqueue } = offline;
  const controls = useStationControls(kiosk, offline);
  const fullscreen = useFullscreenLost(controls.exitingRef);
  const undo = useScanUndo(kiosk?.lock_mode);
  const [video, setVideo] = useState<HTMLVideoElement | null>(null);
  const onlineSource = useMemo(
    () => withConnectionCheck(onlineManualCheckIn, checkConnection),
    [checkConnection],
  );
  const visitorSource =
    kiosk && controls.drawerOffline
      ? createOfflineVisitorSource({ kioskId: kiosk.id, mode: kiosk.mode, enqueue })
      : withVisitorConnectionCheck(onlineVisitors, checkConnection);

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

  // Scanning pauses whenever something covers the stage, and without a network.
  // After a dropped socket it stays on, so the socket keeps reconnecting.
  const scanPaused =
    offline.browserOffline ||
    overlay !== null ||
    controls.picking ||
    controls.intent !== null ||
    controls.openAction !== null ||
    undo.step !== null;
  const handleAction = (action: GuardAction) =>
    action === "undo" ? undo.startLatest() : controls.requestAction(action);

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
            <CameraPreview
              stream={camera.stream}
              label="Camera feed"
              className="size-full opacity-45"
              onVideoElement={setVideo}
            />
          ) : null
        }
        stage={
          <>
            <OfflineBanner {...offline} />
            <BiometricScanView
              video={camera.status === "live" ? video : null}
              cameraLabel={cameraLabel}
              paused={scanPaused}
              onRecorded={undo.add}
              onConnectionChange={offline.reportConnection}
              rail={
                <RecentUndoRail
                  items={undo.items}
                  lockMode={kiosk.lock_mode}
                  onUndo={undo.start}
                  banner={undo.banner}
                />
              }
            />
          </>
        }
        dock={
          <GuardDock
            lockMode={kiosk.lock_mode}
            onAction={handleAction}
            pendingExceptions={pendingExceptions}
          />
        }
        footnote={
          unattended && offline.offline
            ? "Unattended and offline. Manual Check-In and Walk-in Visitor open without a password or PIN."
            : unattended
              ? "Unattended. Each Guard action asks for a password or PIN."
              : "Attended. Guard actions open right away."
        }
        drawer={
          controls.openAction && (
            <GuardActionDrawer
              key={controls.openAction}
              action={controls.openAction}
              onClose={controls.closeAction}
            >
              {controls.openAction === "sync_exceptions" ? (
                <GuardSyncExceptions
                  kioskId={kiosk.id}
                  credential={controls.actionCredential}
                  offline={offline.offline}
                  checkConnection={checkConnection}
                />
              ) : controls.openAction === "visitor_register" ? (
                controls.drawerOffline && !can("kiosk.visitor_register") ? (
                  // The replay refuses the whole batch when it holds a walk-in
                  // this Operator may not send, so don't queue one.
                  <Notice tone="blocked" role="alert">
                    <p>This Operator can&apos;t register Visitors. Ask an Admin to allow it.</p>
                  </Notice>
                ) : (
                  // No key: the typed details stay when the connection drops or returns.
                  <VisitorDrawer
                    credential={controls.actionCredential}
                    source={visitorSource}
                    cameraStream={camera.status === "live" ? camera.stream : null}
                    onRecorded={undo.add}
                    onQueued={controls.markQueued}
                    onClose={controls.closeAction}
                  />
                )
              ) : controls.openAction !== "manual_check_in" ? null : controls.drawerOffline ? (
                <OfflineManualCheckIn
                  key="offline"
                  kiosk={kiosk}
                  enqueue={enqueue}
                  onQueued={controls.markQueued}
                  onClose={controls.closeAction}
                />
              ) : (
                <ManualCheckInDrawer
                  key="online"
                  mode={kiosk.mode}
                  credential={controls.actionCredential}
                  onRecorded={undo.add}
                  onRegisterVisitor={() => controls.switchAction("visitor_register")}
                  onClose={controls.closeAction}
                  source={onlineSource}
                />
              )}
            </GuardActionDrawer>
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
      <ScanUndoDialogs undo={undo} unattended={unattended} />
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
