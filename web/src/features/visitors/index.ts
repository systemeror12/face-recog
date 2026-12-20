/**
 * Walk-in `Visitor` check-in at the `Kiosk` (`T32`, `T33`, FR-011, FR-012,
 * FR-006, FR-010, NFR-002). `KioskStationPage` renders `VisitorDrawer` inside
 * `GuardActionDrawer`, with `onlineVisitors` or the offline source from
 * `features/offline`, and passes the camera stream it already has open.
 *
 * - `VisitorDrawer` owns the steps, the typed values, the opt-in draft, and
 *   the one `submit`.
 * - `VisitorConsentStep` and `VisitorPhotoCapture` are the opt-in, shown only
 *   online and while `VisitorMatch.has_active_biometrics` is `false` (FR-4 D4).
 * - The offline source copies named fields only, so no consent or photo can
 *   reach `IndexedDB` (NFR-004).
 */
export type { NewVisitorDetails, VisitDetails, VisitorMatch, VisitorMatches } from "./visitorsApi.ts";
export { VisitorDrawer, type VisitorDrawerProps } from "./VisitorDrawer.tsx";
export {
  onlineVisitors,
  type VisitorEntry,
  type VisitorReceipt,
  type VisitorSource,
} from "./visitorSource.ts";
