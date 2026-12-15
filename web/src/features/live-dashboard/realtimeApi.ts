import { apiFetch } from "../../lib/api.ts";

/**
 * Live `Admin` dashboard contract (`src/realtime/`, FR-008, NFR-003).
 *
 * Payloads carry a `Person`'s full name, type, and level only. They never
 * carry a `Person Identifier` (no `LRN`), `date_of_birth`, contact info, or
 * photos, and these types must not grow such fields.
 */

export const SNAPSHOT_PATH = "/api/realtime/snapshot";
export const EVENTS_PATH = "/api/realtime/events";

export type PersonType = "student" | "personnel" | "visitor";
export type AcademicLevel = "elementary" | "jhs" | "shs" | "college";
export type PersonnelSubtype = "faculty" | "non_teaching";
export type AttendanceStatus = "open" | "closed" | "missed_checkout" | "voided";
export type AttendanceMethod = "face" | "manual";

/** Dashboard view of one `Attendance Record` (`AttendanceRecordView`). */
export interface AttendanceRecordView {
  id: string;
  person_id: string;
  person_type: PersonType;
  academic_level: AcademicLevel | null;
  personnel_subtype: PersonnelSubtype | null;
  full_name: string;
  /** Operational day, `YYYY-MM-DD`. */
  attendance_date: string;
  time_in: string;
  time_out: string | null;
  status: AttendanceStatus;
  check_in_method: AttendanceMethod;
  check_out_method: AttendanceMethod | null;
  check_in_kiosk_id: string | null;
  check_in_kiosk_name: string | null;
  check_out_kiosk_id: string | null;
  check_out_kiosk_name: string | null;
  offline_queued: boolean;
  updated_at: string;
}

/** `Person`s on campus now: `open` records on the current operational day. */
export interface Headcount {
  present: number;
  students: number;
  personnel: number;
  visitors: number;
}

/** A `spoof_detected` `Scan Event`. No frame or `Person` reference (NFR-004). */
export interface SpoofAlert {
  scan_event_id: string;
  kiosk_id: string;
  kiosk_name: string;
  occurred_at: string;
  anti_spoof_score: number | null;
  model_version: string | null;
}

export interface OperationalDayView {
  /** `YYYY-MM-DD`. */
  date: string;
  starts_at: string;
  ends_at: string;
  /** IANA time zone name. */
  school_timezone: string;
  /** `HH:MM`, 24-hour. */
  day_rollover_time: string;
}

/** Body of `GET /api/realtime/snapshot`. */
export interface RealtimeSnapshot {
  /** Bus sequence read before the snapshot began. */
  sequence: number;
  generated_at: string;
  operational_day: OperationalDayView;
  headcount: Headcount;
  /** Newest `time_in` first. */
  attendance_records: AttendanceRecordView[];
  attendance_records_truncated: boolean;
  /** Newest first. */
  spoof_alerts: SpoofAlert[];
  pending_sync_exceptions: number;
}

export type AttendanceChange = "checked_in" | "checked_out" | "undone" | "corrected" | "missed_checkout";

export interface AttendanceUpdatedPayload {
  change: AttendanceChange;
  record: AttendanceRecordView;
  headcount: Headcount;
}

/**
 * Payload of `sync_exception_parked`. Only the count is used: the panel loads
 * the exceptions itself (`features/sync-exceptions`).
 */
export interface SyncExceptionParkedPayload {
  exception_id: string;
  kiosk_id: string;
  kiosk_name: string;
  pending_count: number;
}

/** Payload of `sync_exception_resolved`, also sent for a dismissal. */
export interface SyncExceptionResolvedPayload extends SyncExceptionParkedPayload {
  status: "resolved" | "dismissed";
  resolved_at: string;
}

/** One live event: the SSE `data` of any of {@link REALTIME_EVENT_TYPES}. */
export type RealtimeEnvelope = { sequence: number; published_at: string } & (
  | { type: "attendance_updated"; payload: AttendanceUpdatedPayload }
  | { type: "spoof_alert"; payload: SpoofAlert }
  | { type: "sync_exception_parked"; payload: SyncExceptionParkedPayload }
  | { type: "sync_exception_resolved"; payload: SyncExceptionResolvedPayload }
);

export type RealtimeEventType = RealtimeEnvelope["type"];

export const REALTIME_EVENT_TYPES: readonly RealtimeEventType[] = [
  "attendance_updated",
  "spoof_alert",
  "sync_exception_parked",
  "sync_exception_resolved",
];

/** `GET /api/realtime/snapshot`. Needs `realtime.view`. */
export function fetchSnapshot(signal?: AbortSignal): Promise<RealtimeSnapshot> {
  return apiFetch<RealtimeSnapshot>(SNAPSHOT_PATH, { signal });
}
