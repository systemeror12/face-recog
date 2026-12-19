import { useEffect } from "react";

import { formatClockTime } from "../../lib/time.ts";
import { KIOSK_BUTTON } from "../kiosk/kioskStyles.ts";
import type { ManualReceipt } from "./manualCheckInSource.ts";
import { Notice } from "./Notice.tsx";

/** How long the confirmation stays, as long as a face scan's card. */
export const RECEIPT_HOLD_MS = 4_000;
/** Longer when there is a Guard notice to read. */
export const RECEIPT_NOTICE_HOLD_MS = 8_000;

export interface ReceiptNoticeProps {
  receipt: ManualReceipt;
  /** Must keep its identity between renders, or the timer starts over. */
  onClose(): void;
}

/**
 * The saved entry, with any Guard notice (FR-009). It closes the drawer on
 * its own, so scanning resumes, the Undo rail shows, and an `Unattended`
 * `Kiosk` drops the secret (FR-006, NFR-002).
 */
export function ReceiptNotice({ receipt, onClose }: ReceiptNoticeProps) {
  const confirmation = receipt.kind === "recorded" ? receipt.confirmation : null;
  const notice = confirmation?.guard_notice ?? null;

  useEffect(() => {
    const timer = window.setTimeout(onClose, notice ? RECEIPT_NOTICE_HOLD_MS : RECEIPT_HOLD_MS);
    return () => window.clearTimeout(timer);
  }, [notice, onClose]);

  return (
    <div className="grid gap-4">
      <Notice tone="ok" role="status">
        {receipt.kind === "recorded" ? (
          <>
            <p className="text-lg font-semibold">{receipt.confirmation.full_name}</p>
            <p>
              {receipt.confirmation.outcome === "checked_in" ? "Checked in" : "Checked out"} at{" "}
              <time dateTime={receipt.confirmation.recorded_at} className="tabular-nums">
                {formatClockTime(receipt.confirmation.recorded_at)}
              </time>
            </p>
          </>
        ) : (
          <>
            <p className="text-lg font-semibold tabular-nums">{receipt.identifier}</p>
            <p>Saved on this Kiosk. It is sent when the connection is back.</p>
          </>
        )}
      </Notice>
      {notice && (
        <Notice tone="warning" role="note">
          <p>{notice.message}</p>
        </Notice>
      )}
      <button type="button" autoFocus className={`${KIOSK_BUTTON} justify-self-end`} onClick={onClose}>
        Done
      </button>
    </div>
  );
}
