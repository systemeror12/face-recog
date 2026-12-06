/**
 * `Kiosk` launcher and fullscreen station (FR-001, NFR-002).
 *
 * The routes in `src/routes.tsx` and their guards stay fixed:
 *
 * - `KioskLauncherPage`: `/kiosks/:kioskId` inside the dashboard shell,
 *   needs `kiosk.activate`. After activation it calls `useAuth().refresh()`
 *   so the new `Kiosk` session routes to `/kiosk`.
 * - `KioskStationPage`: `/kiosk`, fullscreen, only for `Kiosk` sessions.
 *   After a re-authenticated exit it calls `useAuth().endSession("signed_out")`.
 *
 * Later station features plug into `KioskShell` slots: the scanning view
 * (`T28`) replaces the `stage`, and Undo, `Manual Check-In` (`T29`), and
 * Walk-in `Visitor` (`T32`) render inside `GuardActionDrawer`.
 */
export { CameraErrorOverlay, type CameraErrorOverlayProps } from "./CameraErrorOverlay.tsx";
export { GuardActionDrawer, type GuardActionDrawerProps } from "./GuardActionDrawer.tsx";
export type { RailAction, ReauthCredential } from "./kioskApi.ts";
export { KioskLauncherPage } from "./KioskLauncherPage.tsx";
export { KioskShell, type KioskShellProps } from "./KioskShell.tsx";
export { KioskStationPage } from "./KioskStationPage.tsx";
export { ReauthModal, type ReauthModalProps } from "./ReauthModal.tsx";
export { type CameraController, type CameraErrorKind, useCamera } from "./useCamera.ts";
