import { type FormEvent, useId, useState } from "react";

import { Button } from "../../components/Button.tsx";
import { TextField } from "../../components/TextField.tsx";
import { isApiError } from "../../lib/api.ts";
import { formatClockTime } from "../../lib/time.ts";
import { ModalFrame } from "../kiosk/ModalFrame.tsx";
import { UNDO_REASONS, type UndoReasonCode } from "./undoApi.ts";
import type { UndoWindow } from "./useUndoWindows.ts";

const NOTE_MAX = 200;

function errorCopy(error: unknown): string {
  if (isApiError(error, "forbidden")) {
    return "This Operator can't undo scans. Ask an Admin to allow it.";
  }
  if (isApiError(error, "validation")) {
    return error.message;
  }
  if (isApiError(error, "network")) {
    return "The server could not be reached. Check the connection and try again.";
  }
  if (isApiError(error, "unauthorized")) {
    return "This Kiosk session has ended.";
  }
  return "That didn't work. Try again in a moment.";
}

export interface UndoReasonPickerProps {
  item: UndoWindow;
  /** `true` on an `Unattended` `Kiosk`: a password or PIN comes next. */
  needsReauth: boolean;
  /** Resolves when the step is done, or throws the `ApiError` to show. */
  onChoose(reason: UndoReasonCode, note?: string): Promise<void>;
  onCancel(): void;
}

/**
 * The 1-tap preset reason picker for a Guard Undo (FR-006): "Wrong person
 * matched", "Accidental scan", or "Other..." with a short required note.
 */
export function UndoReasonPicker({ item, needsReauth, onChoose, onCancel }: UndoReasonPickerProps) {
  const headingId = useId();
  const descriptionId = useId();
  const [other, setOther] = useState(false);
  const [note, setNote] = useState("");
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const action = item.action === "check_in" ? "Check-in" : "Check-out";

  async function choose(reason: UndoReasonCode, reasonNote?: string) {
    if (submitting) {
      return;
    }
    setSubmitting(true);
    setError(null);
    try {
      await onChoose(reason, reasonNote);
    } catch (caught) {
      setError(errorCopy(caught));
    } finally {
      setSubmitting(false);
    }
  }

  function submitOther(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const trimmed = note.trim();
    if (trimmed !== "") {
      void choose("other", trimmed);
    }
  }

  return (
    <ModalFrame labelledBy={headingId} describedBy={descriptionId} onDismiss={onCancel}>
      <h2 id={headingId} className="text-[17px] font-semibold tracking-tight">
        Undo this scan
      </h2>
      <p id={descriptionId} className="mt-1 text-[13.5px] text-muted">
        {item.fullName}, {action.toLowerCase()} at {formatClockTime(item.recordedAt)}.{" "}
        {needsReauth ? "Pick a reason, then confirm with a password or PIN." : "Pick a reason."}
      </p>

      {other ? (
        <form onSubmit={submitOther} noValidate className="mt-4">
          <TextField
            label="What happened?"
            name="note"
            autoFocus
            maxLength={NOTE_MAX}
            autoComplete="off"
            disabled={submitting}
            value={note}
            onChange={(event) => setNote(event.target.value)}
          />
          {error && (
            <p role="alert" className="mt-2.5 text-[13px] text-blocked">
              {error}
            </p>
          )}
          <div className="mt-5 flex flex-col-reverse gap-2 sm:flex-row sm:justify-end">
            <Button variant="ghost" size="lg" onClick={() => setOther(false)} disabled={submitting}>
              Back
            </Button>
            <Button type="submit" variant="primary" size="lg" disabled={note.trim() === "" || submitting}>
              {submitting ? "Undoing…" : needsReauth ? "Continue" : "Undo scan"}
            </Button>
          </div>
        </form>
      ) : (
        <>
          <div role="group" aria-label="Reason" className="mt-4 grid gap-2">
            {UNDO_REASONS.map((reason) => (
              <Button
                key={reason.value}
                size="lg"
                block
                autoFocus={reason.value === "wrong_person_matched"}
                disabled={submitting}
                onClick={() =>
                  reason.value === "other" ? setOther(true) : void choose(reason.value)
                }
              >
                {reason.label}
              </Button>
            ))}
          </div>
          {error && (
            <p role="alert" className="mt-2.5 text-[13px] text-blocked">
              {error}
            </p>
          )}
          <div className="mt-5 flex justify-end">
            <Button variant="ghost" size="lg" onClick={onCancel} disabled={submitting}>
              Cancel
            </Button>
          </div>
        </>
      )}
    </ModalFrame>
  );
}
