/**
 * Biometric scanning on the `Kiosk` station (`T28`, FR-004 to FR-007,
 * NFR-003). `KioskStationPage` plugs `BiometricScanView` into the
 * `KioskShell` `stage` slot, passes `RecentUndoRail` as its rail, and
 * renders `ScanUndoDialogs` beside the other station dialogs.
 */
export { AlignmentOverlay, type AlignmentOverlayProps } from "./AlignmentOverlay.tsx";
export { BiometricScanView, type BiometricScanViewProps } from "./BiometricScanView.tsx";
export { ConfirmationCard, type ConfirmationCardProps } from "./ConfirmationCard.tsx";
export { RecentUndoRail, type RecentUndoRailProps } from "./RecentUndoRail.tsx";
export { ScanUndoDialogs, type ScanUndoDialogsProps } from "./ScanUndoDialogs.tsx";
export { UndoReasonPicker, type UndoReasonPickerProps } from "./UndoReasonPicker.tsx";
export type { ScanConfirmation, ServerMessage } from "./scanProtocol.ts";
export { type ScanUndo, useScanUndo } from "./useScanUndo.ts";
export { type ScanStreamState, useScanStream } from "./useScanStream.ts";
