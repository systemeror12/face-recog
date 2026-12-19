import { Clock } from "lucide-react";
import { type ReactNode, useId } from "react";

import { Button } from "../../components/Button.tsx";
import { StatusDot, type StatusTone } from "../../components/StatusDot.tsx";
import { MANUAL_REASONS } from "../manual-checkin/manualCheckInApi.ts";
import {
  dismissOnlyReason,
  ENTRY_KIND_LABELS,
  failureLabel,
  formatDateTime,
  identifierTypeLabel,
  maskLrn,
  STATUS_LABELS,
} from "./labels.ts";
import type { EntryView, ExceptionStatus, ResolutionAction, SyncException } from "./syncExceptionsApi.ts";

const STATUS_TONES: Record<ExceptionStatus, StatusTone> = {
  pending: "pending",
  resolved: "running",
  dismissed: "idle",
};

export interface ExceptionCardProps {
  exception: SyncException;
  /** Campus-wide lists name the `Kiosk`. */
  showKiosk: boolean;
  disabled: boolean;
  onResolve(action: ResolutionAction): void;
}

/**
 * One Offline Sync Exception: what was captured, why it was not recorded,
 * and how it was or can be settled (FR-010, NFR-003).
 */
export function ExceptionCard({ exception, showKiosk, disabled, onResolve }: ExceptionCardProps) {
  const headingId = useId();
  const { entry, resolution, status, failure_code: code } = exception;
  const pending = status === "pending";
  const dismissOnly = dismissOnlyReason(exception);

  return (
    <li
      aria-labelledby={headingId}
      className="grid gap-3 rounded-xl border border-line bg-surface px-4 py-3.5 text-[13.5px] shadow-xs"
    >
      <div className="flex flex-wrap items-center gap-x-2.5 gap-y-1">
        <h3 id={headingId} className="text-sm font-semibold">
          {ENTRY_KIND_LABELS[exception.entry_kind]}
          {showKiosk && <span className="font-medium text-muted"> at {exception.kiosk_name}</span>}
        </h3>
        <span className="ml-auto inline-flex h-[22px] items-center gap-2 rounded-md bg-subtle px-2 text-xs font-medium">
          <StatusDot tone={STATUS_TONES[status]} />
          {STATUS_LABELS[status]}
        </span>
      </div>

      <div className={`rounded-lg px-3 py-2 ${pending ? "bg-pending-soft" : "bg-subtle"}`}>
        <p className={`font-semibold ${pending ? "text-pending" : ""}`}>{failureLabel(code)}</p>
        {exception.failure_message && <p>{maskLrn(exception.failure_message)}</p>}
      </div>

      <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1">
        {entry && <EntryDetails entry={entry} />}
        <Detail label="Captured">
          <Timestamp iso={exception.queued_at} /> <span className="text-muted">Kiosk clock</span>
        </Detail>
        <Detail label="Received">
          <Timestamp iso={exception.received_at} /> <span className="text-muted">server clock</span>
        </Detail>
        {exception.queued_by && <Detail label="Captured by">{exception.queued_by.display_name}</Detail>}
        {resolution && (
          <>
            <Detail label={status === "dismissed" ? "Dismissed" : "Resolved"}>
              <Timestamp iso={resolution.resolved_at} /> by {resolution.resolved_by.display_name}
            </Detail>
            <Detail label="Outcome">
              {resolution.attendance_record_id ? "Attendance recorded" : "No attendance recorded"}
            </Detail>
            {resolution.note && (
              <Detail label={status === "dismissed" ? "Reason" : "Note"}>{maskLrn(resolution.note)}</Detail>
            )}
          </>
        )}
      </dl>

      {pending && (
        <>
          {(dismissOnly || code === "clock_skew") && (
            <p className="flex items-start gap-2 text-muted">
              <Clock aria-hidden="true" className="mt-0.5 size-4 flex-none text-pending" strokeWidth={1.75} />
              {dismissOnly ?? "Check that the captured time is right. It becomes the attendance time."}
            </p>
          )}
          <div className="flex flex-wrap gap-2">
            {!dismissOnly && (
              <>
                <Button size="sm" disabled={disabled} onClick={() => onResolve("retry")}>
                  Edit and retry
                </Button>
                <Button size="sm" disabled={disabled} onClick={() => onResolve("match")}>
                  Match to a Person
                </Button>
              </>
            )}
            <Button size="sm" disabled={disabled} onClick={() => onResolve("dismiss")}>
              Dismiss
            </Button>
          </div>
        </>
      )}
    </li>
  );
}

function Detail({ label, children }: { label: string; children: ReactNode }) {
  return (
    <>
      <dt className="text-muted">{label}</dt>
      <dd className="min-w-0 break-words">{children}</dd>
    </>
  );
}

function Timestamp({ iso }: { iso: string }) {
  return (
    <time dateTime={iso} className="tabular-nums">
      {formatDateTime(iso)}
    </time>
  );
}

function EntryDetails({ entry }: { entry: EntryView }) {
  if (entry.kind === "manual_check_in") {
    return (
      <>
        <Detail label={identifierTypeLabel(entry.identifier_type)}>
          <span className="font-medium tabular-nums">{maskLrn(entry.identifier_value)}</span>
        </Detail>
        <Detail label="Reason">
          {MANUAL_REASONS.find(({ value }) => value === entry.reason)?.label ?? entry.reason}
          {entry.note && `: ${maskLrn(entry.note)}`}
        </Detail>
      </>
    );
  }
  const name = [entry.given_name, entry.middle_name, entry.family_name, entry.name_suffix]
    .filter(Boolean)
    .join(" ");
  return (
    <>
      <Detail label="Visitor">
        <span className="font-medium">{maskLrn(name)}</span>
        {entry.is_minor && " (under 18)"}
      </Detail>
      <Detail label="Contact">
        {entry.contact_last_four ? `Ends in ${entry.contact_last_four}` : "Not a valid number"}
      </Detail>
      <Detail label="Visiting">
        {maskLrn(entry.visit_host)} for {maskLrn(entry.visit_purpose)}
      </Detail>
      <Detail label="Pass No.">
        <span className="tabular-nums">{maskLrn(entry.pass_no)}</span>
      </Detail>
    </>
  );
}
