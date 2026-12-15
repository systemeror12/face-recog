/**
 * Offline Sync Exceptions (`T31`, FR-008, FR-010, NFR-002, NFR-003, NFR-005).
 *
 * - `SyncExceptionsPanel`: campus-wide, for the `Admin` pages in
 *   `features/live-dashboard`.
 * - `GuardSyncExceptions`: the same panel for the active `Kiosk`, in the Guard
 *   drawer of `KioskStationPage`.
 */
export { GuardSyncExceptions, type GuardSyncExceptionsProps } from "./GuardSyncExceptions.tsx";
export { SyncExceptionsPanel, type SyncExceptionsPanelProps } from "./SyncExceptionsPanel.tsx";
export { usePendingExceptionCount, useRefreshSyncExceptions } from "./syncExceptionsApi.ts";
