import { useId, useState } from "react";

import { Button } from "../../components/Button.tsx";
import { REASON_REQUIRED } from "./labels.ts";
import type { Resolution } from "./syncExceptionsApi.ts";

/** The server's limit for `Audit Log` text. */
const MAX_AUDIT_TEXT_CHARS = 1000;

export interface AuditTextFieldProps {
  label: string;
  value: string;
  onChange(value: string): void;
  disabled: boolean;
  autoFocus?: boolean;
  placeholder?: string;
  /** The dismissal reason must not be blank (NFR-005). */
  required?: boolean;
  invalid?: boolean;
}

/** The reason or note that the `Audit Log` keeps with a resolution (NFR-005). */
export function AuditTextField({ label, value, onChange, required, invalid, ...props }: AuditTextFieldProps) {
  const id = useId();
  return (
    <div>
      <label htmlFor={id} className="mb-1.5 block text-[13px] font-medium">
        {label}
      </label>
      <textarea
        id={id}
        rows={3}
        maxLength={MAX_AUDIT_TEXT_CHARS}
        required={required}
        aria-invalid={invalid || undefined}
        value={value}
        onChange={(event) => onChange(event.target.value)}
        className="block w-full rounded-lg border border-line-strong bg-surface px-2.5 py-2 text-sm text-ink shadow-xs focus-visible:border-action focus-visible:outline-offset-0"
        {...props}
      />
    </div>
  );
}

export interface ResolutionFooterProps {
  confirmLabel: string;
  pending: boolean;
  error: string | null;
  onCancel(): void;
}

/** The refusal, if any, above Cancel and the submit button. */
export function ResolutionFooter({ confirmLabel, pending, error, onCancel }: ResolutionFooterProps) {
  return (
    <>
      <ResolutionError error={error} />
      <div className="flex justify-end gap-2">
        <Button variant="ghost" onClick={onCancel} disabled={pending}>
          Cancel
        </Button>
        <Button type="submit" variant="primary" disabled={pending}>
          {pending ? "Saving…" : confirmLabel}
        </Button>
      </div>
    </>
  );
}

export function ResolutionError({ error }: { error: string | null }) {
  return (
    error && (
      <p role="alert" className="text-[13px] font-medium text-blocked">
        {error}
      </p>
    )
  );
}

/** What every resolution form gets from `ResolveExceptionModal`. */
export interface ResolutionFormProps {
  pending: boolean;
  error: string | null;
  onSubmit(resolution: Resolution): void;
  onCancel(): void;
}

/** Dismissing records no attendance and always needs a reason (FR-010, NFR-005). */
export function DismissForm({ pending, error, onSubmit, onCancel }: ResolutionFormProps) {
  const [reason, setReason] = useState("");
  return (
    <form
      noValidate
      className="grid gap-4"
      onSubmit={(event) => {
        event.preventDefault();
        onSubmit({ action: "dismiss", reason });
      }}
    >
      <p className="text-[13.5px] text-muted">
        No attendance is recorded. The reason goes in the Audit Log with your name and the time, and can't be
        edited later.
      </p>
      <AuditTextField
        label="Reason"
        required
        autoFocus
        value={reason}
        onChange={setReason}
        disabled={pending}
        invalid={error === REASON_REQUIRED}
        placeholder="For example: the Guard typed the same entry twice"
      />
      <ResolutionFooter confirmLabel="Dismiss entry" pending={pending} error={error} onCancel={onCancel} />
    </form>
  );
}
