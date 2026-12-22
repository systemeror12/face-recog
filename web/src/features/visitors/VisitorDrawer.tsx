import { useState } from "react";

import type { ReauthCredential } from "../kiosk/kioskApi.ts";
import type { ScanConfirmation } from "../kiosk-scan/index.ts";
import { Notice } from "../manual-checkin/Notice.tsx";
import { ReceiptNotice } from "../manual-checkin/ReceiptNotice.tsx";
import {
  EMPTY_VISITOR_FORM,
  parseContactNumber,
  type VisitorField,
  type VisitorFormValues,
  type VisitorSubject,
} from "./visitorForm.ts";
import { VisitorFormStep } from "./VisitorFormStep.tsx";
import { type VisitProblem, visitProblem } from "./visitProblem.ts";
import { VisitorSearchStep } from "./VisitorSearchStep.tsx";
import type { VisitorEntry, VisitorReceipt, VisitorSource } from "./visitorSource.ts";

const NEW_VISITOR: VisitorSubject = { kind: "new" };

export interface VisitorDrawerProps {
  /**
   * The secret that unlocked the drawer on an `Unattended` `Kiosk`, sent with
   * every call (NFR-002). `null` on an `Attended` one.
   */
  credential: ReauthCredential | null;
  /**
   * Where searches and entries go. It may change while the drawer is open:
   * typed details stay when the connection drops or returns.
   */
  source: VisitorSource;
  /** A recorded check-in, for the Undo rail (FR-006). Same shape as `useScanUndo().add`. */
  onRecorded(confirmation: ScanConfirmation, receivedAt: number): void;
  /** The entry is saved on this `Kiosk` and its receipt shows until `onClose`. */
  onQueued(): void;
  /** Closes the drawer. Must keep its identity between renders. */
  onClose(): void;
}

/**
 * The Walk-in `Visitor` panel inside `GuardActionDrawer` (FR-012, FR-006,
 * FR-010, NFR-002): search, then the form, then the receipt. Online, the form
 * for a new `Visitor` opens only from a search answer. Offline there is
 * nothing to search, so the form opens right away and the entry is queued.
 *
 * Opt-in biometrics (`T33`, FR-011) go between the form and `submit`: see
 * {@link handleChecked}.
 */
export function VisitorDrawer({
  credential,
  source,
  onRecorded,
  onQueued,
  onClose,
}: VisitorDrawerProps) {
  /** Who was picked from a search answer. `null` until then. */
  const [picked, setPicked] = useState<VisitorSubject | null>(null);
  const [values, setValues] = useState<VisitorFormValues>(EMPTY_VISITOR_FORM);
  const [problem, setProblem] = useState<VisitProblem | null>(null);
  const [busy, setBusy] = useState(false);
  const [receipt, setReceipt] = useState<VisitorReceipt | null>(null);

  const { search } = source;
  // Not stored, so a form opened offline goes to the search once there is one.
  const subject = search ? picked : NEW_VISITOR;
  // Both answers are about a searched Visitor, so neither helps offline.
  const shownProblem =
    !search && (problem?.kind === "duplicate" || problem?.kind === "visitor_exists")
      ? null
      : problem;

  function changeValues(changes: Partial<VisitorFormValues>) {
    setValues((current) => ({ ...current, ...changes }));
    setProblem((current) => (current && isAnswered(current, changes) ? null : current));
  }

  function pick(next: VisitorSubject | null) {
    setPicked(next);
    setProblem(null);
  }

  async function submit(entry: VisitorEntry) {
    setBusy(true);
    setProblem(null);
    try {
      const saved = await source.submit(entry, credential);
      if (saved.kind === "recorded") {
        onRecorded(saved.confirmation, Date.now());
      } else {
        onQueued();
      }
      setReceipt(saved);
    } catch (caught) {
      setProblem(visitProblem(caught));
    } finally {
      setBusy(false);
    }
  }

  /**
   * The form is complete. `T33` keeps `entry` in state here and shows its
   * consent and photo steps when `source.search` is set (online) and the
   * entry is for a `Visitor` without active biometrics. `values` and
   * `problem` live in this drawer, so a later step can come back to the form.
   */
  function handleChecked(entry: VisitorEntry) {
    void submit(entry);
  }

  /** Finds the profile that a `visitor_exists` answer named, and reuses it. */
  async function reuseExisting(personId: string) {
    if (!search) {
      return;
    }
    setBusy(true);
    try {
      const { matches } = await search(values.contact_number, credential);
      const person = matches.find((match) => match.person_id === personId);
      if (person) {
        pick({ kind: "returning", person });
      } else {
        setProblem({
          kind: "error",
          message: "That Visitor didn't come up again. Go back to search and look for the name.",
        });
      }
    } catch (caught) {
      setProblem(visitProblem(caught));
    } finally {
      setBusy(false);
    }
  }

  let step;
  if (receipt) {
    step = <ReceiptNotice receipt={receipt} onClose={onClose} />;
  } else if (subject === null && search) {
    step = (
      <VisitorSearchStep
        detailsKept={values !== EMPTY_VISITOR_FORM}
        onSearch={(query) => search(query, credential)}
        onSelect={(person) => pick({ kind: "returning", person })}
        onRegisterNew={(query) => {
          pick(NEW_VISITOR);
          // A searched number is the contact number. A name could split wrong.
          if (parseContactNumber(query)) {
            changeValues({ contact_number: query });
          }
        }}
      />
    );
  } else if (subject) {
    step = (
      <VisitorFormStep
        // Another Visitor must not inherit field errors or a ticked warning.
        key={subject.kind === "returning" ? subject.person.person_id : "new"}
        subject={subject}
        values={values}
        onChange={changeValues}
        problem={shownProblem}
        busy={busy}
        submitLabel={search ? "Check in" : "Save check-in"}
        onSubmit={handleChecked}
        onUseExisting={(personId) => void reuseExisting(personId)}
        onBack={search ? () => pick(null) : null}
      >
        {!search && (
          <Notice tone="info" role="note">
            <p>
              Offline, so earlier Visitors can&apos;t be searched. The entry is saved on this Kiosk
              and recorded when the connection is back.
            </p>
          </Notice>
        )}
      </VisitorFormStep>
    );
  }
  // The padding keeps focus rings from being cut off by the scroll box.
  return <div className="-m-1 grid min-h-0 scheme-dark content-start gap-4 overflow-y-auto p-1">{step}</div>;
}

/** Whether an edit deals with `problem`, so its message can go. */
function isAnswered(problem: VisitProblem, changes: Partial<VisitorFormValues>): boolean {
  const identity: VisitorField[] = ["given_name", "family_name", "name_suffix", "contact_number"];
  switch (problem.kind) {
    case "pass_in_use":
      return "pass_no" in changes;
    case "visitor_exists":
      return identity.some((field) => field in changes);
    default:
      return false;
  }
}
