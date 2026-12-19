import { X } from "lucide-react";
import { type ReactNode, useId } from "react";

import type { GuardAction } from "./kioskApi.ts";
import { GUARD_ACTION_LABELS } from "./kioskLabels.ts";
import { KIOSK_BUTTON } from "./kioskStyles.ts";

export interface GuardActionDrawerProps {
  action: GuardAction;
  onClose(): void;
  /**
   * The action's own panel. `Manual Check-In` (`T29`), Offline Sync
   * Exceptions (`T31`), and Walk-in `Visitor` (`T32`) pass theirs here.
   * Without one, a placeholder shows.
   */
  children?: ReactNode;
}

/**
 * Side drawer (bottom sheet on phones) that a Guard action opens on the
 * station, after re-authentication when the `Kiosk` is `Unattended`.
 */
export function GuardActionDrawer({ action, onClose, children }: GuardActionDrawerProps) {
  const headingId = useId();
  const label = GUARD_ACTION_LABELS[action];
  return (
    <div className="absolute inset-0 z-20 flex items-end justify-end bg-[#07080a]/40 sm:items-stretch">
      <aside
        role="dialog"
        aria-labelledby={headingId}
        className="flex max-h-[85dvh] w-full flex-col gap-4 rounded-t-xl border border-white/12 bg-[#16191e] p-5 sm:max-h-none sm:max-w-[420px] sm:rounded-none sm:rounded-l-lg"
      >
        <div className="flex items-center gap-3">
          <h2 id={headingId} className="text-lg font-semibold">
            {label}
          </h2>
          <button
            type="button"
            autoFocus
            onClick={onClose}
            className={`${KIOSK_BUTTON} ml-auto size-10 justify-center px-0`}
          >
            <X aria-hidden="true" className="size-4" />
            <span className="sr-only">Close {label}</span>
          </button>
        </div>
        {children ?? (
          <p className="text-sm text-[#bfc5ce]">{label} arrives in an upcoming release.</p>
        )}
      </aside>
    </div>
  );
}
