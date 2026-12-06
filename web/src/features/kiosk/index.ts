/**
 * `Kiosk` page entry points wired into `src/routes.tsx`. The routes and their
 * guards stay fixed. Replace the page components behind these exports without
 * changing the export names.
 *
 * - `KioskLauncherPage`: `/kiosks/:kioskId` inside the dashboard shell,
 *   needs `kiosk.activate`. After activation, call `useAuth().refresh()` so
 *   the new `Kiosk` session routes to `/kiosk`.
 * - `KioskStationPage`: `/kiosk`, fullscreen, only for `Kiosk` sessions.
 *   After fullscreen exit, call `useAuth().endSession("signed_out")`.
 */
export { KioskLauncherPage } from "./KioskLauncherPage.tsx";
export { KioskStationPage } from "./KioskStationPage.tsx";
