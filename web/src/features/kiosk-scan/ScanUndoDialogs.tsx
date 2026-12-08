import { ReauthModal } from "../kiosk/ReauthModal.tsx";
import { UndoReasonPicker } from "./UndoReasonPicker.tsx";
import type { ScanUndo } from "./useScanUndo.ts";

export interface ScanUndoDialogsProps {
  undo: ScanUndo;
  /** `true` on an `Unattended` `Kiosk`. */
  unattended: boolean;
}

/**
 * The open Undo step: the reason picker, then on an `Unattended` `Kiosk`
 * the shared `ReauthModal` (NFR-002) before the Undo is sent.
 */
export function ScanUndoDialogs({ undo, unattended }: ScanUndoDialogsProps) {
  const { step } = undo;
  if (!step) {
    return null;
  }
  if (step.kind === "reason") {
    return (
      <UndoReasonPicker
        key={step.item.token}
        item={step.item}
        needsReauth={unattended}
        onChoose={undo.chooseReason}
        onCancel={undo.cancel}
      />
    );
  }
  return (
    <ReauthModal
      key={step.item.token}
      title="Undo scan"
      description="This Kiosk is Unattended, so Undo needs an Operator. Confirm it is you."
      confirmLabel="Undo scan"
      onSubmit={undo.submitReauth}
      onCancel={undo.cancel}
    />
  );
}
