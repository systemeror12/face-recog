import { type FormEvent, type ReactNode, useEffect, useId, useRef, useState } from "react";

import { KIOSK_BUTTON, KIOSK_BUTTON_PRIMARY } from "../kiosk/kioskStyles.ts";
import { duplicateEffect, duplicateText } from "../manual-checkin/labels.ts";
import { Notice } from "../manual-checkin/Notice.tsx";
import { KioskChoice, KioskTextField } from "./FormControls.tsx";
import {
  checkVisitorForm,
  MAX_NAME_CHARS,
  MAX_PASS_NO_CHARS,
  MAX_VISIT_TEXT_CHARS,
  type VisitorField,
  type VisitorFormErrors,
  type VisitorFormValues,
  type VisitorSubject,
} from "./visitorForm.ts";
import type { VisitProblem } from "./visitProblem.ts";
import { VisitorSummary } from "./VisitorSearchStep.tsx";
import type { VisitorEntry } from "./visitorSource.ts";

const AGE_OPTIONS = [
  { value: false, label: "Adult, 18 or older" },
  { value: true, label: "Minor, under 18" },
];
const SEX_OPTIONS = [
  { value: "" as const, label: "Not given" },
  { value: "female" as const, label: "Female" },
  { value: "male" as const, label: "Male" },
];
/** The order on screen, to focus the first field with a problem. */
const FIELD_ORDER: readonly VisitorField[] = [
  "given_name",
  "middle_name",
  "family_name",
  "name_suffix",
  "contact_number",
  "is_minor",
  "sex",
  "visit_purpose",
  "visit_host",
  "pass_no",
];

export interface VisitorFormStepProps {
  subject: VisitorSubject;
  /** Held by the drawer, so they survive going to another step and back. */
  values: VisitorFormValues;
  onChange(changes: Partial<VisitorFormValues>): void;
  /** Why the last entry was not saved. */
  problem: VisitProblem | null;
  busy: boolean;
  submitLabel: string;
  /** Gets a checked entry. What happens next is up to the drawer. */
  onSubmit(entry: VisitorEntry): void;
  /** Reuse the `Visitor` that a `visitor_exists` problem names. */
  onUseExisting(personId: string): void;
  /** `null` offline, where there is no search to go back to. */
  onBack: (() => void) | null;
  /** Shown above the fields. */
  children?: ReactNode;
}

/**
 * Visit details, and who the `Visitor` is when they are new (FR-012, FR-006,
 * FR-4 D1, D2, D4). It checks the fields, shows the server's 409 answers, and
 * hands a checked {@link VisitorEntry} to the drawer. It sends nothing itself.
 */
