import { ChevronRight } from "lucide-react";
import { type FormEvent, type KeyboardEvent, useEffect, useId, useRef, useState } from "react";

import { Button } from "../../components/Button.tsx";
import { isApiError } from "../../lib/api.ts";
import type { ChangeLine } from "./changes.ts";

export interface ReasonDialogProps {
  title: string;
  changes: ChangeLine[];
  confirmLabel: string;
  onCancel: () => void;
  /** Sends the change with the trimmed reason. Rejections show in the dialog. */
  onConfirm: (reason: string) => Promise<void>;
}

const FOCUSABLE = "button:not([disabled]), textarea:not([disabled]), input:not([disabled])";

/**
 * Modal that lists each change as old value -> new value and asks for the
 * reason the `Audit Log` records with it (NFR-005). A blank reason never
 * reaches the server.
 */
export function ReasonDialog({ title, changes, confirmLabel, onCancel, onConfirm }: ReasonDialogProps) {
  const titleId = useId();
  const reasonId = useId();
  const dialogRef = useRef<HTMLDivElement>(null);
  const [reason, setReason] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [pending, setPending] = useState(false);

  useEffect(() => {
    const opener = document.activeElement;
    return () => {
      if (opener instanceof HTMLElement && opener.isConnected) {
        opener.focus();
      }
    };
  }, []);

  async function submit(event: FormEvent) {
    event.preventDefault();
    const trimmed = reason.trim();
    if (trimmed === "") {
      setError("Enter a reason. It goes in the Audit Log with your name and the time.");
      return;
    }
    setPending(true);
    setError(null);
    try {
      await onConfirm(trimmed);
    } catch (caught) {
      setError(isApiError(caught) ? caught.message : "The change could not be saved. Try again.");
      setPending(false);
    }
  }

  function onKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    if (event.key === "Escape" && !pending) {
      event.stopPropagation();
      onCancel();
      return;
    }
    if (event.key !== "Tab" || !dialogRef.current) {
      return;
    }
    const focusable = [...dialogRef.current.querySelectorAll<HTMLElement>(FOCUSABLE)];
    const first = focusable[0];
    const last = focusable[focusable.length - 1];
    if (event.shiftKey && document.activeElement === first) {
      event.preventDefault();
      last?.focus();
    } else if (!event.shiftKey && document.activeElement === last) {
      event.preventDefault();
      first?.focus();
    }
  }

  return (
    <div className="fixed inset-0 z-50 grid place-items-center bg-black/40 p-4">
      <div
        ref={dialogRef}
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        onKeyDown={onKeyDown}
        className="w-full max-w-[480px] rounded-xl border border-line bg-surface shadow-lg"
      >
        <form noValidate onSubmit={submit}>
          <div className="px-5 pt-5 pb-4">
            <h2 id={titleId} className="text-[17px] font-semibold">
              {title}
            </h2>
            <p className="mt-1 text-[13.5px] text-muted">
              Every change needs a reason. It goes in the Audit Log with your name and the time,
              and can't be edited later.
            </p>
            <ul aria-label="Changes" className="mt-3.5 divide-y divide-line rounded-[10px] border border-line">
              {changes.map((change) => (
                <li key={change.label} className="px-3 py-2.5">
                  <p className="mb-0.5 text-[13px] font-medium">{change.label}</p>
                  <p className="flex flex-wrap items-center gap-1.5 text-[13px]">
                    <s className="text-muted">{change.before}</s>
                    <ChevronRight aria-label="to" className="size-3.5 text-faint" strokeWidth={2} />
                    <b className="font-medium">{change.after}</b>
                  </p>
                </li>
              ))}
            </ul>
            <label htmlFor={reasonId} className="mt-4 mb-1.5 block text-[13px] font-medium">
              Reason
            </label>
            <textarea
              id={reasonId}
              autoFocus
              rows={3}
              value={reason}
              onChange={(event) => setReason(event.target.value)}
              aria-invalid={error !== null || undefined}
              placeholder="For example: the lunch exit queue was backing up"
              className="block w-full rounded-lg border border-line-strong bg-surface px-2.5 py-2 text-sm text-ink shadow-xs focus-visible:border-action focus-visible:outline-offset-0"
            />
            {error && (
              <p role="alert" className="mt-2 text-[13px] font-medium text-blocked">
                {error}
              </p>
            )}
          </div>
          <div className="flex justify-end gap-2 border-t border-line px-5 py-3">
            <Button variant="ghost" onClick={onCancel} disabled={pending}>
              Cancel
            </Button>
            <Button type="submit" variant="primary" disabled={pending}>
              {confirmLabel}
            </Button>
          </div>
        </form>
      </div>
    </div>
  );
}
