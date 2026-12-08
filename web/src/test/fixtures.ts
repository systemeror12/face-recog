import type { Permission, RolePreset, SessionKind, SessionResponse } from "../features/auth/index.ts";
import type { Kiosk } from "../lib/kiosks.ts";

/** Fictional `Operator` sessions. No real people or devices. */
const PRESET_PERMISSIONS: Record<RolePreset, Permission[]> = {
  admin: [
    "attendance.manage",
    "audit.view",
    "kiosk.activate",
    "kiosk.control",
    "kiosk.manual_check_in",
    "kiosk.undo",
    "kiosk.visitor_register",
    "operators.manage",
    "people.manage",
    "realtime.view",
    "reports.export",
    "settings.institution.manage",
    "settings.kiosk.manage",
    "settings.kiosk.view",
  ],
  registrar: ["attendance.manage", "people.manage", "reports.export"],
  guard: [
    "kiosk.activate",
    "kiosk.control",
    "kiosk.manual_check_in",
    "kiosk.undo",
    "kiosk.visitor_register",
    "settings.kiosk.view",
  ],
};

const NAMES: Record<RolePreset, { username: string; display_name: string }> = {
  admin: { username: "admin.one", display_name: "Avery Admin" },
  registrar: { username: "registrar.one", display_name: "Riley Registrar" },
  guard: { username: "guard.one", display_name: "Gale Guard" },
};

export function sessionFor(role: RolePreset, kind: SessionKind = "dashboard"): SessionResponse {
  return {
    operator: {
      id: `00000000-0000-4000-8000-00000000000${role.length}`,
      ...NAMES[role],
      role_preset: role,
      last_login_at: "2026-12-01T00:00:00Z",
    },
    session: {
      kind,
      idle_expires_at: "2099-01-01T00:30:00Z",
      absolute_expires_at: "2099-01-01T12:00:00Z",
    },
    permissions:
      kind === "kiosk"
        ? PRESET_PERMISSIONS[role].filter((key) => key !== "kiosk.activate")
        : PRESET_PERMISSIONS[role],
    has_pin: false,
  };
}

export function kioskFixture(overrides: Partial<Kiosk> = {}): Kiosk {
  return {
    id: "10000000-0000-4000-8000-000000000001",
    name: "Main Gate",
    mode: "auto",
    lock_mode: "attended",
    is_active: true,
    last_seen_at: null,
    created_at: "2026-12-01T00:00:00Z",
    active_session: null,
    ...overrides,
  };
}
