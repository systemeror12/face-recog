import { useId } from "react";

import { Button } from "../../components/Button.tsx";
import type { LiveSession } from "../../lib/kiosks.ts";
import { formatClockTime } from "../../lib/time.ts";
import { ModalFrame } from "./ModalFrame.tsx";

export interface TakeoverDialogProps {
  kioskName: string;
  /** The session that the takeover ends, from the `Kiosk` list or the 409 body. */
  session: LiveSession;
  busy: boolean;
  onConfirm(): void;
  onCancel(): void;
}

/** Confirms ending another device's live session on this `Kiosk` (FR-001, FR-1 D4). */
export function TakeoverDialog({ kioskName, session, busy, onConfirm, onCancel }: TakeoverDialogProps) {
  const headingId = useId();
  const descriptionId = useId();
  const since = formatClockTime(session.activated_at);
  const until = formatClockTime(session.expires_at);

  return (
    <ModalFrame labelledBy={headingId} describedBy={descriptionId} onDismiss={busy ? undefined : onCancel}>
      <h2 id={headingId} className="text-[17px] font-semibold tracking-tight">
        Take over {kioskName}?
      </h2>
      <p id={descriptionId} className="mt-1 text-[13.5px] text-muted">
        {session.operator.display_name} started it
        {since ? ` at ${since}` : ""}
        {until ? `, and it stays signed in until ${until}` : ""}. Taking over signs that screen out
        right away.
      </p>
      <div className="mt-5 flex flex-col-reverse gap-2 sm:flex-row sm:justify-end">
        <Button variant="ghost" size="lg" autoFocus onClick={onCancel} disabled={busy}>
          Leave it running
        </Button>
        <button
          type="button"
          className="inline-flex h-10 cursor-pointer items-center justify-center gap-2 rounded-lg border border-blocked bg-blocked px-4 text-sm font-medium leading-none whitespace-nowrap text-white shadow-xs transition-colors hover:opacity-90 active:scale-[.98] disabled:cursor-not-allowed disabled:opacity-50 disabled:active:scale-100"
          onClick={onConfirm}
          disabled={busy}
        >
          {busy ? "Taking over…" : "Take over"}
        </button>
      </div>
    </ModalFrame>
  );
}
