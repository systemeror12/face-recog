import type { LookupResult, ManualCheckedIn, ManualMatch, RecentDuplicate } from "../manualCheckInApi.ts";

/** Fictional people. The `LRN` is made up and belongs to nobody. */
export const FAKE_LRN = "000000000001";

export function matchFixture(overrides: Partial<ManualMatch> = {}): ManualMatch {
  return {
    person_id: "20000000-0000-4000-8000-000000000001",
    full_name: "Ana Santos",
    person_type: "student",
    academic_level: "jhs",
    personnel_subtype: null,
    identifiers: [{ type: "STUDENT_NO", value: "2026-00142" }],
    has_active_consent: true,
    recent_duplicate: null,
    ...overrides,
  };
}

export function foundFixture(
  matches: ManualMatch[] = [matchFixture()],
  overrides: Partial<Extract<LookupResult, { status: "found" }>> = {},
): LookupResult {
  return {
    status: "found",
    searched_type: null,
    matches,
    truncated: false,
    inactive_matches: 0,
    ...overrides,
  };
}

export function duplicateFixture(overrides: Partial<RecentDuplicate> = {}): RecentDuplicate {
  return {
    last_recorded_at: "2026-12-08T07:02:00Z",
    last_action: "check_in",
    cooldown_seconds: 60,
    ...overrides,
  };
}

export function checkedInFixture(overrides: Partial<ManualCheckedIn> = {}): ManualCheckedIn {
  return {
    outcome: "checked_in",
    full_name: "Ana Santos",
    recorded_at: "2026-12-08T07:02:00Z",
    photo_path: null,
    undo: { undo_token: "undo-1", action: "check_in", expires_at: "2026-12-08T07:02:30Z" },
    guard_notice: null,
    record_id: "30000000-0000-4000-8000-000000000001",
    duplicate_confirmed: false,
    ...overrides,
  };
}
