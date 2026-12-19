import { type FormEvent, useId, useMemo, useState } from "react";

import { TextField } from "../../components/TextField.tsx";
import { INPUT_CLASS } from "../admin-settings/inputStyles.ts";
import { ConcealedInput } from "./ConcealedInput.tsx";
import { buildEdit, type EditField, editFields } from "./entryEdit.ts";
import { AuditTextField, ResolutionFooter, type ResolutionFormProps } from "./ResolutionFields.tsx";
import type { EntryView } from "./syncExceptionsApi.ts";

export interface RetryFormProps extends ResolutionFormProps {
  entry: EntryView;
}

/**
 * **Edit identifier & retry** (FR-010, FR-3 D4). Sends only what changed. With
 * no change the entry is tried again as it is, for example after the `Person`
 * was enrolled.
 */
export function RetryForm({ entry, pending, error, onSubmit, onCancel }: RetryFormProps) {
  const fields = useMemo(() => editFields(entry), [entry]);
  const [values, setValues] = useState<Record<string, string | boolean>>({});
  const [note, setNote] = useState("");
  const [problem, setProblem] = useState<string | null>(null);

  function submit(event: FormEvent) {
    event.preventDefault();
    const result = buildEdit(fields, values);
    if ("problem" in result) {
      setProblem(result.problem);
      return;
    }
    setProblem(null);
    onSubmit({ action: "retry", edit: result.edit, note });
  }

  return (
    <form noValidate onSubmit={submit} className="grid gap-4">
      <fieldset disabled={pending} className="grid min-w-0 gap-3">
        <legend className="mb-3 text-[13.5px] text-muted">
          Correct what is wrong. The captured time stays as it is.
        </legend>
        {fields.map((field) => (
          <EditFieldInput
            key={field.name}
            field={field}
            value={values[field.name] ?? field.initial}
            onChange={(value) => setValues((current) => ({ ...current, [field.name]: value }))}
          />
        ))}
      </fieldset>
      <AuditTextField label="Audit Log note (optional)" value={note} onChange={setNote} disabled={pending} />
      <ResolutionFooter
        confirmLabel="Retry entry"
        pending={pending}
        error={problem ?? error}
        onCancel={onCancel}
      />
    </form>
  );
}

function EditFieldInput({
  field: { name, label, kind, hint, maxLength, autoFocus, options },
  value,
  onChange,
}: {
  field: EditField;
  value: string | boolean;
  onChange(value: string | boolean): void;
}) {
  const id = useId();
  const text = typeof value === "string" ? value : "";
  switch (kind) {
    case "id":
      return (
        <ConcealedInput
          label={label}
          name={name}
          hint={hint}
          maxLength={maxLength}
          autoFocus={autoFocus}
          value={text}
          onChange={onChange}
        />
      );
    case "select":
      return (
        <div>
          <label htmlFor={id} className="mb-1.5 block text-[13px] font-medium">
            {label}
          </label>
          <select
            id={id}
            name={name}
            value={text}
            onChange={(event) => onChange(event.target.value)}
            className={`${INPUT_CLASS} w-full`}
          >
            {options?.map((option) => (
              <option key={option.value} value={option.value}>
                {option.label}
              </option>
            ))}
          </select>
        </div>
      );
    case "check":
      return (
        <label className="flex items-center gap-2.5 text-[13px] font-medium">
          <input
            type="checkbox"
            name={name}
            checked={value === true}
            onChange={(event) => onChange(event.target.checked)}
            className="size-4 accent-action"
          />
          {label}
        </label>
      );
    case "text":
      return (
        <div>
          <TextField
            label={label}
            name={name}
            autoComplete="off"
            maxLength={maxLength}
            autoFocus={autoFocus}
            aria-describedby={hint ? id : undefined}
            value={text}
            onChange={(event) => onChange(event.target.value)}
          />
          {hint && (
            <p id={id} className="mt-1 text-[12.5px] text-muted">
              {hint}
            </p>
          )}
        </div>
      );
  }
}
