import { useState } from "react";

import type { ReauthCredential } from "../kiosk/kioskApi.ts";
import type { ScanConfirmation } from "../kiosk-scan/index.ts";
import { Notice } from "../manual-checkin/Notice.tsx";
import { ReceiptNotice } from "../manual-checkin/ReceiptNotice.tsx";
import {
  type BiometricsDraft,
  checkConsent,
  EMPTY_BIOMETRICS,
  mayEnroll,
} from "./visitorBiometrics.ts";
import { VisitorConsentStep } from "./VisitorConsentStep.tsx";
import {
  EMPTY_VISITOR_FORM,
  parseContactNumber,
  type VisitorField,
  type VisitorFormValues,
  type VisitorSubject,
} from "./visitorForm.ts";
import { VisitorFormStep } from "./VisitorFormStep.tsx";
import { VisitorPhotoCapture } from "./VisitorPhotoCapture.tsx";
import { type VisitProblem, visitProblem } from "./visitProblem.ts";
import { VisitorSearchStep } from "./VisitorSearchStep.tsx";
import type { VisitorBiometrics } from "./visitorsApi.ts";
import type { VisitorEntry, VisitorReceipt, VisitorSource } from "./visitorSource.ts";

const NEW_VISITOR: VisitorSubject = { kind: "new" };

/** The checked form, while the opt-in steps that follow it are open. */
interface Enrolling {
  step: "consent" | "photos";
  entry: VisitorEntry;
}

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
  /** The live camera of the `Kiosk`, for opt-in photos. `null` while it starts or fails. */
  cameraStream: MediaStream | null;
  /** A recorded check-in, for the Undo rail (FR-006). Same shape as `useScanUndo().add`. */
  onRecorded(confirmation: ScanConfirmation, receivedAt: number): void;
  /** The entry is saved on this `Kiosk` and its receipt shows until `onClose`. */
  onQueued(): void;
  /** Closes the drawer. Must keep its identity between renders. */
  onClose(): void;
}

/**
 * The Walk-in `Visitor` panel inside `GuardActionDrawer` (FR-011, FR-012,
 * FR-006, FR-010, NFR-002): search, then the form, then the opt-in, then the
 * receipt. Online, the form for a new `Visitor` opens only from a search
 * answer. Offline there is nothing to search, so the form opens right away
 * and the entry is queued without an opt-in.
 *
 * The opt-in asks for consent and then takes photos. It is skipped for a
 * `Visitor` with active biometrics. Both steps fill in one draft in this
 * component's state, so it is gone when the drawer closes (NFR-004).
 */
