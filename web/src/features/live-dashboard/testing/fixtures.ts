import type {
  AttendanceChange,
  AttendanceRecordView,
  Headcount,
  RealtimeEnvelope,
  RealtimeSnapshot,
  SpoofAlert,
} from "../realtimeApi.ts";

/** Fictional live dashboard data. No real people or devices. */

export const MAIN_GATE_ID = "10000000-0000-4000-8000-000000000001";
export const BACK_GATE_ID = "10000000-0000-4000-8000-000000000002";

/** 2026-12-08 in `Asia/Manila` with a 04:00 rollover. */
export const DAY = {
  date: "2026-12-08",
  starts_at: "2026-12-07T20:00:00Z",
  ends_at: "2099-12-08T20:00:00Z",
  school_timezone: "Asia/Manila",
  day_rollover_time: "04:00",
} as const;

export function recordFixture(overrides: Partial<AttendanceRecordView> = {}): AttendanceRecordView {
  return {
    id: "30000000-0000-4000-8000-000000000001",
    person_id: "40000000-0000-4000-8000-000000000001",
    person_type: "student",
    academic_level: "shs",
    personnel_subtype: null,
    full_name: "Sam Student",
    attendance_date: DAY.date,
    // 7:02 AM in Manila.
    time_in: "2026-12-07T23:02:00Z",
    time_out: null,
    status: "open",
    check_in_method: "face",
    check_out_method: null,
    check_in_kiosk_id: MAIN_GATE_ID,
    check_in_kiosk_name: "Main Gate",
    check_out_kiosk_id: null,
    check_out_kiosk_name: null,
    offline_queued: false,
    updated_at: "2026-12-07T23:02:00Z",
    ...overrides,
  };
}

export const headcount = (present: number, students = present, personnel = 0, visitors = 0): Headcount => ({
  present,
  students,
  personnel,
  visitors,
});

export function spoofFixture(overrides: Partial<SpoofAlert> = {}): SpoofAlert {
  return {
    scan_event_id: "50000000-0000-4000-8000-000000000001",
    kiosk_id: BACK_GATE_ID,
    kiosk_name: "Back Gate",
    // 7:15 AM in Manila.
    occurred_at: "2026-12-07T23:15:00Z",
    anti_spoof_score: 0.12,
    model_version: "test-model",
    ...overrides,
  };
}

export function snapshotFixture(overrides: Partial<RealtimeSnapshot> = {}): RealtimeSnapshot {
  return {
    sequence: 10,
    generated_at: "2026-12-08T00:00:00Z",
    operational_day: { ...DAY },
    headcount: headcount(1),
    attendance_records: [recordFixture()],
    attendance_records_truncated: false,
    spoof_alerts: [],
    pending_sync_exceptions: 0,
    ...overrides,
  };
}

export function attendanceEvent(
  sequence: number,
  record: AttendanceRecordView,
  count: Headcount,
  change: AttendanceChange = "checked_in",
): RealtimeEnvelope {
  return {
    sequence,
    published_at: record.updated_at,
    type: "attendance_updated",
    payload: { change, record, headcount: count },
  };
}

export function spoofEvent(sequence: number, alert: SpoofAlert): RealtimeEnvelope {
  return { sequence, published_at: alert.occurred_at, type: "spoof_alert", payload: alert };
}

/** A parked or settled Offline Sync Exception, with the campus-wide count after it. */
export function syncExceptionEvent(
  sequence: number,
  type: "sync_exception_parked" | "sync_exception_resolved",
  pending_count: number,
): RealtimeEnvelope {
  const published_at = "2026-12-08T00:30:00Z";
  const payload = {
    exception_id: "60000000-0000-4000-8000-000000000001",
    kiosk_id: MAIN_GATE_ID,
    kiosk_name: "Main Gate",
    pending_count,
  };
  return type === "sync_exception_parked"
    ? { sequence, published_at, type, payload }
    : { sequence, published_at, type, payload: { ...payload, status: "resolved", resolved_at: published_at } };
}
