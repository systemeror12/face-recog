import { IdCard, Lock, TriangleAlert, Undo2, UserPlus, type LucideIcon } from "lucide-react";

import type { LockMode } from "../../lib/kiosks.ts";
import type { GuardAction } from "./kioskApi.ts";
import { GUARD_ACTION_LABELS } from "./kioskLabels.ts";
import { KIOSK_BUTTON, KIOSK_GLASS } from "./kioskStyles.ts";

const ACTIONS: ReadonlyArray<{ action: GuardAction; icon: LucideIcon }> = [
  { action: "undo", icon: Undo2 },
  { action: "manual_check_in", icon: IdCard },
  { action: "visitor_register", icon: UserPlus },
  { action: "sync_exceptions", icon: TriangleAlert },
];

export interface GuardDockProps {
  lockMode: LockMode;
  onAction(action: GuardAction): void;
  disabled?: boolean;
  /** Pending Offline Sync Exceptions of this `Kiosk`. */
  pendingExceptions?: number;
}

/**
 * The Guard toolbar at the bottom of the station (NFR-002). On an
 * `Unattended` `Kiosk` each action shows a lock: it needs a password or PIN.
 */
export function GuardDock({ lockMode, onAction, disabled = false, pendingExceptions = 0 }: GuardDockProps) {
  const locked = lockMode === "unattended";
  return (
    <nav
      aria-label="Guard actions"
      className={`flex w-full flex-wrap justify-center gap-1 rounded-md p-1.5 sm:w-auto ${KIOSK_GLASS}`}
    >
      {ACTIONS.map(({ action, icon: Icon }) => (
        <button
          key={action}
          type="button"
          disabled={disabled}
          onClick={() => onAction(action)}
          className={`${KIOSK_BUTTON} h-11 flex-[1_1_45%] justify-center border-transparent bg-transparent px-2 text-[13px] sm:flex-none sm:px-3.5 sm:text-sm`}
        >
          <Icon aria-hidden="true" className="size-4" strokeWidth={1.75} />
          {GUARD_ACTION_LABELS[action]}
          {action === "sync_exceptions" && pendingExceptions > 0 && (
            <>
              <span
                aria-hidden="true"
                className="inline-grid h-5 min-w-5 place-items-center rounded-full bg-[#a35b00] px-1.5 text-xs font-semibold text-white tabular-nums"
              >
                {pendingExceptions}
              </span>
              <span className="sr-only">, {pendingExceptions} pending</span>
            </>
          )}
          {locked && (
            <>
              <Lock aria-hidden="true" className="size-3.5 opacity-70" strokeWidth={2} />
              <span className="sr-only">, needs password or PIN</span>
            </>
          )}
        </button>
      ))}
    </nav>
  );
}