export function VisitorDrawer({
  credential,
  source,
  cameraStream,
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
  const [biometrics, setBiometrics] = useState<BiometricsDraft>(EMPTY_BIOMETRICS);
  const [enrolling, setEnrolling] = useState<Enrolling | null>(null);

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
    // The form can change offline while the opt-in steps wait for a connection.
    setEnrolling(null);
  }

  function changeBiometrics(changes: Partial<BiometricsDraft>) {
    setBiometrics((current) => ({
      ...current,
      // Another date of birth is a new question for the server.
      ...("date_of_birth" in changes ? { guardianAsked: false } : {}),
      ...changes,
      // Without consent no photo may stay (NFR-003).
      ...(changes.consent === false ? { photos: [] } : {}),
    }));
    setProblem(null);
  }

  function addPhoto(dataUrl: string, replaces: string | null) {
    const photo = { id: crypto.randomUUID(), dataUrl, problem: null };
    setBiometrics((current) => {
      if (!current.consent) {
        return current;
      }
      const photos = replaces
        ? current.photos.map((old) => (old.id === replaces ? photo : old))
        : [...current.photos, photo];
      return { ...current, photos };
    });
    setProblem(null);
  }

  /** Starts the form for someone. An opt-in never carries over to another `Visitor`. */
  function pick(next: VisitorSubject | null) {
    setPicked(next);
    setProblem(null);
    setBiometrics(EMPTY_BIOMETRICS);
    setEnrolling(null);
  }

  /** Puts a failed entry back on the step that can fix it. */
  function showProblem(found: VisitProblem, entry: VisitorEntry) {
    setProblem(found);
    switch (found.kind) {
      case "consent":
        if (found.field === "guardian_name") {
          setBiometrics((current) => ({ ...current, guardianAsked: true }));
        }
        setEnrolling({ step: "consent", entry });
        break;
      case "photos":
        setBiometrics((current) => ({
          ...current,
          photos: current.photos.map((photo, index) => ({
            ...photo,
            problem: found.retakes.find((retake) => retake.index === index)?.message ?? null,
          })),
        }));
        break;
      case "already_enrolled":
        setPicked((current) =>
          current?.kind === "returning"
            ? { ...current, person: { ...current.person, has_active_biometrics: true } }
            : current,
        );
        setBiometrics(EMPTY_BIOMETRICS);
        setEnrolling(null);
        break;
      case "error":
        // The answer may have been lost after the entry was saved. Without the
        // confirmation, the next try warns about the duplicate again.
        setEnrolling(
          (current) =>
            current && {
              ...current,
              entry: entry.kind === "returning" ? { ...entry, confirmDuplicate: false } : entry,
            },
        );
        break;
      default:
        // The form shows the other 409 answers. The consent and photos stay.
        setEnrolling(null);
    }
  }

  /** `optIn` goes along only after consent. A failed try keeps `entry` without it. */
  async function submit(entry: VisitorEntry, optIn?: VisitorBiometrics) {
    setBusy(true);
    setProblem(null);
    try {
      const saved = await source.submit(optIn ? { ...entry, biometrics: optIn } : entry, credential);
      if (saved.kind === "recorded") {
        onRecorded(saved.confirmation, Date.now());
      } else {
        onQueued();
      }
      setReceipt(saved);
      setBiometrics(EMPTY_BIOMETRICS);
    } catch (caught) {
      showProblem(visitProblem(caught), entry);
    } finally {
      setBusy(false);
    }
  }

  /**
   * The form is complete. Online, a `Visitor` without active biometrics gets
   * the opt-in next. Kept photos, after a 409 sent the `Guard` back to the
   * form, open right away.
   */
  function handleChecked(entry: VisitorEntry) {
    if (!search || !mayEnroll(entry)) {
      void submit(entry);
      return;
    }
    const ready = biometrics.photos.length > 0 && checkConsent(entry, biometrics).answers;
    setProblem(null);
    setEnrolling({ step: ready ? "photos" : "consent", entry });
  }

  /** Checks in with the pass alone, and forgets the opt-in (FR-011). */
  function decline(entry: VisitorEntry) {
    setBiometrics(EMPTY_BIOMETRICS);
    // After a failure the answer is "No" again, and photos need a new yes.
    setEnrolling({ step: "consent", entry });
    void submit(entry);
  }

  /** Sends the form with the consent and photos, saved together or not at all. */
  function submitOptIn(entry: VisitorEntry) {
    const { answers } = checkConsent(entry, biometrics);
    if (!answers) {
      setEnrolling({ step: "consent", entry });
      return;
    }
    const photos = biometrics.photos.map((photo) => photo.dataUrl);
    void submit(entry, { ...answers, photos });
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
        // The same Visitor, so their consent and photos still count.
        const kept = person.has_active_biometrics ? EMPTY_BIOMETRICS : biometrics;
        pick({ kind: "returning", person });
        setBiometrics(kept);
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
  } else if (search && enrolling) {
    const { entry } = enrolling;
    const shared = {
      problem,
      busy,
      onDecline: () => decline(entry),
    };
    step =
      enrolling.step === "consent" ? (
        <VisitorConsentStep
          {...shared}
          entry={entry}
          draft={biometrics}
          onChange={changeBiometrics}
          onContinue={() => {
            setProblem(null);
            setEnrolling({ step: "photos", entry });
          }}
          onBack={() => {
            setProblem(null);
            setEnrolling(null);
          }}
        />
      ) : (
        <VisitorPhotoCapture
          {...shared}
          stream={cameraStream}
          photos={biometrics.photos}
          onCapture={addPhoto}
          onRemove={(id) =>
            changeBiometrics({ photos: biometrics.photos.filter((photo) => photo.id !== id) })
          }
          onSubmit={() => submitOptIn(entry)}
          onBack={() => {
            setProblem(null);
            setEnrolling({ step: "consent", entry });
          }}
        />
      );
  } else if (subject) {
    const photoCount = biometrics.photos.length;
    step = (
      <VisitorFormStep
        // Another Visitor must not inherit field errors or a ticked warning.
        key={subject.kind === "returning" ? subject.person.person_id : "new"}
        subject={subject}
        values={values}
        onChange={changeValues}
        problem={shownProblem}
        busy={busy}
        submitLabel={!search ? "Save check-in" : mayEnroll(subject) ? "Continue" : "Check in"}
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
        {search && photoCount > 0 && (
          <Notice tone="info" role="note">
            <p>
              The consent and {photoCount === 1 ? "1 photo are" : `${photoCount} photos are`} kept
              for the next step.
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
