import { type FormEvent, useId, useState } from "react";

import { isApiError } from "../../lib/api.ts";
import type { KioskMode } from "../../lib/kiosks.ts";
import { KIOSK_BUTTON, KIOSK_BUTTON_PRIMARY } from "../kiosk/kioskStyles.ts";
import { duplicateEffect, duplicateText, errorCopy, submitLabel } from "./labels.ts";
import { PersonSummary } from "./LookupResults.tsx";
import {
  duplicateOf,
  MANUAL_REASONS,
  type ManualReason,
  type ManualReasonCode,
} from "./manualCheckInApi.ts";
import type { ManualSubject } from "./manualCheckInSource.ts";
import { Notice } from "./Notice.tsx";

const NOTE_MAX = 200;

/** FR-3 D5: a `Person` without an active `Consent Record` opted out of biometrics. */
function defaultReason(subject: ManualSubject): ManualReasonCode {
  if (subject.kind === "raw") {
    return "offline_capture";
  }
  return subject.person.has_active_consent ? "scan_fallback" : "biometric_opt_out";
}

export interface ConfirmEntryFormProps {
  subject: ManualSubject;
  mode: KioskMode;
  /** Resolves once the entry is saved, or throws the `ApiError` to show. */
  onSubmit(reason: ManualReason, confirmDuplicate: boolean): Promise<void>;
  onBack(): void;
}

/**
 * The last step of a `Manual Check-In` (FR-009): who it is, the duplicate
 * warning, and a 1-tap preset reason. A recent duplicate needs its own tick
 * before the entry can be sent, also when the server reports it late.
 */
export function ConfirmEntryForm({ subject, mode, onSubmit, onBack }: ConfirmEntryFormProps) {
  const groupName = useId();
  const noteId = useId();
  const [reason, setReason] = useState<ManualReasonCode>(() => defaultReason(subject));
  const [note, setNote] = useState("");
  const [duplicate, setDuplicate] = useState(
    subject.kind === "person" ? subject.person.recent_duplicate : null,
  );
  const [acknowledged, setAcknowledged] = useState(false);
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const trimmedNote = note.trim();
  const noteMissing = reason === "other" && trimmedNote === "";
  const ready = !noteMissing && (duplicate === null || acknowledged);

  async function handleSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (!ready || submitting) {
      return;
    }
    setSubmitting(true);
    setError(null);
    try {
      await onSubmit(
        reason === "other" ? { reason, note: trimmedNote } : { reason },
        duplicate !== null && acknowledged,
      );
    } catch (caught) {
      const found = duplicateOf(caught);
      if (found) {
        setDuplicate(found);
        setAcknowledged(false);
      } else {
        // The entry may have been saved before the answer got lost. Retrying
        // without the confirmation makes the server check for a duplicate
        // again, so a retry can't turn a check-in into a check-out.
        if (isApiError(caught) && (caught.status === 0 || caught.status >= 500)) {
          setDuplicate(null);
          setAcknowledged(false);
        }
        setError(errorCopy(caught));
      }
    } finally {
      setSubmitting(false);
    }
  }

  return (
    <form onSubmit={handleSubmit} noValidate className="grid gap-4">
      <div className="rounded border border-white/12 bg-white/4 px-3 py-2.5">
        {subject.kind === "person" ? (
          <PersonSummary person={subject.person} />
        ) : (
          <>
            <p className="text-[15px] font-medium tabular-nums">{subject.identifier}</p>
            <p className="text-[13px] text-[#bfc5ce]">Not checked yet</p>
          </>
        )}
      </div>

      {duplicate && subject.kind === "person" && (
        <Notice tone="warning" role="alert">
          <p className="font-semibold">{duplicateText(subject.person.full_name, duplicate)}</p>
          <p>{duplicateEffect(mode, duplicate)}</p>
          <label className="mt-1 flex cursor-pointer items-center gap-2.5 py-1 font-medium">
            <input
              type="checkbox"
              checked={acknowledged}
              disabled={submitting}
              onChange={(event) => setAcknowledged(event.target.checked)}
              className="size-4 accent-[#a35b00]"
            />
            Record it anyway
          </label>
        </Notice>
      )}

      <fieldset disabled={submitting} className="grid min-w-0 gap-2">
        <legend className="mb-2 text-[13px] font-medium">Reason</legend>
        {MANUAL_REASONS.map((option) => (
          <label
            key={option.value}
            className="flex h-11 cursor-pointer items-center gap-3 rounded border border-white/14 bg-white/6 px-3.5 text-sm font-medium hover:bg-white/12 has-checked:border-[#8dadff] has-checked:bg-[#8dadff]/16 has-focus-visible:outline-2 has-focus-visible:outline-offset-2 has-focus-visible:outline-[#8dadff]"
          >
            <input
              type="radio"
              name={groupName}
              value={option.value}
              checked={reason === option.value}
              autoFocus={reason === option.value}
              onChange={() => setReason(option.value)}
              className="accent-[#8dadff] focus-visible:outline-none!"
            />
            {option.label}
          </label>
        ))}
        {reason === "other" && (
          <div>
            <label htmlFor={noteId} className="mt-1 mb-1.5 block text-[13px] font-medium">
              What is the reason? (required)
            </label>
            <input
              id={noteId}
              name="note"
              required
              autoFocus
              autoComplete="off"
              maxLength={NOTE_MAX}
              value={note}
              onChange={(event) => setNote(event.target.value)}
              className="block h-10 w-full rounded border border-white/20 bg-[#0b0e12] px-3 text-[15px] text-[#f2f4f7] focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-[#8dadff]"
            />
          </div>
        )}
      </fieldset>

      {error && (
        <Notice tone="blocked" role="alert">
          <p>{error}</p>
        </Notice>
      )}

      <div className="flex flex-wrap justify-end gap-2">
        <button type="button" className={KIOSK_BUTTON} onClick={onBack} disabled={submitting}>
          Back to search
        </button>
        <button
          type="submit"
          disabled={!ready || submitting}
          className={`${KIOSK_BUTTON_PRIMARY} disabled:cursor-not-allowed disabled:opacity-50`}
        >
          {submitting ? "Recording…" : submitLabel(mode, duplicate)}
        </button>
      </div>
    </form>
  );
}
