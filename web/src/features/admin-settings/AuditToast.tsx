import { Check, X } from "lucide-react";
import { useEffect } from "react";

const VISIBLE_MS = 6000;

export interface AuditToastProps {
  message: string;
  onDismiss: () => void;
}

/** Confirms a saved change and that the `Audit Log` recorded it (NFR-005). */
export function AuditToast({ message, onDismiss }: AuditToastProps) {
  useEffect(() => {
    const timer = window.setTimeout(onDismiss, VISIBLE_MS);
    return () => window.clearTimeout(timer);
  }, [message, onDismiss]);

  return (
    <div
      role="status"
      className="fixed right-4 bottom-4 left-4 z-40 flex items-start gap-2.5 rounded-xl border border-line bg-surface px-3.5 py-3 text-[13.5px] shadow-lg sm:left-auto sm:max-w-[400px]"
    >
      <Check aria-hidden="true" className="mt-0.5 size-4 flex-none text-running" strokeWidth={2} />
      <div className="min-w-0 flex-1">
        <p>{message}</p>
        <p className="mt-0.5 text-[12.5px] text-muted">Recorded in the Audit Log.</p>
      </div>
      <button
        type="button"
        onClick={onDismiss}
        aria-label="Dismiss"
        className="grid size-6 flex-none cursor-pointer place-items-center rounded-md text-muted hover:bg-subtle hover:text-ink"
      >
        <X aria-hidden="true" className="size-3.5" strokeWidth={2} />
      </button>
    </div>
  );
}
