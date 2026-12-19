import { useId, useState } from "react";

import { mayBeUnreachable } from "../offline/index.ts";
import type { ReauthCredential } from "../kiosk/kioskApi.ts";
import { ModalFrame } from "../kiosk/ModalFrame.tsx";
import {
  alreadyResolvedText,
  ENTRY_KIND_LABELS,
  errorCopy,
  failureLabel,
  formatDateTime,
  resolutionProblem,
} from "./labels.ts";
import { MatchForm } from "./MatchForm.tsx";
import { DismissForm } from "./ResolutionFields.tsx";
import { RetryForm } from "./RetryForm.tsx";
import {
  lookupForMatch,
  type Resolution,
  type ResolutionAction,
  type Resolved,
  resolveException,
  type SyncException,
} from "./syncExceptionsApi.ts";

const TITLES: Record<ResolutionAction, string> = {
  retry: "Edit and retry",
  match: "Match to a Person",
  dismiss: "Dismiss entry",
};

export interface ResolveExceptionModalProps {
  exception: SyncException;
  action: ResolutionAction;
  /** The secret that unlocked the panel on an `Unattended` `Kiosk` (NFR-002). */
  credential: ReauthCredential | null;
  onResolved(resolved: Resolved): void;
  /** Someone settled the exception first. `message` says how. */
  onAlreadyResolved(message: string): void;
  /** A call may have failed because the server is gone. */
  onUnreachable?(): void;
  onClose(): void;
}

/**
 * The audited resolution of one Offline Sync Exception (FR-010, NFR-005,
 * FR-3 D4). It stays open after a refusal, with the reason and everything
 * that was typed, except when the exception is settled already.
 */
export function ResolveExceptionModal({
  exception,
  action,
  credential,
  onResolved,
  onAlreadyResolved,
  onUnreachable,
  onClose,
}: ResolveExceptionModalProps) {
  const headingId = useId();
  const summaryId = useId();
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function submit(resolution: Resolution) {
    if (pending) {
      return;
    }
    const problem = resolutionProblem(resolution);
    setError(problem);
    if (problem) {
      return;
    }
    setPending(true);
    try {
      onResolved(await resolveException(exception.id, resolution, credential));
    } catch (caught) {
      const settled = alreadyResolvedText(caught);
      if (settled) {
        onAlreadyResolved(settled);
        return;
      }
      if (mayBeUnreachable(caught)) {
        onUnreachable?.();
      }
      setError(errorCopy(caught));
      setPending(false);
    }
  }

  async function lookup(query: string) {
    try {
      return await lookupForMatch(query, credential);
    } catch (caught) {
      if (mayBeUnreachable(caught)) {
        onUnreachable?.();
      }
      throw caught;
    }
  }

  const form = { pending, error, onSubmit: (resolution: Resolution) => void submit(resolution), onCancel: onClose };
  return (
    <ModalFrame labelledBy={headingId} describedBy={summaryId} onDismiss={pending ? undefined : onClose}>
      <h2 id={headingId} className="text-[17px] font-semibold tracking-tight">
        {TITLES[action]}
      </h2>
      <p id={summaryId} className="mt-1 mb-4 text-[13.5px] text-muted">
        {ENTRY_KIND_LABELS[exception.entry_kind]} at {exception.kiosk_name}, captured{" "}
        {formatDateTime(exception.queued_at)}. {failureLabel(exception.failure_code)}.
      </p>
      {action === "dismiss" && <DismissForm {...form} />}
      {action === "retry" && exception.entry && <RetryForm {...form} entry={exception.entry} />}
      {action === "match" && (
        <MatchForm {...form} walkIn={exception.entry_kind === "walk_in_visitor"} lookup={lookup} />
      )}
    </ModalFrame>
  );
}
