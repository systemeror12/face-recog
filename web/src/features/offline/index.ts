/**
 * Offline `Kiosk` mode (`T30`, FR-010, NFR-004). `KioskStationPage` calls
 * `useOfflineSync`, shows `OfflineBanner` above the scanning stage, and puts
 * `OfflineManualCheckIn` in the `Manual Check-In` drawer while offline. The
 * Walk-in `Visitor` drawer (`T32`) gets `createOfflineVisitorSource` instead.
 *
 * Offline Sync Exceptions (`T31`) use `useOfflineSync().parkedCount`,
 * `.lastReplaySummary`, and its `onExceptionsParked` option.
 */
export { OfflineBanner, type OfflineBannerProps } from "./OfflineBanner.tsx";
export { OfflineManualCheckIn, type OfflineManualCheckInProps } from "./OfflineManualCheckIn.tsx";
export { mayBeUnreachable, withConnectionCheck } from "./offlineManualSource.ts";
export { createOfflineVisitorSource, withVisitorConnectionCheck } from "./offlineVisitorSource.ts";
export type { NewQueuedEntry, OfflineQueue, QueuedEntry } from "./offlineQueue.ts";
export type { ReplaySummary, UnrecordedEntry } from "./offlineReplayApi.ts";
export {
  type OfflineSync,
  type OfflineSyncOptions,
  type ReplayPhase,
  useOfflineSync,
} from "./useOfflineSync.ts";