export function VisitorFormStep({
  subject,
  values,
  onChange,
  problem,
  busy,
  submitLabel,
  onSubmit,
  onUseExisting,
  onBack,
  children,
}: VisitorFormStepProps) {
  const formRef = useRef<HTMLFormElement>(null);
  const groupName = useId();
  const [errors, setErrors] = useState<VisitorFormErrors>({});
  const [acknowledged, setAcknowledged] = useState(false);
  const duplicate = problem?.kind === "duplicate" ? problem.duplicate : null;
  const passInUse = problem?.kind === "pass_in_use";

  function focusField(field: VisitorField) {
    formRef.current?.querySelector<HTMLElement>(`[data-field="${field}"] input`)?.focus();
  }

  // The message sits on the field, so moving there also reads it out.
  useEffect(() => {
    if (passInUse && !busy) {
      focusField("pass_no");
    }
  }, [busy, passInUse]);

  function change(changes: Partial<VisitorFormValues>) {
    setErrors((current) => {
      const rest = { ...current };
      for (const field of Object.keys(changes) as VisitorField[]) {
        delete rest[field];
      }
      return rest;
    });
    onChange(changes);
  }

  function handleSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    if (busy || (duplicate && !acknowledged)) {
      return;
    }
    const checked = checkVisitorForm(subject, values, duplicate !== null && acknowledged);
    if (checked.errors) {
      setErrors(checked.errors);
      const first = FIELD_ORDER.find((field) => checked.errors[field]);
      if (first) {
        focusField(first);
      }
      return;
    }
    setErrors({});
    // Each try needs its own tick, so a retry can't record a duplicate unseen.
    setAcknowledged(false);
    onSubmit(checked.entry);
  }

  const textField = (
    field: Exclude<VisitorField, "is_minor" | "sex">,
    label: string,
    maxLength: number | undefined,
    extra: { hint?: string; autoFocus?: boolean; inputMode?: "tel"; required?: boolean } = {},
  ) => (
    <div data-field={field} className="min-w-0">
      <KioskTextField
        required
        {...extra}
        label={label}
        name={`visitor-${field}`}
        maxLength={maxLength}
        value={values[field]}
        onChange={(event) => change({ [field]: event.target.value })}
        error={
          errors[field] ??
          (field === "pass_no" && problem?.kind === "pass_in_use" ? problem.message : undefined)
        }
      />
    </div>
  );

  return (
    <form ref={formRef} onSubmit={handleSubmit} noValidate className="grid gap-4">
      {children}
      {subject.kind === "returning" && (
        <div className="rounded border border-white/12 bg-white/4 px-3 py-2.5">
          <VisitorSummary person={subject.person} />
        </div>
      )}
      {subject.kind === "returning" && subject.person.checked_in_since && !duplicate && (
        <Notice tone="warning" role="note">
          <p>Checking in again marks the open visit as a missed check-out.</p>
        </Notice>
      )}

      <fieldset disabled={busy} className="grid min-w-0 gap-4">
        <legend className="sr-only">
          {subject.kind === "new" ? "New Visitor" : "Visit details"}
        </legend>
        {subject.kind === "new" && (
          <>
            <div className="grid gap-3 min-[400px]:grid-cols-2">
              {textField("given_name", "Given name", MAX_NAME_CHARS, { autoFocus: true })}
              {textField("family_name", "Family name", MAX_NAME_CHARS)}
              {textField("middle_name", "Middle name (optional)", MAX_NAME_CHARS, { required: false })}
              {textField("name_suffix", "Suffix (optional)", MAX_NAME_CHARS, { required: false })}
            </div>
            {textField("contact_number", "Contact number", undefined, {
              inputMode: "tel",
              hint: "For example 09171234567.",
            })}
            <div data-field="is_minor">
              <KioskChoice
                legend="Age"
                name={`${groupName}-age`}
                options={AGE_OPTIONS}
                value={values.is_minor}
                onChange={(is_minor) => change({ is_minor })}
                error={errors.is_minor}
              />
            </div>
            <KioskChoice
              legend="Sex (optional)"
              name={`${groupName}-sex`}
              options={SEX_OPTIONS}
              value={values.sex}
              onChange={(sex) => change({ sex })}
            />
          </>
        )}
        {textField("visit_purpose", "Purpose of the visit", MAX_VISIT_TEXT_CHARS, {
          autoFocus: subject.kind === "returning",
        })}
        {textField("visit_host", "Person or office to visit", MAX_VISIT_TEXT_CHARS)}
        {textField("pass_no", "Pass No.", MAX_PASS_NO_CHARS + "PASS_NO: ".length, {
          hint: "Type or scan the number on the pass you hand out.",
        })}
      </fieldset>

      {duplicate && subject.kind === "returning" && (
        <Notice tone="warning" role="alert">
          <p className="font-semibold">{duplicateText(subject.person.full_name, duplicate)}</p>
          {/* A walk-in always checks in, whatever the Kiosk mode. */}
          <p>{duplicateEffect("check_in", duplicate)}</p>
          <label className="mt-1 flex cursor-pointer items-center gap-2.5 py-1 font-medium">
            <input
              type="checkbox"
              checked={acknowledged}
              disabled={busy}
              onChange={(event) => setAcknowledged(event.target.checked)}
              className="size-4 accent-[#a35b00]"
            />
            Record it anyway
          </label>
        </Notice>
      )}
      {problem?.kind === "visitor_exists" && (
        <Notice tone="warning" role="alert">
          <p>{problem.message}</p>
          <button
            type="button"
            disabled={busy}
            className={`${KIOSK_BUTTON} mt-1 justify-self-start`}
            onClick={() => onUseExisting(problem.personId)}
          >
            Use the existing Visitor
          </button>
        </Notice>
      )}
      {(problem?.kind === "error" || problem?.kind === "already_enrolled") && (
        <Notice tone="blocked" role="alert">
          <p>{problem.message}</p>
        </Notice>
      )}

      <div className="flex flex-wrap justify-end gap-2">
        {onBack && (
          <button type="button" className={KIOSK_BUTTON} onClick={onBack} disabled={busy}>
            Back to search
          </button>
        )}
        <button
          type="submit"
          disabled={busy || (duplicate !== null && !acknowledged)}
          className={`${KIOSK_BUTTON_PRIMARY} disabled:cursor-not-allowed disabled:opacity-50`}
        >
          {busy ? "Saving…" : submitLabel}
        </button>
      </div>
    </form>
  );
}
