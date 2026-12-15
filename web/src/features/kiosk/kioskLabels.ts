import type { KioskMode, LockMode } from "../../lib/kiosks.ts";
import type { GuardAction } from "./kioskApi.ts";

export interface Choice<T extends string> {
  value: T;
  label: string;
  help: string;
}

/** What a scan does at this entrance. */
export const MODE_CHOICES: readonly Choice<KioskMode>[] = [
  { value: "auto", label: "Auto", help: "Opens a session, or closes the open one." },
  { value: "check_in", label: "Check-In", help: "Entry only. Opens a new session." },
  { value: "check_out", label: "Check-Out", help: "Exit only. Closes an open session." },
];

/** Whether Guard rail actions ask for a password or PIN (NFR-002). */
export const LOCK_CHOICES: readonly Choice<LockMode>[] = [
  {
    value: "attended",
    label: "Attended",
    help: "A Guard stands at the Kiosk. Undo, Manual Check-In, and Visitor registration open right away.",
  },
  {
    value: "unattended",
    label: "Unattended",
    help: "No Guard nearby. Every Guard action asks for a password or PIN first.",
  },
];

export function modeLabel(mode: KioskMode): string {
  return MODE_CHOICES.find((choice) => choice.value === mode)?.label ?? mode;
}

export function lockLabel(lockMode: LockMode): string {
  return LOCK_CHOICES.find((choice) => choice.value === lockMode)?.label ?? lockMode;
}

export const GUARD_ACTION_LABELS: Record<GuardAction, string> = {
  undo: "Undo last scan",
  manual_check_in: "Manual Check-In",
  visitor_register: "Walk-in Visitor",
  sync_exceptions: "Sync Exceptions",
};
