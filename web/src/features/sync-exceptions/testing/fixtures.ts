import { kioskFixture } from "../../../test/fixtures.ts";
import type {
  ExceptionList,
  ManualEntryView,
  Resolved,
  SyncException,
  WalkInEntryView,
} from "../syncExceptionsApi.ts";

/** Fictional exceptions. No real people or devices. */

export const EXCEPTION_ID = "60000000-0000-4000-8000-000000000001";
export const WALK_IN_ID = "60000000-0000-4000-8000-000000000002";

export function manualEntry(overrides: Partial<ManualEntryView> = {}): ManualEntryView {
  return {
    kind: "manual_check_in",
    mode: "auto",
    identifier_type: "STUDENT_NO",
    identifier_value: "2026-0O142",
    reason: "offline_capture",
    note: null,
    ...overrides,
  };
}

export function walkInEntry(overrides: Partial<WalkInEntryView> = {}): WalkInEntryView {
  return {
    kind: "walk_in_visitor",
    mode: "auto",
    given_name: "Cara",
    middle_name: null,
    family_name: "Reyes",
    name_suffix: null,
    contact_last_four: "4567",
    is_minor: false,
    visit_purpose: "Inquiry",
    visit_host: "Registrar",
    pass_no: "V-014",
    ...overrides,
  };
}

/** An entry with a mistyped Student No. at Main Gate. */
export function exceptionFixture(overrides: Partial<SyncException> = {}): SyncException {
  return {
    id: EXCEPTION_ID,
    kiosk_id: kioskFixture().id,
    kiosk_name: kioskFixture().name,
    client_entry_id: "70000000-0000-4000-8000-000000000001",
    entry_kind: "manual_check_in",
    status: "pending",
    queued_at: "2026-12-08T00:10:00Z",
    received_at: "2026-12-08T01:20:00Z",
    queued_by: { operator_id: "00000000-0000-4000-8000-000000000005", display_name: "Gale Guard" },
    failure_code: "person_not_found",
    failure_message: "No Person has this identifier.",
    entry: manualEntry(),
    resolution: null,
    ...overrides,
  };
}

export function walkInException(overrides: Partial<SyncException> = {}): SyncException {
  return exceptionFixture({
    id: WALK_IN_ID,
    entry_kind: "walk_in_visitor",
    failure_code: "pass_no_in_use",
    failure_message: "This pass is on another open visit.",
    entry: walkInEntry(),
    ...overrides,
  });
}

export function listFixture(exceptions: SyncException[]): ExceptionList {
  return {
    exceptions,
    pending_count: exceptions.filter(({ status }) => status === "pending").length,
    truncated: false,
  };
}

export function resolvedFixture(status: "resolved" | "dismissed" = "resolved"): Resolved {
  const recorded = status === "resolved";
  const record_id = "30000000-0000-4000-8000-000000000001";
  return {
    exception: exceptionFixture({
      status,
      resolution: {
        resolved_at: "2026-12-08T02:00:00Z",
        resolved_by: { operator_id: "00000000-0000-4000-8000-000000000005", display_name: "Avery Admin" },
        note: "Typed twice",
        attendance_record_id: recorded ? record_id : null,
      },
    }),
    attendance: recorded
      ? {
          record_id,
          outcome: "checked_in",
          person_id: "20000000-0000-4000-8000-000000000001",
          full_name: "Ana Santos",
          recorded_at: "2026-12-08T00:10:00Z",
          attendance_date: "2026-12-08",
        }
      : null,
    audit_log_id: 42,
  };
}
