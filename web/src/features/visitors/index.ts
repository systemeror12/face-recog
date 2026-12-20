/**
 * Walk-in `Visitor` check-in at the `Kiosk` (`T32`, FR-012, FR-006, FR-010,
 * NFR-002). `KioskStationPage` renders `VisitorDrawer` inside
 * `GuardActionDrawer`, with `onlineVisitors` or the offline source from
 * `features/offline`.
 *
 * Seams for opt-in biometrics (`T33`, FR-011):
 *
 * - `VisitorDrawer` owns the steps, the typed values, and the one `submit`.
 *   Its `handleChecked` gets a complete `VisitorEntry`. Show the consent and
 *   photo steps there, then call `submit` with a richer entry.
 * - `VisitorSource.submit` picks the endpoint for an entry.
 * - `VisitorMatch.has_active_biometrics` says whether to ask (FR-4 D4), and
 *   `VisitorEntry` carries the adult/minor check.
 * - The offline source copies named fields only, so nothing new an entry
 *   gains can reach `IndexedDB` (NFR-004).
 */
export type { NewVisitorDetails, VisitDetails, VisitorMatch, VisitorMatches } from "./visitorsApi.ts";
export { VisitorDrawer, type VisitorDrawerProps } from "./VisitorDrawer.tsx";
export {
  onlineVisitors,
  type VisitorEntry,
  type VisitorReceipt,
  type VisitorSource,
} from "./visitorSource.ts";
