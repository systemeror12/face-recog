import type { NewVisitorDetails, VisitDetails, VisitorCheckedIn, VisitorMatch } from "../visitorsApi.ts";

/** Fictional `Visitors`. The contact number is a made-up example. */
export const NEW_VISITOR: NewVisitorDetails = {
  given_name: "Cara",
  family_name: "Reyes",
  contact_number: "09171234567",
  is_minor: false,
};

export const VISIT: VisitDetails = {
  visit_purpose: "Enrollment inquiry",
  visit_host: "Registrar office",
  pass_no: "V-014",
};

export function visitorFixture(overrides: Partial<VisitorMatch> = {}): VisitorMatch {
  return {
    person_id: "20000000-0000-4000-8000-000000000007",
    full_name: "Cara Reyes",
    contact_last_four: "4567",
    is_minor: false,
    has_active_biometrics: false,
    checked_in_since: null,
    ...overrides,
  };
}

export function visitorCheckedInFixture(overrides: Partial<VisitorCheckedIn> = {}): VisitorCheckedIn {
  return {
    outcome: "checked_in",
    full_name: "Cara Reyes",
    recorded_at: "2026-12-08T07:02:00Z",
    photo_path: null,
    undo: { undo_token: "undo-7", action: "check_in", expires_at: "2026-12-08T07:02:30Z" },
    guard_notice: null,
    person_id: visitorFixture().person_id,
    record_id: "30000000-0000-4000-8000-000000000007",
    person_created: true,
    pass_no: "V-014",
    ...overrides,
  };
}
