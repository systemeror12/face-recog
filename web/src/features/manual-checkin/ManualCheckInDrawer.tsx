import { useRef, useState } from "react";

import type { KioskMode } from "../../lib/kiosks.ts";
import type { ReauthCredential } from "../kiosk/kioskApi.ts";
import type { ScanConfirmation } from "../kiosk-scan/index.ts";
import { ConfirmEntryForm } from "./ConfirmEntryForm.tsx";
import { errorCopy } from "./labels.ts";
import { LookupResults } from "./LookupResults.tsx";
import { shouldConceal } from "./lrn.ts";
import type { LookupResult, ManualReason } from "./manualCheckInApi.ts";
import {
  type ManualCheckInSource,
  type ManualReceipt,
  type ManualSubject,
  onlineManualCheckIn,
} from "./manualCheckInSource.ts";
import { Notice } from "./Notice.tsx";
import { QrLookupInput } from "./QrLookupInput.tsx";
import { ReceiptNotice } from "./ReceiptNotice.tsx";

export interface ManualCheckInDrawerProps {
  /** Decides what recording a duplicate does. */
  mode: KioskMode;
  /**
   * The secret that unlocked the drawer on an `Unattended` `Kiosk`, sent
   * with every call (NFR-002). `null` on an `Attended` one.
   */
  credential: ReauthCredential | null;
  /** A recorded entry, for the Undo rail (FR-006). Same shape as `useScanUndo().add`. */
  onRecorded(confirmation: ScanConfirmation, receivedAt: number): void;
  /** Nobody matched: hand off to the Walk-in `Visitor` drawer. */
  onRegisterVisitor(): void;
  /** Closes the drawer. Must keep its identity between renders. */
  onClose(): void;
  /**
   * Where lookups and entries go. Offline `Kiosk` mode passes its own. Give
   * the drawer another `key` when it changes, so it starts over.
   */
  source?: ManualCheckInSource;
}

/**
 * The `Manual Check-In` panel inside `GuardActionDrawer` (FR-009, FR-006,
 * NFR-002, NFR-003): find the `Person`, confirm with a reason, and hand the
 * saved entry to the Undo rail.
 */
export function ManualCheckInDrawer({
  mode,
  credential,
  onRecorded,
  onRegisterVisitor,
  onClose,
  source = onlineManualCheckIn,
}: ManualCheckInDrawerProps) {
  const inputRef = useRef<HTMLInputElement>(null);
  const [query, setQuery] = useState("");
  const [searching, setSearching] = useState(false);
  const [result, setResult] = useState<LookupResult | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [subject, setSubject] = useState<ManualSubject | null>(null);
  const [receipt, setReceipt] = useState<ManualReceipt | null>(null);

  function changeQuery(next: string) {
    setQuery(next);
    setResult(null);
    setError(null);
  }

  async function search(text: string) {
    setSearching(true);
    setResult(null);
    setError(null);
    try {
      const answer = await source.search(text, credential);
      if (answer.status === "unverified") {
        setSubject({ kind: "raw", identifier: answer.identifier });
      } else {
        setResult(answer);
      }
      // Don't keep an LRN around once it has been used (NFR-003).
      if (shouldConceal(text)) {
        setQuery("");
      }
    } catch (caught) {
      setError(errorCopy(caught));
    } finally {
      setSearching(false);
    }
  }

  async function submit(chosen: ManualSubject, reason: ManualReason, confirmDuplicate: boolean) {
    const saved = await source.submit({ subject: chosen, ...reason, confirmDuplicate }, credential);
    if (saved.kind === "recorded") {
      onRecorded(saved.confirmation, Date.now());
    }
    setReceipt(saved);
  }

  let step;
  if (receipt) {
    step = <ReceiptNotice receipt={receipt} onClose={onClose} />;
  } else if (subject) {
    step = (
      <ConfirmEntryForm
        subject={subject}
        mode={mode}
        onSubmit={(reason, confirmDuplicate) => submit(subject, reason, confirmDuplicate)}
        onBack={() => setSubject(null)}
      />
    );
  } else {
    step = (
      <>
        <QrLookupInput
          ref={inputRef}
          value={query}
          hint={source.searchHint}
          busy={searching}
          onChange={changeQuery}
          onSearch={(text) => void search(text)}
        />
        {error && (
          <Notice tone="blocked" role="alert">
            <p>{error}</p>
          </Notice>
        )}
        {result && (
          <LookupResults
            result={result}
            onSelect={(person) => setSubject({ kind: "person", person })}
            onRetry={() => {
              changeQuery("");
              inputRef.current?.focus();
            }}
            onRegisterVisitor={onRegisterVisitor}
          />
        )}
      </>
    );
  }
  // The padding keeps focus rings from being cut off by the scroll box.
  return <div className="-m-1 grid min-h-0 scheme-dark content-start gap-4 overflow-y-auto p-1">{step}</div>;
}
