/**
 * Online `Manual Check-In` at the `Kiosk` (`T29`, FR-009, FR-006, NFR-002,
 * NFR-003). `KioskStationPage` renders `ManualCheckInDrawer` inside
 * `GuardActionDrawer`. Offline `Kiosk` mode (`T30`) passes its own
 * `ManualCheckInSource` as the drawer's `source`.
 */
export { ManualCheckInDrawer, type ManualCheckInDrawerProps } from "./ManualCheckInDrawer.tsx";
export type { ManualReason, ManualReasonCode } from "./manualCheckInApi.ts";
export {
  type ManualCheckInSource,
  type ManualEntry,
  type ManualReceipt,
  type ManualSubject,
  onlineManualCheckIn,
  type SearchResult,
} from "./manualCheckInSource.ts";
