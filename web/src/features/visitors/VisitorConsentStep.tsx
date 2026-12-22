import { type FormEvent, useEffect, useId, useRef, useState } from "react";

import { KIOSK_BUTTON, KIOSK_BUTTON_PRIMARY } from "../kiosk/kioskStyles.ts";
import { Notice } from "../manual-checkin/Notice.tsx";
import { KioskChoice, KioskTextField, StepHeading } from "./FormControls.tsx";
import {
  type BiometricsDraft,
  checkConsent,
  type ConsentErrors,
  type ConsentField,
  localToday,
  MAX_GUARDIAN_NAME_CHARS,
  MAX_GUARDIAN_RELATIONSHIP_CHARS,
  needsGuardian,
} from "./visitorBiometrics.ts";
import type { VisitProblem } from "./visitProblem.ts";
import type { VisitorEntry } from "./visitorSource.ts";

const CONSENT_OPTIONS = [
  { value: false, label: "No, use the pass" },
  { value: true, label: "Yes, they agree" },
];
/** The order on screen, to focus the first field with a problem. */
const FIELD_ORDER: readonly ConsentField[] = [
  "consent",
  "date_of_birth",
  "guardian_name",
  "guardian_relationship",
];

export interface VisitorConsentStepProps {
  /** The checked form this opt-in belongs to. */
  entry: VisitorEntry;
  /** Held by the drawer, so it survives going to another step and back. */
  draft: BiometricsDraft;
  onChange(changes: Partial<BiometricsDraft>): void;
  /** Why the last entry was not saved. */
  problem: VisitProblem | null;
  busy: boolean;
  /** The opt-in is complete, so photos may be taken. */
  onContinue(): void;
  /** Check in without biometrics. The pass is enough to check out later. */
  onDecline(): void;
  onBack(): void;
}

/**
 * Asks for the opt-in before any photo is taken (FR-011, NFR-003, FR-4 D2).
 * "No" is the default and checks the `Visitor` in with the pass alone. A minor
 * also needs a guardian's name and relationship.
 */
export function VisitorConsentStep({
  entry,
  draft,
  onChange,
  problem,
  busy,
  onContinue,
  onDecline,
  onBack,
}: VisitorConsentStepProps) {
  const formRef = useRef<HTMLFormElement>(null);
  const groupName = useId();
  const [errors, setErrors] = useState<ConsentErrors>({});
  const refused = problem?.kind === "consent" ? problem : null;
  const refusedOnMount = useRef(refused?.field);
  const guardian = needsGuardian(entry, draft);

  function focusField(field: ConsentField) {
    formRef.current?.querySelector<HTMLElement>(`[data-field="${field}"] input`)?.focus();
  }

  // A refusal comes from the photo step, so it is there when this one opens.
  useEffect(() => {
    if (refusedOnMount.current) {
      focusField(refusedOnMount.current);
    }
  }, []);

  function change(changes: Partial<BiometricsDraft>) {
    setErrors({});
    onChange(changes);
  }

  function handleSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (busy) {
      return;
    }
    if (!draft.consent) {
      onDecline();
      return;
    }
    const { errors: found } = checkConsent(entry, draft);
    if (found) {
      setErrors(found);
      const first = FIELD_ORDER.find((field) => found[field]);
      if (first) {
        focusField(first);
      }
      return;
    }
    onContinue();
  }

  const errorOf = (field: ConsentField) =>
    errors[field] ?? (refused?.field === field ? refused.message : undefined);

  return (
    <form ref={formRef} onSubmit={handleSubmit} noValidate className="grid gap-4">
      <StepHeading focus={!refused}>Face recognition (optional)</StepHeading>
      <div className="grid gap-2 text-[13.5px] text-[#bfc5ce]">
        <p>
          With the Visitor&apos;s consent, the photos become a face template, so they can check out
          by looking at the camera. The photos aren&apos;t kept. The template is deleted some time
          after their last visit.
        </p>
        <p>Without it they check in now and check out with the pass.</p>
      </div>

      <fieldset disabled={busy} className="grid min-w-0 gap-4">
        <legend className="sr-only">Consent</legend>
        <div data-field="consent">
          <KioskChoice
            legend={
              guardian
                ? "Do the Visitor and their guardian agree to face recognition?"
                : "Does the Visitor agree to face recognition?"
            }
            name={`${groupName}-consent`}
            options={CONSENT_OPTIONS}
            value={draft.consent}
            onChange={(consent) => change({ consent })}
            error={errorOf("consent")}
          />
        </div>
        {draft.consent && (
          <>
            <div data-field="date_of_birth">
              <KioskTextField
                required
                type="date"
                label="Date of birth"
                name="visitor-date_of_birth"
                hint="Needed to check if a guardian must consent."
                max={localToday()}
                value={draft.date_of_birth}
                onChange={(event) => change({ date_of_birth: event.target.value })}
                error={errorOf("date_of_birth")}
              />
            </div>
            {guardian && (
              <fieldset className="grid min-w-0 gap-3 rounded border border-white/12 bg-white/4 px-3 pt-1 pb-3">
                <legend className="px-1 text-[13px] font-semibold">Guardian Consent</legend>
                <p className="text-[13px] text-[#bfc5ce]">
                  A parent or guardian must agree for a minor. If none is here, continue without
                  biometrics.
                </p>
                <div data-field="guardian_name">
                  <KioskTextField
                    required
                    label="Guardian's full name"
                    name="visitor-guardian_name"
                    maxLength={MAX_GUARDIAN_NAME_CHARS}
                    value={draft.guardian_name}
                    onChange={(event) => change({ guardian_name: event.target.value })}
                    error={errorOf("guardian_name")}
                  />
                </div>
                <div data-field="guardian_relationship">
                  <KioskTextField
                    required
                    label="Relationship to the Visitor"
                    name="visitor-guardian_relationship"
                    hint="For example Mother or Legal guardian."
                    maxLength={MAX_GUARDIAN_RELATIONSHIP_CHARS}
                    value={draft.guardian_relationship}
                    onChange={(event) => change({ guardian_relationship: event.target.value })}
                    error={errorOf("guardian_relationship")}
                  />
                </div>
              </fieldset>
            )}
          </>
        )}
      </fieldset>

      {problem?.kind === "error" && (
        <Notice tone="blocked" role="alert">
          <p>{problem.message}</p>
        </Notice>
      )}

      <div className="flex flex-wrap justify-end gap-2">
        <button type="button" className={KIOSK_BUTTON} onClick={onBack} disabled={busy}>
          Back
        </button>
        {draft.consent && (
          <button type="button" className={KIOSK_BUTTON} onClick={onDecline} disabled={busy}>
            Continue without biometrics
          </button>
        )}
        <button
          type="submit"
          disabled={busy}
          className={`${KIOSK_BUTTON_PRIMARY} disabled:cursor-not-allowed disabled:opacity-50`}
        >
          {busy ? "Saving…" : draft.consent ? "Continue to photos" : "Check in"}
        </button>
      </div>
    </form>
  );
}
