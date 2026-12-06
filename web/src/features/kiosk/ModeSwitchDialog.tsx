import { useId, useState } from "react";

import { Button } from "../../components/Button.tsx";
import type { Kiosk, KioskMode, LockMode } from "../../lib/kiosks.ts";
import { ChoiceGroup } from "./ChoiceGroup.tsx";
import { LOCK_CHOICES, MODE_CHOICES } from "./kioskLabels.ts";
import { ModalFrame } from "./ModalFrame.tsx";

export interface ModeChange {
  mode?: KioskMode;
  lock_mode?: LockMode;
}

export interface ModeSwitchDialogProps {
  kiosk: Kiosk;
  /** Called with only the changed values. Re-authentication comes next. */
  onContinue(change: ModeChange): void;
  onCancel(): void;
}

/** Picks a new mode or Guard presence for the running `Kiosk` (FR-001, NFR-002). */
export function ModeSwitchDialog({ kiosk, onContinue, onCancel }: ModeSwitchDialogProps) {
  const headingId = useId();
  const descriptionId = useId();
  const [mode, setMode] = useState(kiosk.mode);
  const [lockMode, setLockMode] = useState(kiosk.lock_mode);

  const change: ModeChange = {
    ...(mode !== kiosk.mode ? { mode } : {}),
    ...(lockMode !== kiosk.lock_mode ? { lock_mode: lockMode } : {}),
  };
  const changed = Object.keys(change).length > 0;

  return (
    <ModalFrame labelledBy={headingId} describedBy={descriptionId} onDismiss={onCancel}>
      <h2 id={headingId} className="text-[17px] font-semibold tracking-tight">
        Change mode
      </h2>
      <p id={descriptionId} className="mt-1 mb-4 text-[13.5px] text-muted">
        Applies to {kiosk.name} right away. You'll confirm with your password or PIN next.
      </p>
      <div className="grid gap-5">
        <ChoiceGroup
          legend="Mode"
          help="What a scan does at this entrance."
          choices={MODE_CHOICES}
          value={mode}
          onChange={setMode}
        />
        <ChoiceGroup
          legend="Guard presence"
          help="Decides whether Guard actions ask for a password or PIN."
          choices={LOCK_CHOICES}
          value={lockMode}
          onChange={setLockMode}
        />
      </div>
      <div className="mt-5 flex flex-col-reverse gap-2 sm:flex-row sm:justify-end">
        <Button variant="ghost" size="lg" onClick={onCancel}>
          Cancel
        </Button>
        <Button variant="primary" size="lg" disabled={!changed} onClick={() => onContinue(change)}>
          Continue
        </Button>
      </div>
    </ModalFrame>
  );
}
